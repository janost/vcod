//! `ban.txt` (`%i %s\r\n`, guid and cleaned name a line) and the 16 temporary
//! bans of 1.5b, UO and CoD2 (cod11-server-handshake.md, "Permanent bans on
//! 1.5"; cod2-protocol.md 17.7). 1.1d's bans go to the authorize server; vcod
//! keeps them here too. Retail's guid comes from that server, which vcod never
//! asks: an off-LAN client's IPv4 address stands in for it ([`guid_of`]).
//! Addresses are CoD2 1.3's, 1.5b's beside them.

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

/// The guid vcod gives a client from `addr`: 0 on the game's LAN, as on retail
/// (CoD2 0x808d18e, 1.5b 0x80889d0), else the IPv4 address as a big-endian
/// `i32`.
pub fn guid_of(lan: Lan, addr: SocketAddr) -> i32 {
    match addr.ip() {
        IpAddr::V4(v4) if !lan.is_lan(addr.ip()) => u32::from(v4) as i32,
        _ => 0,
    }
}

/// A client's GUID as its game's authorize server names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Guid {
    /// 1.5's, UO's and CoD2's `%i`, 0 for none.
    Num(i32),
    /// CoD4's text, empty for none.
    Text(String),
}

impl Guid {
    pub fn is_none(&self) -> bool {
        match self {
            Guid::Num(n) => *n == 0,
            Guid::Text(t) => t.is_empty(),
        }
    }

    /// As the prints that name a client show it: `%i`, CoD4's `"%s"`.
    pub fn shown(&self) -> String {
        match self {
            Guid::Num(n) => n.to_string(),
            Guid::Text(t) => format!("\"{t}\""),
        }
    }
}

/// As `ban.txt` holds it.
impl std::fmt::Display for Guid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Guid::Num(n) => n.fmt(f),
            Guid::Text(t) => t.fmt(f),
        }
    }
}

impl From<i32> for Guid {
    fn from(n: i32) -> Guid {
        Guid::Num(n)
    }
}

impl From<&str> for Guid {
    fn from(t: &str) -> Guid {
        Guid::Text(t.to_string())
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
            let num = crate::game::builtins::cvar::atoi(&vcod_common::text::latin1(tok));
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

    /// `SV_IsBannedGuid` (0x808d630, CoD4 1.7 0x816ec34): no GUID is never
    /// banned; otherwise each line's first token against `guid`, a number's
    /// `atoi`'d, a text's with `strcmp`, the rest of the line skipped.
    pub fn is_banned(&mut self, guid: impl Into<Guid>) -> bool {
        let guid = guid.into();
        if guid.is_none() {
            return false;
        }
        self.refresh();
        let ids = [&self.ids, &self.held_ids];
        match guid {
            Guid::Num(n) => ids.iter().any(|i| i.nums.contains(&n)),
            Guid::Text(t) => {
                let t = file_bytes(&t);
                ids.iter().any(|i| i.texts.contains(&t))
            }
        }
    }

    /// `SV_BanClient`'s append (0x808d75a, CoD4 1.7 0x823137f): the GUID and
    /// the cleaned name. A line the file does not take is held in memory.
    pub fn append(&mut self, guid: impl std::fmt::Display, name: &str) {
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

    /// `SV_UnbanClient` (0x808d886): cuts each line whose text past the guid is
    /// `name`, ignoring case. `None` without a file, else the count cut. On an
    /// error the file is as it was.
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

/// The temporary bans at 0x844010c (CoD4 1.7's 0x816e808): who was kicked and
/// the `svs.time` of it. A client is held by either of the GUIDs vcod gives him.
#[derive(Default)]
pub struct TempBans {
    entries: Vec<(Vec<Guid>, i32)>,
}

impl TempBans {
    /// `FUN_0808d72e`: a full table gives up its oldest entry
    /// (`FUN_0808d6ce`). vcod's keeps one entry a client.
    pub fn add(&mut self, guids: Vec<Guid>, now: i32) {
        if guids.is_empty() {
            return;
        }
        self.entries.retain(|(g, _)| *g != guids);
        if self.entries.len() == TEMP_BANS {
            let oldest = (0..TEMP_BANS).min_by_key(|&i| self.entries[i].1);
            self.entries.remove(oldest.unwrap_or(0));
        }
        self.entries.push((guids, now));
    }

    /// `FUN_0808d5ac`: an entry with one of `guids` whose age is not above
    /// `sv_kickBanTime` seconds, the dvar read now.
    pub fn banned(&self, guids: &[Guid], now: i32, kick_ban_time: f32) -> bool {
        self.entries.iter().any(|(held, t)| {
            held.iter().any(|g| guids.contains(g))
                && now.wrapping_sub(*t) as f32 <= 1000.0 * kick_ban_time
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An append goes on the end, as retail's does.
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

    /// Handshake doc, "Permanent bans on 1.5": both dups go, a last line with
    /// no line end is missed, blanks after the guid are skipped.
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
        let id = |g: i32| vec![Guid::Num(g)];
        t.add(id(7), 1000);
        assert!(t.banned(&id(7), 301_000, 300.0));
        assert!(!t.banned(&id(7), 301_001, 300.0));
        t.add(Vec::new(), 1000);
        assert!(!t.banned(&[], 1000, 300.0), "a client with no guid");
        for g in 100..115 {
            t.add(id(g), 2000 + g);
        }
        for _ in 0..20 {
            t.add(id(114), 2114);
        }
        assert!(t.banned(&id(7), 5000, 300.0), "one client kicked again");
        // Full: the next goes over guid 7's, the oldest.
        t.add(vec!["ab".into(), "200".into()], 5000);
        assert!(!t.banned(&id(7), 5000, 300.0) && t.banned(&["200".into()], 5000, 300.0));
        assert!(!t.banned(&["cd".into()], 5000, 300.0));
        assert!(t.banned(&id(100), 5000, 300.0));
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

    /// `\r\n` lines included.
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

    /// `<ip> <name>` lines become guids; comments and guid lines stay.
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

    /// By its time and length.
    #[test]
    fn a_check_reads_the_file_only_after_a_change() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("ban.txt");
        let mut f = BanFile::open(path.clone());
        assert!(!f.is_banned(42));
        std::fs::write(&path, "42 Foo\r\n").unwrap();
        assert!(f.is_banned(42) && f.is_banned("42") && !f.is_banned("4"));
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
