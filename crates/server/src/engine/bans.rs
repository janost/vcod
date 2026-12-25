//! `ban.txt` and the temporary bans. 1.5b, UO 1.51b and CoD2 1.3 keep
//! the same file, a `%i %s\r\n` guid and cleaned name a line, read whole
//! at every check (vcod: when it changed), and the same 16-entry temporary
//! table `tempBan*` (CoD2's `kick`) fills (cod11-server-handshake.md, "Permanent bans
//! on 1.5"; cod2-protocol.md 17.7). Addresses are CoD2 1.3's, 1.5b's
//! beside them. 1.1d keeps no file: its bans go to the authorize server,
//! and vcod's stand-in for that list is this file too.
//!
//! Retail's guid comes from the authorize server's `ipAuthorize accept`,
//! which vcod never asks: an off-LAN client's IPv4 address stands in for it
//! ([`guid_of`]), and a LAN client has 0, as on retail.

use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::{ErrorKind, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use vcod_common::files::{read_if_any, takes_files, write_whole};

use crate::engine::Lan;

/// The temporary table's size (CoD2 `FUN_0808d6ce`'s `0xf <` bound, 1.5b
/// 0x8089096's loop over 0x83e1e0c).
pub const TEMP_BANS: usize = 16;

/// The guid vcod gives a client from `addr`: 0 on the game's LAN, where
/// retail never asks the authorize server (CoD2 `SV_GetChallenge`
/// 0x808d18e, 1.5b 0x80889d0), else the IPv4 address read as a big-endian
/// `i32`.
pub fn guid_of(lan: Lan, addr: SocketAddr) -> i32 {
    match addr.ip() {
        IpAddr::V4(v4) if !lan.is_lan(addr.ip()) => u32::from(v4) as i32,
        _ => 0,
    }
}

/// What the lines of a `ban.txt` ban: each one's first token, `atoi`'d for
/// CoD1 and CoD2, as it stands for CoD4.
#[derive(Default)]
struct Ids {
    nums: HashSet<i32>,
    texts: HashSet<Vec<u8>>,
}

impl Ids {
    fn add(&mut self, text: &[u8]) {
        let mut pos = 0;
        while let Some(tok) = parse_token(text, &mut pos) {
            let num = crate::game::builtins::cvar::atoi(&String::from_utf8_lossy(tok));
            self.nums.insert(num);
            self.texts.insert(tok.to_vec());
            skip_rest_of_line(text, &mut pos);
        }
    }

    fn of(text: &[u8]) -> Ids {
        let mut ids = Ids::default();
        ids.add(text);
        ids
    }
}

/// `ban.txt`, kept byte for byte. With a path every ban and unban goes to
/// the file, as on retail, and a check reads it again once it changed. A
/// file that does not read keeps what was last read in force.
#[derive(Default)]
pub struct BanFile {
    path: Option<PathBuf>,
    /// The file's ids and the time and length it had when they were read.
    ids: Ids,
    stamp: Option<(SystemTime, u64)>,
    /// The lines in memory only: all of them without a path, else those the
    /// file did not take. `None` without a path is retail's missing file.
    held: Option<Vec<u8>>,
    held_ids: Ids,
}

impl BanFile {
    pub fn at(path: PathBuf) -> BanFile {
        BanFile {
            path: Some(path),
            ..BanFile::default()
        }
    }

    /// [`BanFile::at`], after rewriting vcod's older `<ip> <name>` lines as
    /// guid lines, a copy kept as `<path>.old`. Logs what it holds, and
    /// whether it takes a ban.
    pub fn open(path: PathBuf) -> BanFile {
        let mut f = BanFile::at(path.clone());
        if let Ok(Some(text)) = read_if_any(&path)
            && let Some(new) = migrate(&text)
        {
            let mut old = path.clone().into_os_string();
            old.push(".old");
            match std::fs::copy(&path, &old).and_then(|_| write_whole(&path, &new)) {
                Ok(()) => log::info!("ban file: rewrote vcod's old `<ip> <name>` lines as guids"),
                Err(e) => log::error!("rewriting {}: {e}", path.display()),
            }
        }
        f.refresh();
        log::info!("bans: {} in {}", f.ids.texts.len(), path.display());
        let dir = path.parent().unwrap_or(Path::new(""));
        if let Err(e) = std::fs::create_dir_all(dir).and_then(|()| takes_files(dir)) {
            log::warn!(
                "bans: cannot write {} ({e}), bans last until this process exits",
                path.display()
            );
        }
        f
    }

    fn hold(&mut self, text: &[u8]) {
        self.held.get_or_insert_default().extend_from_slice(text);
        self.held_ids.add(text);
    }

    /// Reads the file again if its time or length changed.
    fn refresh(&mut self) {
        let Some(p) = &self.path else {
            return;
        };
        let read = match std::fs::metadata(p) {
            Ok(m) => {
                let stamp = (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len());
                if self.stamp == Some(stamp) {
                    return;
                }
                std::fs::read(p).map(|text| (Ids::of(&text), Some(stamp)))
            }
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                Ok(Default::default())
            }
            Err(e) => Err(e),
        };
        match read {
            Ok((ids, stamp)) => (self.ids, self.stamp) = (ids, stamp),
            Err(e) => log::warn!("reading {}: {e}", p.display()),
        }
    }

    /// `SV_IsBannedGuid` (0x808d630): 0 is never banned; otherwise each
    /// line's first token, `atoi`'d, against `guid`, the rest of the line
    /// skipped.
    pub fn is_banned(&mut self, guid: i32) -> bool {
        if guid == 0 {
            return false;
        }
        self.refresh();
        self.ids.nums.contains(&guid) || self.held_ids.nums.contains(&guid)
    }

    /// CoD4 1.7's `SV_IsBannedGuid` (0x816ec34): an empty GUID is never
    /// banned; otherwise each line's first token against `guid` with
    /// `strcmp`, the rest of the line skipped.
    pub fn lists_guid(&mut self, guid: &str) -> bool {
        if guid.is_empty() {
            return false;
        }
        self.refresh();
        let guid = file_bytes(guid);
        self.ids.texts.contains(&guid) || self.held_ids.texts.contains(&guid)
    }

    /// `SV_BanClient`'s append (0x808d75a): `%i %s\r\n`, the name cleaned.
    pub fn append(&mut self, guid: i32, name: &str) {
        self.append_line(&guid.to_string(), name);
    }

    /// The append with the GUID as text: CoD4 1.7's `%s %s\r\n`
    /// (0x823137f). A line the file does not take is held in memory.
    pub fn append_line(&mut self, guid: &str, name: &str) {
        let line = file_bytes(&format!("{guid} {name}\r\n"));
        let Some(p) = &self.path else {
            self.hold(&line);
            return;
        };
        // Onto the end, as retail's append does: the lines already there
        // are never read back or rewritten.
        let file = OpenOptions::new().create(true).append(true).open(p);
        match file.and_then(|mut f| f.write_all(&line)) {
            Ok(()) => {
                self.ids.add(&line);
                self.stamp = None;
            }
            Err(e) => {
                log::error!(
                    "appending to {}: {e}; the ban of {name} lasts until this process exits",
                    p.display()
                );
                self.hold(&line);
            }
        }
    }

    /// `SV_UnbanClient` (0x808d886): each line whose text past the guid and
    /// the blanks after it is `name`, ignoring case, up to a `\r` or `\n`,
    /// is cut out. `None` without a file, else the count cut. On an error
    /// the file is as it was and nobody is unbanned.
    pub fn unban(&mut self, name: &str) -> std::io::Result<Option<usize>> {
        let want = file_bytes(name);
        let file = match &self.path {
            Some(p) => read_if_any(p)?.map(|text| (p, text)),
            None => None,
        };
        if file.is_none() && self.held.is_none() {
            return Ok(None);
        }
        let mut n = 0;
        if let Some((p, mut text)) = file {
            n = cut_name(&mut text, &want);
            if n > 0 {
                write_whole(p, &text)?;
                (self.ids, self.stamp) = (Ids::of(&text), None);
            }
        }
        if let Some(held) = &mut self.held {
            n += cut_name(held, &want);
            self.held_ids = Ids::of(held);
        }
        Ok(Some(n))
    }

    /// `unbanUser`'s reply (0x80de026, 0x80de044); `None`, no file, is
    /// silent.
    pub fn unban_command(&mut self, arg: &str) -> Option<String> {
        let name = crate::game::say::clean_name(arg);
        match self.unban(&name) {
            Ok(None) => None,
            Ok(Some(0)) => Some(format!("no banned user has name {name}\n")),
            Ok(Some(n)) => Some(format!("unbanned {n} user(s) named {name}\n")),
            Err(e) => {
                log::error!("unbanning {name}: {e}");
                Some(format!("nobody unbanned, the ban file failed: {e}\n"))
            }
        }
    }
}

/// One byte per char, as the console and the wire read them.
fn file_bytes(text: &str) -> Vec<u8> {
    text.chars().map(|c| c as u32 as u8).collect()
}

/// [`BanFile::unban`]'s walk over `b`; the lines cut.
fn cut_name(b: &mut Vec<u8>, want: &[u8]) -> usize {
    let (mut pos, mut n) = (0, 0);
    loop {
        let start = pos;
        if parse_token(b, &mut pos).is_none() {
            return n;
        }
        while pos < b.len() && b[pos] < b'!' {
            pos += 1;
        }
        let rest = &b[pos..];
        let hit = rest.len() > want.len()
            && rest[..want.len()].eq_ignore_ascii_case(want)
            && matches!(rest[want.len()], b'\r' | b'\n');
        skip_rest_of_line(b, &mut pos);
        if hit {
            n += 1;
            b.drain(start..pos);
            pos = start;
        }
    }
}

/// `text` with each line that starts with a dotted quad written as the
/// guid line [`BanFile::append`] makes; `None` when there is none.
fn migrate(text: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len());
    let mut any = false;
    for line in text.split_inclusive(|&c| c == b'\n') {
        let body = line.trim_ascii();
        let end = body.iter().position(u8::is_ascii_whitespace);
        let (first, name) = body.split_at(end.unwrap_or(body.len()));
        let ip = std::str::from_utf8(first).ok();
        match ip.and_then(|ip| ip.parse::<Ipv4Addr>().ok()) {
            Some(ip) => {
                any = true;
                out.extend_from_slice(format!("{} ", u32::from(ip) as i32).as_bytes());
                out.extend_from_slice(name.trim_ascii());
                out.extend_from_slice(b"\r\n");
            }
            None => out.extend_from_slice(line),
        }
    }
    any.then_some(out)
}

/// `Com_Parse` over `b` from `pos`: blanks and `//` comments skipped, then
/// a quoted string or a run of printable characters.
fn parse_token<'a>(b: &'a [u8], pos: &mut usize) -> Option<&'a [u8]> {
    loop {
        while *pos < b.len() && b[*pos] <= b' ' {
            *pos += 1;
        }
        if b[*pos..].starts_with(b"//") {
            skip_rest_of_line(b, pos);
            continue;
        }
        break;
    }
    if *pos >= b.len() {
        return None;
    }
    let start = *pos;
    if b[start] == b'"' {
        *pos += 1;
        let s = *pos;
        while *pos < b.len() && b[*pos] != b'"' {
            *pos += 1;
        }
        let t = &b[s..*pos];
        *pos = (*pos + 1).min(b.len());
        Some(t)
    } else {
        while *pos < b.len() && b[*pos] > b' ' {
            *pos += 1;
        }
        Some(&b[start..*pos])
    }
}

/// `Com_SkipRestOfLine` (0x80b6f90): past the next `\n`.
fn skip_rest_of_line(b: &[u8], pos: &mut usize) {
    while *pos < b.len() {
        *pos += 1;
        if b[*pos - 1] == b'\n' {
            break;
        }
    }
}

/// The temporary bans at 0x844010c: a guid and the `svs.time` it was put
/// in, 0 a free entry.
#[derive(Default)]
pub struct TempBans {
    entries: [(i32, i32); TEMP_BANS],
}

impl TempBans {
    /// `FUN_0808d72e`: the first free entry, else the oldest
    /// (`FUN_0808d6ce`).
    pub fn add(&mut self, guid: i32, now: i32) {
        let mut oldest = 0;
        let mut at = None;
        for (i, &(g, t)) in self.entries.iter().enumerate() {
            if g == 0 {
                at = Some(i);
                break;
            }
            if t < self.entries[oldest].1 {
                oldest = i;
            }
        }
        self.entries[at.unwrap_or(oldest)] = (guid, now);
    }

    /// `FUN_0808d5ac`: an entry for a non-zero `guid` whose age is not
    /// above `sv_kickBanTime` seconds, the dvar read now.
    pub fn banned(&self, guid: i32, now: i32, kick_ban_time: f32) -> bool {
        guid != 0
            && self
                .entries
                .iter()
                .any(|&(g, t)| g == guid && now.wrapping_sub(t) as f32 <= 1000.0 * kick_ban_time)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An append goes on the end of the file as retail's does: a file
    /// this process cannot read keeps its lines (BUG-155).
    #[cfg(unix)]
    #[test]
    fn an_append_keeps_lines_it_could_not_read() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("ban.txt");
        std::fs::write(&p, "111 Old\r\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o200)).unwrap();
        let mut f = BanFile::at(p.clone());
        f.append(222, "New");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert_eq!(text, "111 Old\r\n222 New\r\n");
    }

    #[test]
    fn the_file_holds_guids_and_unbans_by_name() {
        let tmp = tempfile::tempdir().unwrap();
        let no_dir = BanFile::at(tmp.path().join("none/ban.txt"));
        for (mut f, case) in [
            (BanFile::default(), "no path"),
            (no_dir, "a file that takes no line"),
        ] {
            assert!(!f.is_banned(12345), "{case}");
            assert_eq!(f.unban("x").unwrap(), None, "{case}");
            f.append(12345, "Foo");
            f.append(67890, "Bar");
            assert!(f.is_banned(12345) && f.is_banned(67890), "{case}");
            assert!(!f.is_banned(0), "{case}");
            assert_eq!(f.unban("foo").unwrap(), Some(1), "{case}");
            assert_eq!(f.held.as_deref(), Some(&b"67890 Bar\r\n"[..]), "{case}");
            assert!(!f.is_banned(12345), "{case}");
            assert_eq!(f.unban("foo").unwrap(), Some(0), "{case}");
        }
    }

    /// The 1.5b walk this one shares (handshake doc, "Permanent bans
    /// on 1.5"): both dups go, a last line with no line end is missed, blanks
    /// after the guid are skipped.
    #[test]
    fn unban_walks_the_lines_as_retail() {
        let mut f = BanFile::default();
        f.hold(b"1 Dup\n2 dup\r\n5   Spaced Name\r\n4 Baz");
        assert_eq!(f.unban("dup").unwrap(), Some(2));
        assert_eq!(f.unban("spaced name").unwrap(), Some(1));
        assert_eq!(f.unban("baz").unwrap(), Some(0));
        assert_eq!(f.held.as_deref(), Some(&b"4 Baz"[..]));
        assert!(f.is_banned(4));
    }

    #[test]
    fn temp_bans_age_out_and_reuse_the_oldest() {
        let mut t = TempBans::default();
        t.add(7, 1000);
        assert!(t.banned(7, 301_000, 300.0));
        assert!(!t.banned(7, 301_001, 300.0));
        assert!(!t.banned(0, 1000, 300.0));
        for g in 100..115 {
            t.add(g, 2000 + g);
        }
        // Full: the next goes over guid 7's, the oldest.
        t.add(200, 5000);
        assert!(!t.banned(7, 5000, 300.0) && t.banned(200, 5000, 300.0));
        assert!(t.banned(100, 5000, 300.0));
    }

    #[test]
    fn a_lan_client_has_no_guid() {
        // CoD1's LAN test reads the host's own addresses, so only CoD2's
        // fixed private blocks are checked here.
        assert_eq!(guid_of(Lan::Cod2, "192.168.1.5:28960".parse().unwrap()), 0);
        for lan in [Lan::Cod1, Lan::Cod2] {
            assert_eq!(guid_of(lan, "127.0.0.1:28960".parse().unwrap()), 0);
            assert_eq!(
                guid_of(lan, "203.0.113.7:28960".parse().unwrap()),
                0xcb00_7107u32 as i32
            );
        }
    }

    /// Retail's `ban.txt` round trip: what `append` writes, a fresh
    /// `BanFile` on the same path reads, `\r\n` lines included.
    #[test]
    fn the_file_round_trips_on_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        let path = dir.join("ban.txt");
        let mut f = BanFile::open(path.clone());
        assert_eq!(f.unban("x").unwrap(), None);
        f.append(-889163513, "Some One");
        f.append(42, "Two");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "-889163513 Some One\r\n42 Two\r\n"
        );
        let mut again = BanFile::open(path.clone());
        assert!(again.is_banned(-889163513) && again.is_banned(42));
        assert_eq!(again.unban("some one").unwrap(), Some(1));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "42 Two\r\n");

        let old = b"// M\xFCller\r\n42 Jos\xE9\r\n7 Foo\r\n";
        std::fs::write(&path, old).unwrap();
        assert_eq!(again.unban("nobody").unwrap(), Some(0));
        assert_eq!(std::fs::read(&path).unwrap(), old, "nobody cut");
        assert_eq!(again.unban("foo").unwrap(), Some(1));
        let left = b"// M\xFCller\r\n42 Jos\xE9\r\n";
        assert_eq!(std::fs::read(&path).unwrap(), left, "the other lines");
    }

    /// A list vcod wrote as `<ip> <name>` before the guid file is read on,
    /// its addresses as guids; comments and guid lines stay as they are.
    #[test]
    fn an_old_address_list_becomes_guid_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ban.txt");
        std::fs::write(
            &path,
            "// banned\n10.1.2.3\n203.0.113.7  Some One\r\n42 Guid\r\n",
        )
        .unwrap();
        let mut f = BanFile::open(path.clone());
        let ip = |s: &str| guid_of(Lan::Cod1, format!("{s}:1").parse().unwrap());
        assert!(f.is_banned(ip("203.0.113.7")) && f.is_banned(167838211) && f.is_banned(42));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "// banned\n167838211 \r\n-889163513 Some One\r\n42 Guid\r\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("ban.txt.old")).unwrap(),
            "// banned\n10.1.2.3\n203.0.113.7  Some One\r\n42 Guid\r\n"
        );
        // Read on, the rewritten file needs no second pass.
        assert!(migrate(&std::fs::read(&path).unwrap()).is_none());
    }

    /// A hand edit counts at the next check; a file whose time and length
    /// stand is not read again.
    #[test]
    fn a_check_reads_the_file_only_after_a_change() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("ban.txt");
        let mut f = BanFile::open(path.clone());
        assert!(!f.is_banned(42));
        std::fs::write(&path, "42 Foo\r\n").unwrap();
        assert!(f.is_banned(42) && f.lists_guid("42") && !f.lists_guid("4"));
        let at = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::fs::write(&path, "43 Foo\r\n").unwrap();
        let file = OpenOptions::new().write(true).open(&path).unwrap();
        file.set_modified(at).unwrap();
        assert!(f.is_banned(42) && !f.is_banned(43));
        file.set_modified(at + std::time::Duration::from_secs(1))
            .unwrap();
        assert!(!f.is_banned(42) && f.is_banned(43));
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(f.is_banned(43), "a read that failed keeps the bans");
        let reply = f.unban_command("foo").unwrap();
        assert!(reply.starts_with("nobody unbanned"), "{reply}");
        assert!(f.is_banned(43) && path.is_dir(), "an unban that failed");
        std::fs::remove_dir(&path).unwrap();
        assert!(!f.is_banned(43), "no file, no bans");
    }
}
