//! A CoD4 install on disk: `zone/<language>/*.ff` fastfiles beside `main/*.iwd`, with an optional
//! `fs_game` (`mods/<name>`): its `mod.ff` loads after the common zones and its iwds sit over
//! `main/`'s. The search rules are `docs/research/cod4-fastfile.md` 13.

use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};
use vcod_common::game_dir::{Home, find_ci, resolve_dir};
use vcod_common::pk3::{GameDir, Pk3Fs, ServerPaks};

use crate::net::pure::iwd_checksum;

/// The environment variable that names a CoD4 1.7 install.
pub const ENV: &str = "COD4_DIR";

/// An install root holding `zone/` (and, for a client install, `main/`), and the home folder over
/// it, which holds mods and usermaps too.
#[derive(Clone, Debug)]
pub struct Install {
    home: Home,
    /// `zone/` as it is on disk.
    zone: PathBuf,
    /// `fs_game` as set (`mods/ModWarfare`); `None` when empty.
    fs_game: Option<String>,
    /// The level being loaded, whose `usermaps/<map>/` iwds join the
    /// search path under an `fs_game`.
    map: Option<String>,
    /// The joined server's iwd lists.
    iwds: ServerPaks,
    /// The `zone/<language>/` the install holds ([`zone_language`]).
    language: String,
}

/// The `allocFlags` each zone loads with. A later zone's asset replaces an earlier one of the same
/// type and name only when its flags are at least the earlier zone's (`DB_OverrideAsset`): the
/// mod's win over every zone but a map's `_load`.
pub mod zone_flags {
    pub const LOCALIZED_CODE: u8 = 0;
    pub const LOCALIZED_COMMON: u8 = 1;
    pub const CODE: u8 = 2;
    pub const COMMON: u8 = 4;
    /// The map's zone, and `ui_mp`.
    pub const MAP: u8 = 8;
    pub const MOD: u8 = 16;
    /// `<map>_load`, the loading screen's zone (client only).
    pub const LOAD: u8 = 32;
}

/// The zones `Com_StartupLoad` loads ahead of any map, in load order with
/// their flags: `ui_mp` only on a client. A mod's `mod` follows them.
pub const STARTUP_ZONES: [(&str, u8); 5] = [
    ("code_post_gfx_mp", zone_flags::CODE),
    ("localized_code_post_gfx_mp", zone_flags::LOCALIZED_CODE),
    ("ui_mp", zone_flags::MAP),
    ("common_mp", zone_flags::COMMON),
    ("localized_common_mp", zone_flags::LOCALIZED_COMMON),
];

/// [`STARTUP_ZONES`]' names without `skip`'s.
pub fn startup_zones(skip: &'static [&'static str]) -> impl Iterator<Item = &'static str> {
    let names = STARTUP_ZONES.iter().map(|z| z.0);
    names.filter(move |n| !skip.contains(n))
}

/// Where [`Install::zone_file`] found a zone, `DB_BuildOSPath`'s three
/// modes (iw3mp.exe 0x489f20).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneOrigin {
    /// `zone/<language>/<name>.ff`.
    Stock,
    /// `<fs_game>/<name>.ff`: only `mod` loads from there.
    Mod,
    /// `usermaps/<map>/<name>.ff`, `<map>` being the name up to `_load`.
    Usermaps,
}

/// The directory and the file of a usermap's zone: `usermaps/<name up to _load>` and `<name>.ff`
/// (`iw3mp.exe` 0x489f42..0x489fa6).
pub fn usermap_zone(name: &str) -> (String, String) {
    let map = name.find("_load").map_or(name, |i| &name[..i]);
    (format!("usermaps/{map}"), format!("{name}.ff"))
}

/// A zone on disk and which of [`ZoneOrigin`]'s directories held it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZoneFile {
    pub path: PathBuf,
    pub origin: ZoneOrigin,
}

impl Install {
    /// The install at `home`, if it has a `zone/` directory.
    pub fn at(home: impl Into<Home>) -> Option<Self> {
        let home = home.into();
        let zone = resolve_dir(home.install(), "zone")?;
        Some(Self {
            language: zone_language(&zone),
            home,
            zone,
            fs_game: None,
            map: None,
            iwds: ServerPaks::default(),
        })
    }

    /// This install under `fs_game` (`mods/ModWarfare`); an empty one
    /// clears it. Backslashes read as slashes.
    pub fn with_fs_game(mut self, fs_game: Option<&str>) -> Self {
        self.fs_game = fs_game
            .map(|g| g.replace('\\', "/").trim_matches('/').to_string())
            .filter(|g| !g.is_empty());
        self
    }

    /// This install loading level `map`, whose `usermaps/<map>/` iwds
    /// [`Self::iwd_dirs`] lists.
    pub fn with_map(mut self, map: Option<&str>) -> Self {
        self.map = map.filter(|m| !m.is_empty()).map(str::to_string);
        self
    }

    /// This install as a server's iwd lists narrow its search path
    /// ([`Self::open_iwds`]).
    pub fn with_iwds(mut self, lists: &ServerPaks) -> Self {
        self.iwds = lists.clone();
        self
    }

    /// The `fs_game` set, if any.
    pub fn fs_game(&self) -> Option<&str> {
        self.fs_game.as_deref()
    }

    /// `<fs_game>/mod.ff`, if `fs_game` is set and holds one
    /// (`DB_ModFileExists`).
    pub fn mod_zone(&self) -> Option<PathBuf> {
        self.find(self.fs_game.as_deref()?, "mod.ff")
    }

    /// `file` in the folder `dir` of the home folder, else of the install, names matched
    /// case-blind, as Windows opens `mods/` for `Mods/`.
    fn find(&self, dir: &str, file: &str) -> Option<PathBuf> {
        let dirs = self.home.layer(dir);
        (dirs.iter().rev()).find_map(|d| Some(d.path.join(find_ci(&d.path, file)?)))
    }

    /// `mod` comes from the `fs_game` directory, any other zone from `zone/<language>/`, else from
    /// `usermaps/<map>/<name>.ff` (iw3mp.exe 0x48a7a0).
    pub fn zone_file(&self, language: &str, name: &str) -> Option<ZoneFile> {
        if !is_zone_name(name) {
            return None;
        }
        if name.eq_ignore_ascii_case("mod") {
            return self.mod_zone().map(|path| ZoneFile {
                path,
                origin: ZoneOrigin::Mod,
            });
        }
        let stock = self.zone(language, name);
        if stock.is_file() {
            return Some(ZoneFile {
                path: stock,
                origin: ZoneOrigin::Stock,
            });
        }
        let (dir, file) = usermap_zone(name);
        Some(ZoneFile {
            path: self.find(&dir, &file)?,
            origin: ZoneOrigin::Usermaps,
        })
    }

    /// Whether zone `name` is the game's own: no mod's and no usermap's.
    pub fn is_stock_zone(&self, name: &str) -> bool {
        self.zone_file("english", name)
            .is_some_and(|z| z.origin == ZoneOrigin::Stock)
    }

    /// Whether a multiplayer map `name` is installed, by its zone's name:
    /// `mp_...`, and no loading screen's `<map>_load`. `zone/<language>/`
    /// holds the single-player maps and the common zones as well.
    pub fn has_mp_map(&self, language: &str, name: &str) -> bool {
        let name = name.to_ascii_lowercase();
        name.starts_with("mp_")
            && !name.ends_with("_load")
            && self.zone_file(language, &name).is_some()
    }

    /// The stock maps [`Self::has_mp_map`] finds.
    pub fn mp_maps(&self, language: &str) -> Result<Vec<String>> {
        let zones = self.zones(language)?;
        let stems = zones.iter().filter_map(|p| p.file_stem()?.to_str());
        Ok(stems
            .filter(|n| self.has_mp_map(language, n))
            .map(str::to_string)
            .collect())
    }

    /// [`Self::zone_file`]'s path, else the stock path (for the error).
    /// A name that is no plain zone name ([`is_zone_name`]) is refused.
    pub fn zone_path(&self, language: &str, name: &str) -> Result<PathBuf> {
        ensure!(is_zone_name(name), "zone name {name:?} refused");
        Ok(self
            .zone_file(language, name)
            .map_or_else(|| self.zone(language, name), |z| z.path))
    }

    /// The directories whose iwds the search path holds, lowest priority first (`FS_Startup`;
    /// `DB_AddUserMapDir` only under a set `fs_game`, cod4-fastfile.md 13).
    pub fn iwd_dirs(&self) -> Vec<GameDir> {
        let mut out = self.home.layer("main");
        if let Some(game) = &self.fs_game {
            let map = self.map.as_ref().map(|m| format!("usermaps/{m}"));
            out.extend(map.into_iter().flat_map(|m| self.home.layer(&m)));
            out.extend(self.home.layer(game));
        }
        out
    }

    /// The search path over [`Self::iwd_dirs`]. On a pure server it holds
    /// the iwds the server lists and the `localized_*` ones, on any other
    /// every iwd, but of a mod's iwd and its updated copies the server's.
    pub fn open_iwds(&self) -> Result<Pk3Fs> {
        let checksum = |crcs: &[u32]| iwd_checksum(crcs, 0);
        Pk3Fs::open_iwd_dirs_on(self.iwd_dirs(), &self.iwds, Some(checksum))
    }

    pub fn root(&self) -> &Path {
        self.home.install()
    }

    pub fn home(&self) -> &Home {
        &self.home
    }

    /// The language of the install's stock zones (`english`, `german`).
    pub fn language(&self) -> &str {
        &self.language
    }

    /// `zone/<language>/`, where the stock fastfiles sit. A localized
    /// install ships only its own language's directory, so a `language` it
    /// lacks (every caller asks for `english`) reads the one it has.
    pub fn zone_dir(&self, language: &str) -> PathBuf {
        let dir = self.zone.join(language);
        if dir.is_dir() {
            dir
        } else {
            self.zone.join(&self.language)
        }
    }

    /// Every `.ff` in `zone/<language>/`, sorted by name.
    pub fn zones(&self, language: &str) -> Result<Vec<PathBuf>> {
        let dir = self.zone_dir(language);
        let mut out = Vec::new();
        for entry in std::fs::read_dir(&dir).with_context(|| format!("{}", dir.display()))? {
            let path = entry?.path();
            if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("ff"))
            {
                out.push(path);
            }
        }
        out.sort();
        Ok(out)
    }

    /// The zone file `name` (`code_post_gfx_mp`) in `zone/<language>/`.
    pub fn zone(&self, language: &str, name: &str) -> PathBuf {
        self.zone_dir(language).join(format!("{name}.ff"))
    }
}

impl Install {
    /// The localized strings of `zone/<language>/localized_code_post_gfx_mp.ff`,
    /// by name: the engine's own `EXE_*` lines, the connect refusals among
    /// them.
    pub fn code_strings(
        &self,
        language: &str,
    ) -> Result<std::collections::HashMap<String, String>> {
        let path = self.zone(language, "localized_code_post_gfx_mp");
        let walked = crate::walk::walk_file(&path, Default::default())?;
        Ok(walked
            .assets
            .localize
            .iter()
            .filter_map(|l| Some((l.name.clone(), l.value.clone()?)))
            .collect())
    }
}

/// Whether `name` (a server's `mapname`, a zone list's entry) can name a
/// zone: one path component, no `..`, root, drive or control byte.
pub fn is_zone_name(name: &str) -> bool {
    vcod_common::game_dir::confined_component(Path::new(""), name).is_some()
}

/// The language directory under `zone`: `english` when there is
/// one, else the first by name that holds `common_mp.ff`, else `english`.
fn zone_language(zone: &Path) -> String {
    if zone.join("english").is_dir() {
        return "english".into();
    }
    let mut langs: Vec<String> = std::fs::read_dir(zone)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("common_mp.ff").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    langs.sort();
    langs.into_iter().next().unwrap_or_else(|| "english".into())
}

#[cfg(test)]
mod tests {
    use super::{Home, Install, ZoneOrigin};

    #[test]
    fn a_localized_install_reads_its_own_zone_directory() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("zone/german")).unwrap();
        for f in ["zone/german/common_mp.ff", "zone/german/mp_crash.ff"] {
            std::fs::write(root.join(f), b"").unwrap();
        }
        let i = Install::at(root).unwrap();
        assert_eq!(i.language(), "german");
        assert_eq!(i.zone_dir("english"), root.join("zone/german"));
        let z = i.zone_file("english", "mp_crash").unwrap();
        assert_eq!(z.path, root.join("zone/german/mp_crash.ff"));
        assert_eq!(i.zones("english").unwrap().len(), 2);
    }

    #[test]
    fn zone_search_follows_db_build_os_path() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        for d in ["zone/english", "main", "Mods/Demo", "usermaps/mp_x"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        for f in [
            "zone/english/mp_crash.ff",
            "Mods/Demo/mod.ff",
            "usermaps/mp_x/mp_x.ff",
            "usermaps/mp_x/mp_x_load.ff",
        ] {
            std::fs::write(root.join(f), b"").unwrap();
        }
        let stock = Install::at(&root).unwrap();
        assert!(stock.zone_file("english", "mod").is_none());
        let i = stock.clone().with_fs_game(Some("mods\\demo"));
        assert_eq!(i.fs_game(), Some("mods/demo"));
        let m = i.zone_file("english", "mod").unwrap();
        assert_eq!(
            (m.origin, m.path),
            (ZoneOrigin::Mod, root.join("Mods/Demo/mod.ff"))
        );
        let c = i.zone_file("english", "mp_crash").unwrap();
        assert_eq!(c.origin, ZoneOrigin::Stock);
        let l = i.zone_file("english", "mp_x_load").unwrap();
        assert_eq!(
            (l.origin, l.path),
            (
                ZoneOrigin::Usermaps,
                root.join("usermaps/mp_x/mp_x_load.ff")
            )
        );
        assert!(i.zone_file("english", "mp_y").is_none());
        let own = ["mp_crash", "mod", "mp_x"].map(|z| i.is_stock_zone(z));
        assert_eq!(own, [true, false, false], "whose menus a zone's are");
        // A server's mapname is one plain name, never a path.
        std::fs::write(root.join("zone/x.ff"), b"").unwrap();
        for bad in [
            "../x",
            "/x",
            "//h/s/x",
            "english/../x",
            "\\\\h\\s\\x",
            "C:x",
        ] {
            assert!(i.zone_file("english", bad).is_none(), "{bad}");
            assert!(i.zone_path("english", bad).is_err(), "{bad}");
        }
        assert_eq!(
            i.zone_path("english", "mp_crash").unwrap(),
            root.join("zone/english/mp_crash.ff")
        );
        // `usermaps/<map>/`'s iwds sit between `main/`'s and the mod's,
        // and only under an `fs_game`.
        let paths = |i: Install| i.iwd_dirs().into_iter().map(|d| d.path).collect::<Vec<_>>();
        assert_eq!(
            paths(i.clone().with_map(Some("mp_x"))),
            [
                root.join("main"),
                root.join("usermaps/mp_x"),
                root.join("Mods/Demo")
            ]
        );
        assert_eq!(
            paths(stock.clone().with_map(Some("mp_x"))),
            [root.join("main")]
        );
        assert_eq!(
            paths(i.clone().with_fs_game(Some("../x"))),
            [root.join("main")]
        );
        assert!(i.with_fs_game(Some("")).fs_game().is_none());

        let own = tempfile::tempdir().unwrap();
        for f in ["mods/demo/mod.ff", "usermaps/mp_y/mp_y.ff", "zone/mp_z.ff"] {
            let f = own.path().join(f);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, b"").unwrap();
        }
        let home = Home::new(&root, Some(own.path()));
        let i = Install::at(home).unwrap().with_fs_game(Some("mods/demo"));
        assert_eq!(i.mod_zone(), Some(own.path().join("mods/demo/mod.ff")));
        let path = |name| i.zone_file("english", name).map(|z| z.path);
        assert_eq!(path("mp_y"), Some(own.path().join("usermaps/mp_y/mp_y.ff")));
        assert_eq!(path("mp_x"), Some(root.join("usermaps/mp_x/mp_x.ff")));
        assert_eq!(path("mp_z"), None, "zone/ is the install's");
        assert_eq!(paths(i.with_map(Some("mp_y"))).len(), 4);
    }

    /// An install copied with other cases loads its zones and its iwds.
    #[test]
    fn an_install_in_another_case_is_found() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for d in ["Zone/english", "MAIN"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(root.join("Zone/english/mp_crash.ff"), b"").unwrap();
        let i = Install::at(root).unwrap();
        assert!(i.has_mp_map("english", "mp_crash"));
        assert_eq!(i.iwd_dirs()[0].path, root.join("MAIN"));
    }

    #[test]
    fn code_strings_hold_the_cd_key_refusals() {
        let Some(install) = crate::testing::cod4_install() else {
            return;
        };
        let s = install.code_strings("english").unwrap();
        for k in [
            "EXE_AWAITINGCDKEYAUTH",
            "EXE_ERR_INVALID_CD_KEY",
            "EXE_ERR_CDKEY_IN_USE",
            "EXE_ERR_BAD_CDKEY",
        ] {
            assert!(s.contains_key(k), "{k} missing; {} strings", s.len());
        }
    }
}
