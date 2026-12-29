//! The paks that came from servers: `vcod_downloads.txt` in `main/`, a line for each. Off a server
//! that uses it a menu or a config of such a pak does not count ([`super::Pk3Fs::trusted`]).

use std::collections::HashSet;
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use super::{GameDir, PakInfo};
use crate::game_dir::Home;
use crate::text::utf8_or_latin1;

pub const FILE: &str = "vcod_downloads.txt";

/// Writes down what one server sends.
#[derive(Clone, Debug)]
pub struct DownloadList {
    root: PathBuf,
    /// `main/` for every game: a UO client's search path holds it too.
    file: PathBuf,
    server: String,
    date: String,
}

impl DownloadList {
    /// `date` holds no space.
    pub fn new(home: &Home, server: Option<SocketAddr>, date: String) -> DownloadList {
        DownloadList {
            root: home.root().to_path_buf(),
            file: home.write("main").join(FILE),
            server: server.map_or_else(|| "?".into(), |a| a.to_string()),
            date,
        }
    }

    /// `<dir>/<file> <checksum> <server> <date>` for `pak`, before it lands below the root.
    pub fn add(&self, pak: &Path, checksum: i32) -> std::io::Result<()> {
        let parts = pak.strip_prefix(&self.root).unwrap_or(pak).iter();
        let name: Vec<_> = parts.map(|p| p.to_string_lossy()).collect();
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // An editor may leave the last line without its end.
        let open = match std::fs::read(&self.file) {
            Ok(text) => !text.is_empty() && !text.ends_with(b"\n"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => return Err(e),
        };
        let line = format!(
            "{}{} {checksum} {} {}\n",
            if open { "\n" } else { "" },
            name.join("/"),
            self.server,
            self.date
        );
        (std::fs::OpenOptions::new().create(true).append(true))
            .open(&self.file)?
            .write_all(line.as_bytes())
    }
}

/// What the lists of a search path name: [`PakInfo::qualified_name`] in lower case and the
/// checksum, so a player's own pak of the same name is not one of them.
#[derive(Clone, Default)]
pub(super) struct SentPaks(HashSet<(String, i32)>);

impl SentPaks {
    pub(super) fn read(dirs: &[GameDir]) -> SentPaks {
        let mut sent = HashSet::new();
        for file in (dirs.iter().filter(|d| d.game == "main")).map(|d| d.path.join(FILE)) {
            match std::fs::read(&file) {
                Ok(text) => sent.extend(text.split(|&b| b == b'\n').filter_map(entry)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => log::warn!("cannot read {}: {e}", file.display()),
            }
        }
        SentPaks(sent)
    }

    pub(super) fn holds(&self, pak: &PakInfo) -> bool {
        !self.0.is_empty()
            && (self.0).contains(&(pak.qualified_name().to_lowercase(), pak.checksum))
    }
}

/// Read from its end: the name comes first and is the server's.
fn entry(line: &[u8]) -> Option<(String, i32)> {
    let line = utf8_or_latin1(line.to_vec());
    let mut words = line.trim_end().rsplitn(4, ' ');
    let checksum = words.nth(2)?.parse().ok()?;
    let (name, _) = words.next()?.rsplit_once('.')?;
    // The byte order mark is an editor's.
    let name = name.trim_start_matches('\u{feff}');
    Some((name.to_lowercase(), checksum))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asset_source::AssetSource;
    use crate::game::Game;
    use crate::pk3::{Pk3Fs, ServerPaks};
    use crate::testing::pk3_with;

    const MENU: &str = "ui_mp/main.menu";

    #[test]
    fn a_pak_that_a_server_sent_gives_menus_on_its_server_only() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let home = Home::from(root);
        let list = || DownloadList::new(&home, None, "20261228-120000".into());
        let write = |file: &str, entries: &[(&str, &[u8])]| {
            let pak = root.join(file);
            std::fs::create_dir_all(pak.parent().unwrap()).unwrap();
            std::fs::write(&pak, pk3_with(entries)).unwrap();
            let sums = crate::pak_checksum::pak_checksums(&pak, 0).unwrap();
            (pak, sums.checksum)
        };
        let send = |file: &str, entries: &[(&str, &[u8])]| {
            let (pak, sum) = write(file, entries);
            list().add(&pak, sum).unwrap();
            sum
        };
        let open = |base: &str, fs_game: Option<&str>, systeminfo: &str| {
            let lists = ServerPaks::of(systeminfo, Game::Cod1);
            let dirs = home.search(Game::Cod1, base, fs_game);
            Pk3Fs::open_dirs(Game::Cod1, dirs, Some(&lists), false).unwrap()
        };
        let menu = |fs: &Pk3Fs| String::from_utf8(fs.trusted().read(MENU).unwrap()).unwrap();

        write("main/pak0.pk3", &[(MENU, b"stock")]);
        write("main/yours.pk3", &[(MENU, b"yours")]);
        // Two names that fold to one path.
        let hostile: [(&str, &[u8]); 4] = [
            (MENU, b"a"),
            ("UI_MP\\Main.menu", b"A"),
            ("ui_mp/new.menu", b"a"),
            ("maps/mp/mp_a.bsp", b"a"),
        ];
        let a = send("main/zzz_a.pk3", &hostile);
        send("main/zzz_b.pk3", &[(MENU, b"b")]);

        let off = open("main", None, "");
        assert_eq!(menu(&off), "yours", "off its server");
        assert!(!off.trusted().exists("ui_mp/new.menu"));
        assert!(off.read("maps/mp/mp_a.bsp").is_some(), "maps stay");
        assert_eq!(off.read(MENU).unwrap(), b"b", "every other read stays");
        assert_eq!(off.distrusted(), 2);
        let uses_a = format!("\\sv_referencedPaks\\{a}\\sv_referencedPakNames\\main/zzz_a");
        assert_eq!(menu(&open("main", None, &uses_a)), "A", "on its server");
        let on = ServerPaks::of(&uses_a, Game::Cod1);
        assert!(!off.reads_same_under(&on), "the join must open it again");
        let other = "\\sv_referencedPaks\\5\\fs_game\\main";
        assert_eq!(menu(&open("main", None, other)), "yours", "another server");
        assert!(off.reads_same_under(&ServerPaks::of(other, Game::Cod1)));

        send("uo/zzz_u.pk3", &[(MENU, b"u")]);
        assert_eq!(menu(&open("uo", None, "")), "yours", "UO, both folders");
        send("mods/x/m.pk3", &[(MENU, b"m")]);
        assert_eq!(menu(&open("main", Some("mods/x"), "")), "yours");
        let on = open("main", Some("mods/x"), "\\fs_game\\Mods/x");
        assert_eq!(menu(&on), "m", "the server's mod");

        // The player's own pak under a name that is in the list.
        write("main/zzz_b.pk3", &[(MENU, b"newer")]);
        assert_eq!(menu(&open("main", None, "")), "newer");
        write("main/zzz_b.pk3", &[(MENU, b"b")]);
        // The list out of an editor: other line ends, a mark, no last line end.
        let file = root.join("main").join(FILE);
        let text = std::fs::read_to_string(&file).unwrap();
        let text = format!("\u{feff}{}", text.trim_end().replace('\n', "\r\n"));
        std::fs::write(&file, text).unwrap();
        send("main/zzz_c.pk3", &[(MENU, b"c")]);
        assert_eq!(menu(&open("main", None, "")), "yours", "an edited list");
        // Without its line a pak counts again.
        std::fs::remove_file(&file).unwrap();
        assert_eq!(menu(&open("main", None, "")), "c");
    }
}
