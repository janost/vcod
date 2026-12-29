//! Where an install, the home path and the mod folders are, and paths from outside kept inside
//! them. The binaries are meant to sit inside the CoD 1.1 install next to `CoDMP.exe`, hence the
//! executable-directory fallback.

use std::path::{Path, PathBuf};

use crate::files;
use crate::game::Game;
use crate::pk3::GameDir;

/// `$COD_DIR`, else the executable's directory, else the working directory.
pub fn default_game_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("COD_DIR") {
        return PathBuf::from(dir);
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// vcod's own folder in the user's data folder: `%LOCALAPPDATA%\vcod`, `~/Library/Application
/// Support/vcod`, else `$XDG_DATA_HOME/vcod` (`~/.local/share/vcod`).
pub fn user_dir() -> Option<PathBuf> {
    let var = |k| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let base = if cfg!(windows) {
        var("LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library/Application Support"))
    } else {
        var("XDG_DATA_HOME").or_else(|| var("HOME").map(|h| h.join(".local/share")))
    };
    Some(base?.join("vcod"))
}

/// The install and, over it, the folder that takes vcod's files in its place: retail's
/// `fs_basepath` and `fs_homepath`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Home {
    install: PathBuf,
    folder: Option<PathBuf>,
}

/// An install that takes its own files.
impl<P: AsRef<Path>> From<P> for Home {
    fn from(install: P) -> Home {
        Home::new(install.as_ref(), None)
    }
}

impl Home {
    pub fn new(install: &Path, folder: Option<&Path>) -> Home {
        Home {
            install: install.to_path_buf(),
            folder: folder.map(Path::to_path_buf),
        }
    }

    /// `flag` (`--home`), else the user's folder for `game` when the install or its `base` (`main`)
    /// refuses a file, else the install alone.
    pub fn choose(
        install: &Path,
        game: Game,
        base: &str,
        flag: Option<&Path>,
    ) -> anyhow::Result<Home> {
        let own = user_dir().map(|d| d.join(game.id()));
        Self::choose_from(install, base, flag, own)
    }

    fn choose_from(
        install: &Path,
        base: &str,
        flag: Option<&Path>,
        own: Option<PathBuf>,
    ) -> anyhow::Result<Home> {
        let alone = Home::from(install);
        let refused = || {
            let base = resolve_dir(install, base)?;
            [install, &base]
                .iter()
                .any(|d| files::takes_files(d).is_err_and(|e| files::refused(&e)))
                .then_some(own)?
        };
        let Some(folder) = flag.map(Path::to_path_buf).or_else(refused) else {
            return Ok(alone);
        };
        let dir = folder.join(base);
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|()| files::takes_files(&dir)) {
            anyhow::ensure!(
                flag.is_none(),
                "vcod cannot write to --home {}: {e}. Name a folder you can write to.",
                folder.display()
            );
            log::warn!("cannot write to {}: {e}", dir.display());
            return Ok(alone);
        }
        let same = folder.canonicalize().ok() == install.canonicalize().ok();
        Ok(if same {
            alone
        } else {
            Home::new(install, Some(&folder))
        })
    }

    pub fn install(&self) -> &Path {
        &self.install
    }

    /// The folder over the install, `None` when the install takes the files.
    pub fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    /// Where vcod writes.
    pub fn root(&self) -> &Path {
        self.folder().unwrap_or(&self.install)
    }

    /// `rel` where vcod writes it. A name off a server passes [`confined_rel_path`] first.
    pub fn write(&self, rel: impl AsRef<Path>) -> PathBuf {
        resolve_ci(self.root(), rel.as_ref())
    }

    /// `rel` where a read looks for it, the folder ahead of the install.
    pub fn dirs(&self, rel: impl AsRef<Path>) -> Vec<PathBuf> {
        self.roots()
            .rev()
            .map(|r| resolve_ci(r, rel.as_ref()))
            .collect()
    }

    /// [`Self::write`] for what vcod reads from there alone: the install's file or folder `rel` is
    /// copied there the first time.
    pub fn adopt(&self, rel: impl AsRef<Path>) -> PathBuf {
        let own = self.write(&rel);
        if self.folder.is_some() && !own.exists() {
            let theirs = resolve_ci(&self.install, rel.as_ref());
            if let Err(e) = files::copy_whole(&theirs, &own) {
                log::warn!("cannot copy {} to {}: {e}", theirs.display(), own.display());
            }
        }
        own
    }

    /// The folders `rel` there are, lowest priority first.
    pub fn layer(&self, rel: &str) -> Vec<GameDir> {
        let found: Vec<_> = self
            .roots()
            .filter_map(|r| Some((r, resolve_dir(r, rel)?)))
            .collect();
        // One name for both, or a server's lists would tell their paks apart.
        let Some(game) = found.first().map(|(r, d)| crate::pk3::game_name(r, d)) else {
            return Vec::new();
        };
        let dir = |(_, path)| GameDir {
            path,
            game: game.clone(),
        };
        found.into_iter().map(dir).collect()
    }

    /// `game`'s search path, lowest priority first: `base`, over `main/` when that is `uo`, and the
    /// mod `fs_game` over it.
    pub fn search(&self, game: Game, base: &str, fs_game: Option<&str>) -> Vec<GameDir> {
        let under = game == Game::Cod1 && !base.eq_ignore_ascii_case("main");
        let over = fs_game.filter(|g| !g.eq_ignore_ascii_case(base));
        (under.then_some("main").into_iter())
            .chain([base])
            .chain(over)
            .flat_map(|d| self.layer(d))
            .collect()
    }

    fn roots(&self) -> impl DoubleEndedIterator<Item = &Path> {
        [Some(self.install()), self.folder()].into_iter().flatten()
    }
}

/// For the log at the start.
impl std::fmt::Display for Home {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let install = self.install.display();
        match &self.folder {
            Some(folder) => write!(
                f,
                "game folder {install}, vcod's files in {}",
                folder.display()
            ),
            None => write!(f, "game folder {install}"),
        }
    }
}

/// What to do about an install that is not where the binary looked.
pub const INSTALL_HINT: &str = "Put vcod into the folder that holds CoDMP.exe, CoD2MP_s.exe or \
                                iw3mp.exe, or start it with --game-dir <that folder>.";

/// How `--game-dir` was picked, for an error about it: the flag when
/// `flag` is set, else [`default_game_dir`]'s source.
pub fn chosen_by(flag: bool) -> &'static str {
    if flag {
        "--game-dir"
    } else if std::env::var_os("COD_DIR").is_some() {
        "COD_DIR"
    } else {
        "the executable's directory"
    }
}

/// Fails unless `root` holds the directory `game` reads first: `zone/`
/// for CoD4, else `mod_dir` (`main`, or `uo`). `chosen` is [`chosen_by`].
pub fn check_install(
    root: &Path,
    game: crate::game::Game,
    mod_dir: &str,
    chosen: &str,
) -> anyhow::Result<()> {
    let sub = match game {
        crate::game::Game::Cod4 => "zone",
        _ => mod_dir,
    };
    if resolve_dir(root, sub).is_some() {
        return Ok(());
    }
    let root = root.display();
    if sub == mod_dir && !mod_dir.eq_ignore_ascii_case("main") {
        anyhow::bail!(
            "No {mod_dir} folder in {root} ({chosen}). --mod-dir names a folder of the game: uo \
             for United Offensive."
        );
    }
    anyhow::bail!("No Call of Duty found in {root} ({chosen}). {INSTALL_HINT}")
}

/// The warning for an install of `game` that is not at `patch`, `why` being
/// what gave it away.
pub fn wrong_patch(game: &str, patch: &str, why: &str) -> String {
    format!(
        "This looks like {game} with another patch. vcod works with {patch} only; joining \
         servers will fail. Install patch {patch}. ({why})"
    )
}

/// A warning when `root` is not CoD2 1.3 or CoD4 1.7: CoD2 without 1.3's
/// `main/iw_15.iwd` (docs/research/cod2-iwi-iwd.md), CoD4 by [`cod4_patch`].
/// CoD1's check is `net::protocol::patch_warning_of`, over the paks.
pub fn patch_warning(root: &Path, game: crate::game::Game) -> Option<String> {
    use crate::game::Game;
    let pak = |name: &str| match find_ci(&main_dir(root), name) {
        Some(_) => None,
        None => Some(format!("main/{name} is missing")),
    };
    let (patch, why) = match game {
        Game::Cod1 => return None,
        Game::Cod2 => ("1.3", pak("iw_15.iwd")?),
        Game::Cod4 => {
            let exe = find_ci(root, "iw3mp.exe").and_then(|e| std::fs::read(root.join(e)).ok());
            // A server's folder may hold no exe.
            let why = match exe.as_deref().and_then(cod4_patch) {
                Some(b"1.7") => return None,
                Some(v) => format!("iw3mp.exe is {}", crate::text::latin1(v)),
                None => pak("iw_13.iwd")?,
            };
            ("1.7", why)
        }
    };
    Some(wrong_patch(game.title(), patch, &why))
}

/// The version an `iw3mp.exe` names: the string ahead of its `CoD4 MP`
/// (1.7's: `1.7` at 0x6cf580, `CoD4 MP` at 0x6cf584).
fn cod4_patch(exe: &[u8]) -> Option<&[u8]> {
    let at = exe.windows(9).position(|w| w == b"\0CoD4 MP\0")?;
    let from = exe[..at].iter().rposition(|&b| b == 0)? + 1;
    let v = &exe[from..at];
    (v.contains(&b'.') && v.iter().all(|b| b.is_ascii_digit() || *b == b'.')).then_some(v)
}

/// Whether `root` holds United Offensive: its own paks under `uo/`.
pub fn has_uo(root: &Path) -> bool {
    let Some(files) = resolve_dir(root, "uo").and_then(|uo| std::fs::read_dir(uo).ok()) else {
        return false;
    };
    files.flatten().any(|e| {
        e.file_name()
            .to_string_lossy()
            .to_ascii_lowercase()
            .starts_with("pakuo")
    })
}

/// The hint for a map that was not found under `main/` while `root`
/// holds United Offensive's paks beside it.
pub fn uo_map_hint(root: &Path, mod_dir: &str) -> Option<&'static str> {
    (mod_dir.eq_ignore_ascii_case("main") && has_uo(root))
        .then_some("United Offensive maps need --game uo")
}

/// The error for a `map` that is none of `all`: those with a like name, or
/// all of them.
pub fn no_such_map(map: &str, all: Vec<String>, hint: Option<&str>) -> String {
    let needle = map.to_lowercase();
    let like =
        |m: &&String| m.to_lowercase().contains(&needle) || crate::text::edit_distance(m, map) <= 2;
    let similar: Vec<String> = all.iter().filter(like).cloned().collect();
    let names = if similar.is_empty() { all } else { similar };
    let hint = hint.map_or(String::new(), |h| format!(" ({h})"));
    format!("map '{map}' not found{hint}; similar: {}", names.join(", "))
}

/// `base/rel` with each component of `rel` matched case-blind where the
/// exact name is missing; `None` when a component is not there.
pub fn resolve_dir(base: &Path, rel: &str) -> Option<PathBuf> {
    let mut at = base.to_path_buf();
    for part in rel.split(['/', '\\']).filter(|p| !p.is_empty()) {
        if part == "." || part == ".." {
            return None;
        }
        let name = find_ci(&at, part)?;
        at.push(name);
    }
    at.is_dir().then_some(at)
}

/// `rel` under `base` with each component that exists on disk, matched case-blind, spelled as it is
/// there, and the rest as given.
pub fn resolve_ci(base: &Path, rel: &Path) -> PathBuf {
    let mut at = base.to_path_buf();
    let mut found = true;
    for part in rel.iter() {
        let name = part
            .to_str()
            .filter(|_| found)
            .and_then(|p| find_ci(&at, p));
        found = name.is_some();
        at.push(name.unwrap_or_else(|| part.to_os_string()));
    }
    at
}

/// The entry of `dir` named `name`, exactly or else case-blind, spelled as
/// the listing has it: on a case-folding file system `mods` exists too,
/// under the wrong name.
pub fn find_ci(dir: &Path, name: &str) -> Option<std::ffi::OsString> {
    let Ok(list) = std::fs::read_dir(dir) else {
        return dir.join(name).exists().then(|| name.into());
    };
    let mut hit = None;
    for n in list.filter_map(|e| e.ok()).map(|e| e.file_name()) {
        match n.to_str() {
            Some(s) if s == name => return Some(n),
            Some(s) if s.eq_ignore_ascii_case(name) => {
                hit.get_or_insert(n);
            }
            _ => {}
        }
    }
    hit
}

/// The install's `main/` as it is on disk.
pub fn main_dir(root: &Path) -> PathBuf {
    resolve_ci(root, Path::new("main"))
}

/// A folder of the install, `main` or `mods/x`, as it is spelled on disk
/// ([`resolve_ci`]).
pub fn spelled(root: &Path, dir: &str) -> String {
    let at = resolve_ci(root, Path::new(dir));
    at.strip_prefix(root).map_or_else(|_| dir.into(), slashed)
}

fn slashed(rel: &Path) -> String {
    let parts: Vec<_> = rel.iter().map(|p| p.to_string_lossy()).collect();
    parts.join("/")
}

/// The `fs_game` a server starts with, `name`, as it is spelled on disk;
/// an error that names the mods beside it when there is no such folder.
pub fn mod_folder(home: &Home, name: &str) -> anyhow::Result<String> {
    let Some(rel) = confined_rel_path(name) else {
        anyhow::bail!("fs_game {name:?} does not name a folder in the game dir");
    };
    for root in home.roots() {
        if let Some(dir) = resolve_dir(root, &slashed(&rel)) {
            return Ok(dir.strip_prefix(root).map_or_else(|_| name.into(), slashed));
        }
    }
    let parent = rel.parent().map(slashed).unwrap_or_default();
    let mut mods: Vec<String> = (home.roots())
        .filter_map(|root| std::fs::read_dir(resolve_dir(root, &parent)?).ok())
        .flatten()
        .flatten()
        .filter(|e| holds_a_mod(&e.path()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.eq_ignore_ascii_case("main"))
        .collect();
    mods.sort_unstable();
    mods.dedup();
    mods.truncate(10);
    let beside = match (mods.is_empty(), parent.as_str()) {
        (true, _) => String::new(),
        (_, "") => format!("; mods there: {}", mods.join(", ")),
        _ => format!("; {parent}/ holds {}", mods.join(", ")),
    };
    let roots: Vec<_> = home.roots().map(|r| r.display().to_string()).collect();
    anyhow::bail!(
        "fs_game {name}: no such folder in {}{beside}",
        roots.join(" or ")
    )
}

/// Whether `dir` holds a pak or a fastfile.
fn holds_a_mod(dir: &Path) -> bool {
    let mut files = std::fs::read_dir(dir).into_iter().flatten().flatten();
    files.any(|e| {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        [".pk3", ".iwd", ".ff"].iter().any(|x| name.ends_with(x))
    })
}

/// Whether Windows opens `part` under that name alone: it drops a trailing dot or space, and reads
/// a device's name, with any extension, as the device. Asked on every platform.
pub fn plain_component(part: &str) -> bool {
    const DEVICES: [&str; 6] = ["con", "prn", "aux", "nul", "conin$", "conout$"];
    if part.ends_with(['.', ' ']) {
        return false;
    }
    let stem = part.split('.').next().unwrap_or(part).trim_end();
    let stem = stem.to_ascii_lowercase();
    let port = (stem
        .strip_prefix("com")
        .or_else(|| stem.strip_prefix("lpt")))
    .and_then(|n| n.chars().next().filter(|c| c.len_utf8() == n.len()))
    .is_some_and(|c| matches!(c, '0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'));
    !port && !DEVICES.contains(&stem.as_str())
}

/// `name` as a relative path that cannot leave the directory it is joined to, or `None`.
pub fn confined_rel_path(name: &str) -> Option<PathBuf> {
    // Retail's file layer refuses `..` and `::` (CoD4 1.7 0x8186c78, cod4-handshake.md 14.1); the
    // rest, any colon included (a file stream's), is vcod's.
    if name.contains("..")
        || name.starts_with(['/', '\\'])
        || name.bytes().any(|b| b < b' ' || b == 0x7f || b == b':')
    {
        return None;
    }
    let parts: Vec<&str> = name
        .split(['/', '\\'])
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    (!parts.is_empty() && parts.iter().all(|p| plain_component(p))).then(|| parts.iter().collect())
}

pub fn confined(dir: &Path, name: &str) -> Option<PathBuf> {
    Some(dir.join(confined_rel_path(name)?))
}

/// `dir/name` when `name` is one component that passes [`confined_rel_path`]:
/// a profile's directory.
pub fn confined_component(dir: &Path, name: &str) -> Option<PathBuf> {
    if name.contains(['/', '\\']) {
        return None;
    }
    confined(dir, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cod2_install_short_of_iw_15_warns() {
        use crate::game::Game;
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("main")).unwrap();
        std::fs::write(root.path().join("main/iw_14.iwd"), b"").unwrap();
        let w = patch_warning(root.path(), Game::Cod2).unwrap();
        assert!(w.contains("iw_15.iwd") && w.contains("1.3"), "{w}");
        assert_eq!(patch_warning(root.path(), Game::Cod1), None);
        std::fs::write(root.path().join("main/IW_15.IWD"), b"").unwrap();
        assert_eq!(patch_warning(root.path(), Game::Cod2), None);
    }

    /// The install that refuses a file is left as it is, and all it held is still read.
    #[test]
    #[cfg(unix)]
    fn a_read_only_install_gets_a_home_folder() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let at = |p: &str| root.path().join(p);
        let mode = |p: &str, m| {
            std::fs::set_permissions(at(p), std::fs::Permissions::from_mode(m)).unwrap();
        };
        for (file, text) in [
            ("game/Main/vcod_mp.cfg", "mine"),
            ("game/Main/players/Able/save/x", "deep"),
            ("game/Mods/T/z.pk3", ""),
            ("own/mods/t/z.pk3", ""),
        ] {
            std::fs::create_dir_all(at(file).parent().unwrap()).unwrap();
            std::fs::write(at(file), text).unwrap();
        }
        let (game, own) = (&at("game"), Some(at("own")));
        let choose = |flag: Option<&Path>, own| Home::choose_from(game, "Main", flag, own);
        let alone = Home::from(game);
        assert_eq!(choose(None, own.clone()).unwrap(), alone, "a writable one");
        assert_eq!(choose(Some(&at("game/.")), None).unwrap(), alone, "itself");
        let named = choose(Some(&at("named")), own.clone()).unwrap();
        assert_eq!(named.folder(), Some(&*at("named")), "--home");
        let file = at("game/Main/vcod_mp.cfg");
        assert!(choose(Some(&file), own.clone()).is_err(), "--home a file");

        let lock = |m: u32| {
            for d in ["game/Main/players/Able", "game/Main", "game"] {
                mode(d, m);
            }
        };
        mode("game/Main/vcod_mp.cfg", 0o444);
        lock(0o555);
        if files::takes_files(game).is_ok() {
            lock(0o755);
            return crate::testing::skip("cod1", "root writes to a read-only folder");
        }
        assert_eq!(
            choose(None, None).unwrap(),
            alone,
            "no folder of the user's"
        );
        for (root, main) in [(0o555, 0o755), (0o755, 0o555)] {
            mode("game", root);
            mode("game/Main", main);
            let home = choose(None, own.clone()).unwrap();
            assert_eq!((home.install(), home.folder()), (&**game, own.as_deref()));
            let config = home.adopt("Main/vcod_mp.cfg");
            assert_eq!(config, at("own/Main/vcod_mp.cfg"));
            files::write_whole(&config, b"changed").unwrap();
            assert_eq!(home.adopt("Main/vcod_mp.cfg"), config);
            assert_eq!(std::fs::read(&config).unwrap(), b"changed", "copied once");
            std::fs::remove_file(&config).unwrap();
            home.adopt("Main/players");
            assert!(at("own/Main/players/Able/save/x").is_file());
            assert!(!home.adopt("Main/none").exists());
            let demos = home.dirs("Main/demos");
            assert_eq!(demos, [at("own/Main/demos"), at("game/Main/demos")]);
            let search = home.search(Game::Cod1, "Main", Some("mods/t"));
            let search: Vec<_> = search.into_iter().map(|d| (d.path, d.game)).collect();
            let want = [
                ("game/Main", "main"),
                ("own/Main", "main"),
                ("game/Mods/T", "Mods/T"),
                ("own/mods/t", "Mods/T"),
            ];
            assert_eq!(search, want.map(|(p, g)| (at(p), g.to_string())));
            assert_eq!(mod_folder(&home, "mods/t").unwrap(), "Mods/T");
        }
        assert_eq!(std::fs::read(at("game/Main/vcod_mp.cfg")).unwrap(), b"mine");
        lock(0o755);
    }

    /// A folder without an exe is judged by 1.7's `iw_13.iwd`.
    #[test]
    fn a_cod4_install_off_1_7_warns() {
        use crate::game::Game;
        let root = tempfile::tempdir().unwrap();
        let write = |f: &str, b: &[u8]| std::fs::write(root.path().join(f), b).unwrap();
        let warns = || patch_warning(root.path(), Game::Cod4);
        std::fs::create_dir(root.path().join("main")).unwrap();
        assert!(warns().unwrap().contains("(main/iw_13.iwd is missing)"));
        write("main/iw_13.iwd", b"");
        assert_eq!(warns(), None);
        write("IW3MP.exe", b"x\x001.6\0CoD4 MP\0%s");
        let w = warns().unwrap();
        assert!(
            w.starts_with("This looks like Call of Duty 4 with another patch. "),
            "{w}"
        );
        assert!(w.contains("(iw3mp.exe is 1.6)"), "{w}");
        write("IW3MP.exe", b"x\x001.7\0CoD4 MP\0%s");
        assert_eq!(warns(), None);
    }

    #[test]
    fn a_missing_install_names_the_directory_and_the_fix() {
        use crate::game::Game;
        let root = tempfile::tempdir().unwrap();
        let e = check_install(root.path(), Game::Cod1, "main", "COD_DIR").unwrap_err();
        let e = e.to_string();
        assert!(e.starts_with("No Call of Duty found in "), "{e}");
        assert!(e.contains("(COD_DIR)") && e.contains("--game-dir"), "{e}");
        let e = check_install(root.path(), Game::Cod4, "main", "--game-dir").unwrap_err();
        assert!(
            e.to_string().starts_with("No Call of Duty found in "),
            "{e}"
        );
        std::fs::create_dir_all(root.path().join("main")).unwrap();
        assert!(check_install(root.path(), Game::Cod1, "main", "x").is_ok());
        let e = check_install(root.path(), Game::Cod1, "uo", "x").unwrap_err();
        assert!(e.to_string().starts_with("No uo folder in "), "{e}");
    }

    /// A server's `fs_game` with no folder is refused with the mods beside
    /// it; one that leaves the install is refused too.
    #[test]
    fn a_missing_mod_folder_names_the_mods_beside_it() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        for file in [
            "mods/awe/z.iwd",
            "mods/rpam/mod.ff",
            "mods/notes/x.txt",
            "main/pak0.pk3",
        ] {
            std::fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
            std::fs::write(root.join(file), b"").unwrap();
        }
        let root = &Home::from(root);
        assert_eq!(mod_folder(root, "Mods\\AWE/").unwrap(), "mods/awe");
        assert_eq!(mod_folder(root, "main").unwrap(), "main");
        let err = |name: &str| mod_folder(root, name).unwrap_err().to_string();
        let e = err("mods/aew");
        assert!(e.starts_with("fs_game mods/aew: no such folder in "), "{e}");
        assert!(e.ends_with("; mods/ holds awe, rpam"), "{e}");
        let e = err("aew");
        assert!(e.ends_with(&root.install().display().to_string()), "{e}");
        assert!(err("../x").contains("does not name a folder"));
    }

    #[test]
    fn uo_paks_beside_main_give_the_mod_dir_hint() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(uo_map_hint(root.path(), "main"), None);
        std::fs::create_dir_all(root.path().join("uo")).unwrap();
        std::fs::write(root.path().join("uo/PakUO00.pk3"), b"").unwrap();
        let hint = uo_map_hint(root.path(), "main");
        assert!(hint.is_some());
        let all = || {
            ["mp_brecourt", "mp_carentan", "mp_ship"]
                .map(String::from)
                .to_vec()
        };
        for (map, hint, want) in [
            (
                "MP_Carantan",
                None,
                "map 'MP_Carantan' not found; similar: mp_carentan",
            ),
            ("ship", None, "map 'ship' not found; similar: mp_ship"),
            (
                "x",
                Some("why"),
                "map 'x' not found (why); similar: mp_brecourt, mp_carentan, mp_ship",
            ),
        ] {
            assert_eq!(no_such_map(map, all(), hint), want);
        }
        assert_eq!(uo_map_hint(root.path(), "uo"), None);
    }

    #[test]
    fn confined_rel_path_keeps_names_under_their_directory() {
        let ok = |n: &str, want: &str| assert_eq!(confined_rel_path(n), Some(PathBuf::from(want)));
        ok("games_mp.log", "games_mp.log");
        ok("sub/vw3.cfg", "sub/vw3.cfg");
        ok("mods/m", "mods/m");
        ok("sub\\vw3.cfg", "sub/vw3.cfg");
        ok("sub//./x.cfg", "sub/x.cfg");
        ok("~~zz_mod.iwd", "~~zz_mod.iwd");
        ok("console/auxiliary.nul", "console/auxiliary.nul");
        ok("com10/com.cfg", "com10/com.cfg");
        ok(".hidden/a b", ".hidden/a b");
        for bad in [
            "",
            ".",
            "/",
            "..",
            "../x",
            "sub/../../x",
            "a..b.cfg",
            "..\\x",
            "/abs/x.cfg",
            "\\abs\\x.cfg",
            "\\\\host\\share\\x",
            "C:x",
            "C:\\x.cfg",
            "c:/x.cfg",
            "main/a.iwd:s",
            "a::b",
            "a\0b",
            "a\nb",
            "zone.",
            "zone./x",
            "zone. /x",
            "a /x",
            "x.ff.",
            "x.ff ",
            "nul.iwd",
            "aux/x",
            "mods/COM1.tar.gz",
            "Con .txt",
            "lpt9",
            "com\u{b2}.cfg",
        ] {
            assert_eq!(confined_rel_path(bad), None, "{bad:?}");
            assert_eq!(confined_component(Path::new("d"), bad), None, "{bad:?}");
        }
        let d = Path::new("d");
        assert_eq!(confined(d, "a/b"), Some(d.join("a").join("b")));
        assert_eq!(confined_component(d, "Able"), Some(d.join("Able")));
        assert_eq!(confined_component(d, "a/b"), None);
        assert_eq!(confined_component(d, "a\\b"), None);
    }
}
