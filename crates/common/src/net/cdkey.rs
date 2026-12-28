//! CD key authorization, as each retail client does it beside `getchallenge`: fire and forget,
//! skipped for a LAN server (docs/research/cod11-server-handshake.md, "CD key authorization"). The
//! key never reaches a log: [`CdKey`]'s `Debug` hides it.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::files;
use crate::game_dir::main_dir;

/// The env var that overrides the install's key.
pub const ENV: &str = "VCOD_CDKEY";

/// Which retail client's authorization to copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyGame {
    /// CoD 1.1 and 1.5: one key, one authorize server.
    Cod1,
    /// United Offensive's own key.
    Uo,
    Cod2,
    Cod4,
}

impl KeyGame {
    /// The authorize server (`CL_RequestAuthorization`'s
    /// `NET_StringToAdr` and `BigShort` port).
    pub fn authorize_server(self) -> (&'static str, u16) {
        match self {
            KeyGame::Cod1 => ("codauthorize.activision.com", 20500),
            KeyGame::Uo => ("coduoauthorize.activision.com", 20600),
            KeyGame::Cod2 => ("cod2master.activision.com", 20700),
            KeyGame::Cod4 => ("cod4master.activision.com", 20800),
        }
    }
}

/// A key: its first 16 characters, upper case.
#[derive(Clone, PartialEq, Eq)]
pub struct CdKey {
    key: [u8; 16],
}

impl std::fmt::Debug for CdKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CdKey(..)")
    }
}

impl CdKey {
    /// Dashes and spaces dropped, upper cased, the first 16 characters kept. `None` under 16.
    pub fn parse(text: &str) -> Option<CdKey> {
        let chars: Vec<u8> = text
            .bytes()
            .filter(u8::is_ascii_alphanumeric)
            .map(|b| b.to_ascii_uppercase())
            .collect();
        let key: [u8; 16] = chars.get(..16)?.try_into().ok()?;
        Some(CdKey { key })
    }

    fn text(&self) -> &str {
        std::str::from_utf8(&self.key).unwrap_or_default()
    }

    /// `CL_BuildMd5StrFromCDKey`, in hex: over the upper-case key on CoD2, the lower-case one on
    /// CoD4. It goes into `getchallenge 0 "<hash>"` and the authorize server's `PB` field.
    pub fn hash(&self, game: KeyGame) -> String {
        let mut k = self.key;
        if game == KeyGame::Cod4 {
            k.make_ascii_lowercase();
        }
        md5_with_state(&k, COD_MD5_STATE)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// `getKeyAuthorize <cl_anonymous> <key>`, with ` PB <hash>` on CoD2
    /// and CoD4; `cl_anonymous` is 0.
    pub fn key_authorize(&self, game: KeyGame) -> Vec<u8> {
        let text = match game {
            KeyGame::Cod1 | KeyGame::Uo => format!("getKeyAuthorize 0 {}", self.text()),
            KeyGame::Cod2 | KeyGame::Cod4 => {
                format!("getKeyAuthorize 0 {} PB {}", self.text(), self.hash(game))
            }
        };
        let mut p = vec![0xff; 4];
        p.extend_from_slice(text.as_bytes());
        p
    }
}

static INSTALL: OnceLock<PathBuf> = OnceLock::new();

/// vcod's own config directory, where [`store`] saves the keys the retail
/// clients keep in the registry. Unset (tests) saves nothing.
static CONFIG: OnceLock<PathBuf> = OnceLock::new();

/// The file in the config directory: one `<game> <key><check>` line each.
const SAVED_FILE: &str = "cdkeys";

impl KeyGame {
    fn id(self) -> &'static str {
        match self {
            KeyGame::Cod1 => "cod1",
            KeyGame::Uo => "uo",
            KeyGame::Cod2 => "cod2",
            KeyGame::Cod4 => "cod4",
        }
    }
}

/// Sets the directory [`store`] saves to and [`lookup`] reads back from.
pub fn set_config_dir(dir: PathBuf) {
    if let Some(Err(e)) = former_dir().map(|d| take_over(&dir, &d)) {
        log::warn!("cannot copy the saved CD keys to {}: {e}", dir.display());
    }
    let _ = CONFIG.set(dir);
}

/// Where older vcods saved the keys, by the first of these variables that is set.
fn former_dir() -> Option<PathBuf> {
    let (base, sub) = [
        ("XDG_CONFIG_HOME", ""),
        ("HOME", ".config"),
        ("APPDATA", ""),
    ]
    .into_iter()
    .find_map(|(var, sub)| Some((std::env::var_os(var).filter(|v| !v.is_empty())?, sub)))?;
    Some(Path::new(&base).join(sub).join("vcod"))
}

/// Copies `former`'s key file to `dir`, which has none yet.
fn take_over(dir: &Path, former: &Path) -> std::io::Result<()> {
    if dir.join(SAVED_FILE).exists() {
        return Ok(());
    }
    let Some(old) = files::read_if_any(&former.join(SAVED_FILE))? else {
        return Ok(());
    };
    std::fs::create_dir_all(dir)?;
    files::write_private(&dir.join(SAVED_FILE), &old)
}

/// `game`'s saved `<key><check>` text in `dir`.
fn read_saved(dir: &Path, game: KeyGame) -> Option<String> {
    let text = std::fs::read_to_string(dir.join(SAVED_FILE)).ok()?;
    text.lines()
        .find_map(|l| l.strip_prefix(game.id())?.strip_prefix(' '))
        .map(str::to_string)
}

/// Replaces `game`'s line in `dir`'s key file, keeping the other games'; a
/// file that cannot be read stays as it is.
fn write_saved(dir: &Path, game: KeyGame, key: &str, check_text: &str) -> std::io::Result<()> {
    let path = dir.join(SAVED_FILE);
    let old = String::from_utf8(files::read_if_any(&path)?.unwrap_or_default())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.utf8_error()))?;
    let mut out: String = old
        .lines()
        .filter(|l| {
            !l.strip_prefix(game.id())
                .is_some_and(|r| r.starts_with(' '))
        })
        .map(|l| format!("{l}\n"))
        .collect();
    out.push_str(&format!(
        "{} {}{}\n",
        game.id(),
        key.to_ascii_uppercase(),
        check_text.to_ascii_uppercase()
    ));
    std::fs::create_dir_all(dir)?;
    files::write_private(&path, out.as_bytes())
}

/// The key a CD key menu verified this session (`CL_SetCDKey`'s
/// `cl_cdkey`), with its game and check; [`lookup`] takes it first.
static SESSION: Mutex<Option<(KeyGame, String, String)>> = Mutex::new(None);

/// `CL_CDKeyValidate`'s check over a key's first 16 bytes, each sign-extended (`CoDMP.exe` 1.1
/// 0x414260, `iw3mp.exe` 0x4712e0). `None` under 16 bytes.
pub fn check(key: &str) -> Option<String> {
    let bytes = key.as_bytes().get(..16)?;
    let mut sum = 0u32;
    for &b in bytes {
        sum ^= b as i8 as i32 as u32;
        for _ in 0..8 {
            if sum & 1 != 0 {
                sum ^= 0x14002;
            }
            sum >>= 1;
        }
    }
    Some(format!("{sum:04x}"))
}

/// `CL_CDKeyValidate`, case-blind. The menus read the check from their fifth field.
pub fn valid(key: &str, check_text: &str) -> bool {
    key.len() == 16 && check(key).is_some_and(|c| c.eq_ignore_ascii_case(check_text))
}

/// `VCOD_CDKEY`, else the [`stored`] key: its text and where it is from.
fn source(game: KeyGame) -> Option<(String, &'static str)> {
    match std::env::var(ENV) {
        Ok(v) if !v.trim().is_empty() => Some((v, ENV)),
        _ => stored(
            game,
            CONFIG.get().map(PathBuf::as_path),
            INSTALL.get().map(PathBuf::as_path),
        ),
    }
}

/// The key a menu saved in `config`, else CoD 1's `main/codkey` under `install`: 16 bytes of key,
/// then 4 of check (`Com_ReadCDKey`, CoDMP.exe 1.1 0x436930).
fn stored(
    game: KeyGame,
    config: Option<&Path>,
    install: Option<&Path>,
) -> Option<(String, &'static str)> {
    if let Some(text) = config.and_then(|d| read_saved(d, game)) {
        return Some((text, "the saved key"));
    }
    let install = install.filter(|_| game == KeyGame::Cod1)?;
    let bytes = std::fs::read(main_dir(install).join("codkey")).ok()?;
    let text = &bytes[..bytes.len().min(20)];
    (text.len() >= 16).then(|| (crate::text::latin1(text), "main/codkey"))
}

/// What a CD key menu's `getCDKey` shows: the session's or the stored key and its check (the
/// source's characters 17 to 20). Empty strings with no key.
pub fn menu_key(game: KeyGame) -> (String, String) {
    if let Some((g, key, check)) = SESSION.lock().ok().and_then(|s| s.clone())
        && g == game
    {
        return (key, check);
    }
    let chars: String = source(game)
        .map_or_else(String::new, |(text, _)| text)
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    match chars.len() {
        0..16 => (String::new(), String::new()),
        16..20 => (chars[..16].to_string(), String::new()),
        _ => (chars[..16].to_string(), chars[16..20].to_string()),
    }
}

/// `CL_SetCDKey`: the key serves this session's authorizations and goes to vcod's config directory,
/// not the registry. 1.1 (`write_file`) also writes `main/codkey` (`Com_WriteCDKey`, `CoDMP.exe`
/// 0x436bc0). An error says why the next run will not have it.
pub fn store(game: KeyGame, key: &str, check_text: &str, write_file: bool) -> Result<(), String> {
    if !valid(key, check_text) {
        return Ok(());
    }
    if let Ok(mut s) = SESSION.lock() {
        *s = Some((game, key.to_string(), check_text.to_string()));
    }
    save(
        (game, key, check_text),
        CONFIG.get().map(PathBuf::as_path),
        INSTALL.get().filter(|_| write_file).map(PathBuf::as_path),
    )
}

/// Into `config`, and into `main/codkey` under `install`. One of the two is enough when [`stored`]
/// then gives this key.
fn save(
    (game, key, check_text): (KeyGame, &str, &str),
    config: Option<&Path>,
    install: Option<&Path>,
) -> Result<(), String> {
    let file = install.map(|i| {
        let path = main_dir(i).join("codkey");
        files::write_whole(&path, &codkey_file(key, check_text)).map_err(|e| unsaved(&path, &e))
    });
    let saved =
        config.map(|dir| write_saved(dir, game, key, check_text).map_err(|e| unsaved(dir, &e)));
    let next = stored(game, config, install).and_then(|(text, _)| CdKey::parse(&text));
    if next == CdKey::parse(key) {
        return Ok(());
    }
    saved.or(file).unwrap_or(Ok(()))
}

fn unsaved(path: &Path, e: &std::io::Error) -> String {
    format!(
        "Your CD key is not saved, cannot write {}: {e}. It works until you quit. Make that \
         folder writable and enter the key again.",
        path.display()
    )
}

/// Drops `game`'s session key; tests that verify one through a menu put
/// the process back as it was.
pub fn forget(game: KeyGame) {
    if let Ok(mut s) = SESSION.lock()
        && s.as_ref().is_some_and(|(g, ..)| *g == game)
    {
        *s = None;
    }
}

/// `Com_WriteCDKey`'s file: the key and check upper cased, then its three
/// comment lines.
fn codkey_file(key: &str, check_text: &str) -> Vec<u8> {
    let mut out = format!(
        "{}{}",
        key.to_ascii_uppercase(),
        check_text.to_ascii_uppercase()
    );
    out.push_str("\r\n// generated by CoD, do not modify\r\n");
    out.push_str("// Do not give this file to ANYONE.\r\n");
    out.push_str("// Infinity Ward and Activision will NOT ask you to send this file to them.\r\n");
    out.into_bytes()
}

/// The directory holding the `main/` where 1.1's `codkey` is read and written, set once at
/// startup.
pub fn set_install(dir: &Path) {
    let _ = INSTALL.set(dir.to_path_buf());
}

/// This session's verified key, else [`source`]'s. The retail clients' registry slot is never read.
pub fn lookup(game: KeyGame) -> Option<CdKey> {
    if let Some((g, key, _)) = SESSION.lock().ok().and_then(|s| s.clone())
        && g == game
    {
        return CdKey::parse(&key);
    }
    let (text, from) = source(game)?;
    let key = CdKey::parse(&text);
    if key.is_none() {
        log::warn!("the CD key in {from} is under 16 characters; not sent");
    }
    key
}

/// `needcdkey` without a key: the console line beside retail's message.
pub fn warn_no_key() {
    log::warn!(
        "this server checks CD keys: enter yours in the CD key menu or set {ENV} \
         (docs/usage.md, \"CD keys\")"
    );
}

/// Whether retail asks the authorize server before challenging `server`:
/// not for a LAN address (`net_lanauthorize` 0, `Sys_IsLANAddress`).
pub fn authorizes(game: KeyGame, server: SocketAddr) -> bool {
    !is_lan_with(game, server.ip(), super::lan::local_addresses())
}

/// `game`'s client `Sys_IsLANAddress`. The CoD2 and CoD4 challenges ask 0x467100 (CoD2MP_s.exe
/// 0x40e354) and 0x578180 (iw3mp.exe 0x46b214).
fn is_lan_with(game: KeyGame, ip: IpAddr, locals: &[Ipv4Addr]) -> bool {
    match (game, ip) {
        (KeyGame::Cod2 | KeyGame::Cod4, ip) => super::lan::is_lan_cod2_with(ip, locals),
        (_, IpAddr::V4(v4)) => super::lan::is_lan_with(v4, locals),
        (_, IpAddr::V6(v6)) => v6.is_loopback(),
    }
}

/// On a thread, so the name lookup never holds up the join. Nothing for a LAN `server`.
pub fn request_authorization(game: KeyGame, key: &CdKey, server: SocketAddr) {
    if !authorizes(game, server) {
        return;
    }
    let packet = key.key_authorize(game);
    let (host, port) = game.authorize_server();
    std::thread::spawn(move || {
        #[expect(clippy::disallowed_methods, reason = "on this thread of its own")]
        let to = (host, port)
            .to_socket_addrs()
            .ok()
            .and_then(|mut a| a.find(SocketAddr::is_ipv4));
        let Some(to) = to else {
            log::debug!("cannot resolve {host}");
            return;
        };
        match UdpSocket::bind("0.0.0.0:0").and_then(|s| s.send_to(&packet, to)) {
            Ok(_) => log::debug!("getKeyAuthorize sent to {host} ({to})"),
            Err(e) => log::debug!("getKeyAuthorize to {host}: {e}"),
        }
    });
}

/// What `CL_BuildMd5StrFromCDKey` starts MD5 from in place of the standard state (CoD2MP_s.exe
/// 0x40d053, iw3mp.exe 0x469a37).
const COD_MD5_STATE: [u32; 4] = [0x6f1cd602, 0x226c74be, 0xb31c088d, 0x555a9639];

/// RFC 1321's initial state.
#[cfg(test)]
const MD5_STATE: [u32; 4] = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476];

fn md5_with_state(data: &[u8], mut state: [u32; 4]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let k: [u32; 64] =
        std::array::from_fn(|i| ((i as f64 + 1.0).sin().abs() * 4294967296.0) as u32);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_le_bytes());
    for block in msg.as_chunks::<64>().0 {
        let m: [u32; 16] = std::array::from_fn(|i| {
            u32::from_le_bytes(block[4 * i..4 * i + 4].try_into().unwrap())
        });
        let [mut a, mut b, mut c, mut d] = state;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(k[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        for (s, v) in state.iter_mut().zip([a, b, c, d]) {
            *s = s.wrapping_add(v);
        }
    }
    let mut out = [0u8; 16];
    for (i, s) in state.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&s.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: [u8; 16]) -> String {
        b.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn md5_matches_rfc_1321() {
        assert_eq!(
            hex(md5_with_state(b"", MD5_STATE)),
            "d41d8cd98f00b204e9800998ecf8427e"
        );
        assert_eq!(
            hex(md5_with_state(b"abc", MD5_STATE)),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        let long =
            b"12345678901234567890123456789012345678901234567890123456789012345678901234567890";
        assert_eq!(
            hex(md5_with_state(long, MD5_STATE)),
            "57edf4a22be3c955ac49da2e2107b67a"
        );
    }

    const DUMMY: &str = "AAAA-AAAA-AAAA-AAAA";

    #[test]
    fn parse_keeps_sixteen_characters() {
        assert!(CdKey::parse(DUMMY).is_some());
        assert_eq!(CdKey::parse("aaaa aaaa-aaaa-aaaa"), CdKey::parse(DUMMY));
        assert_eq!(CdKey::parse(&format!("{DUMMY}-1234")), CdKey::parse(DUMMY));
        assert!(CdKey::parse("AAAA-AAAA").is_none());
        assert_eq!(format!("{:?}", CdKey::parse(DUMMY).unwrap()), "CdKey(..)");
    }

    #[test]
    fn packets_follow_each_client() {
        let k = CdKey::parse(DUMMY).unwrap();
        let text = |g| String::from_utf8(k.key_authorize(g)[4..].to_vec()).unwrap();
        assert_eq!(text(KeyGame::Cod1), "getKeyAuthorize 0 AAAAAAAAAAAAAAAA");
        assert_eq!(text(KeyGame::Uo), "getKeyAuthorize 0 AAAAAAAAAAAAAAAA");
        let cod2 = md5_with_state(b"AAAAAAAAAAAAAAAA", COD_MD5_STATE);
        let cod4 = md5_with_state(b"aaaaaaaaaaaaaaaa", COD_MD5_STATE);
        assert_eq!(k.hash(KeyGame::Cod2), hex(cod2));
        assert_eq!(k.hash(KeyGame::Cod4), hex(cod4));
        assert_ne!(hex(cod2), hex(cod4));
        assert_eq!(
            text(KeyGame::Cod2),
            format!("getKeyAuthorize 0 AAAAAAAAAAAAAAAA PB {}", hex(cod2))
        );
        assert_eq!(
            text(KeyGame::Cod4),
            format!("getKeyAuthorize 0 AAAAAAAAAAAAAAAA PB {}", hex(cod4))
        );
        assert_eq!(&k.key_authorize(KeyGame::Cod1)[..4], &[0xff; 4]);
    }

    #[test]
    fn lan_servers_are_not_authorized() {
        // A host on 192.168.1.5: its block is the LAN, wherever the test runs.
        let locals = ["127.0.0.1".parse().unwrap(), "192.168.1.5".parse().unwrap()];
        let lan = |game, ip: &str| is_lan_with(game, ip.parse().unwrap(), &locals);
        for game in [KeyGame::Cod1, KeyGame::Uo, KeyGame::Cod2, KeyGame::Cod4] {
            assert!(!authorizes(game, "127.0.0.1:28960".parse().unwrap()));
            assert!(lan(game, "192.168.1.20"), "{game:?}");
            assert!(!lan(game, "203.0.113.7"), "{game:?}");
            let cod2 = matches!(game, KeyGame::Cod2 | KeyGame::Cod4);
            assert_eq!(lan(game, "10.9.9.9"), cod2, "{game:?}");
        }
    }

    #[test]
    fn the_check_is_the_menus_crc() {
        assert_eq!(check("AAAAAAAAAAAAAAAA").as_deref(), Some("7d1d"));
        assert_eq!(check("ABCD2345EFGH6789").as_deref(), Some("0882"));
        assert_eq!(check("ABCD"), None);
        assert!(valid("ABCD2345EFGH6789", "0882"));
        assert!(valid("AAAAAAAAAAAAAAAA", "7D1D"));
        assert!(!valid("AAAAAAAAAAAAAAAA", "7d1e"));
        assert!(!valid("AAAAAAAAAAAAAAA", "7d1d"));
        // the sum runs over the bytes as typed
        assert!(!valid("aaaaaaaaaaaaaaaa", "7d1d"));
    }

    #[test]
    fn a_key_saved_by_a_menu_beats_the_codkey_file() {
        const OLD: &str = "ABCD2345EFGH67890882";
        const NEW: &str = "AAAAAAAAAAAAAAAA7D1D";
        let file = codkey_file("abcd2345efgh6789", "0882");
        assert!(file.starts_with(b"ABCD2345EFGH67890882\r\n// generated by CoD"));
        let (install, config) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (install, config) = (Some(install.path()), Some(config.path()));
        std::fs::create_dir(install.unwrap().join("main")).unwrap();
        let codkey = install.unwrap().join("main/codkey");
        let text = |game| stored(game, config, install).map(|(t, _)| t);
        std::fs::write(&codkey, &file).unwrap();
        assert_eq!(text(KeyGame::Cod1).as_deref(), Some(OLD), "the file alone");
        assert_eq!(text(KeyGame::Uo), None, "CoD 1's file only");

        let new = (KeyGame::Cod1, &NEW[..16], &NEW[16..]);
        save(new, config, None).unwrap();
        assert_eq!(std::fs::read(&codkey).unwrap(), file, "1.5 writes no file");
        assert_eq!(text(KeyGame::Cod1).as_deref(), Some(NEW), "1.5's menu");
        std::fs::write(&codkey, b"ABCDE").unwrap();
        assert_eq!(text(KeyGame::Cod1).as_deref(), Some(NEW), "a short file");
        assert_eq!(stored(KeyGame::Cod1, None, install), None, "a short file");

        save((KeyGame::Cod1, &OLD[..16], &OLD[16..]), config, install).unwrap();
        assert_eq!(text(KeyGame::Cod1).as_deref(), Some(OLD), "1.1's menu");
        assert_eq!(std::fs::read(&codkey).unwrap(), file, "1.1 writes both");

        let saved = config.unwrap().join(SAVED_FILE);
        let read_only = |on| {
            let mut mode = std::fs::metadata(&saved).unwrap().permissions();
            mode.set_readonly(on);
            std::fs::set_permissions(&saved, mode).unwrap();
        };
        read_only(true);
        assert!(
            save(new, config, install).is_err(),
            "the old saved key wins"
        );
        read_only(false);
        std::fs::write(&saved, b"cod1 ABCD2345EFGH67890882\n\xff\n").unwrap();
        assert!(save(new, config, install).is_ok(), "main/codkey serves");
        std::fs::remove_file(&saved).unwrap();
        std::fs::remove_file(&codkey).unwrap();
        std::fs::create_dir(&codkey).unwrap();
        assert!(save(new, config, install).is_ok(), "no main/codkey");
        std::fs::remove_file(&saved).unwrap();
        std::fs::create_dir(&saved).unwrap();
        assert!(save(new, config, install).is_err(), "neither takes it");
    }

    #[test]
    fn a_saved_key_reads_back_per_game() {
        let dir = tempfile::tempdir().unwrap();
        for (game, key) in [
            (KeyGame::Cod2, "abcd2345efgh6789"),
            (KeyGame::Cod4, "AAAAAAAAAAAAAAAA"),
        ] {
            let check_text = check(&key.to_ascii_uppercase()).unwrap();
            assert_eq!(read_saved(dir.path(), game), None);
            write_saved(dir.path(), game, key, &check_text).unwrap();
            let text = read_saved(dir.path(), game).unwrap();
            assert_eq!(CdKey::parse(&text), CdKey::parse(key));
            assert!(valid(&text[..16], &text[16..]));
        }
        // a rewrite replaces the game's line and leaves the other game's
        write_saved(dir.path(), KeyGame::Cod2, "AAAAAAAAAAAAAAAA", "7d1d").unwrap();
        let text = read_saved(dir.path(), KeyGame::Cod2).unwrap();
        assert_eq!(text, "AAAAAAAAAAAAAAAA7D1D");
        assert_eq!(read_saved(dir.path(), KeyGame::Cod4).unwrap().len(), 20);
        assert_eq!(read_saved(dir.path(), KeyGame::Cod1), None);
        // An older vcod's keys come along once.
        let new = tempfile::tempdir().unwrap();
        take_over(new.path(), &new.path().join("none")).unwrap();
        for (key, case) in [(text.as_str(), "taken"), ("ABCD2345EFGH67890882", "kept")] {
            take_over(new.path(), dir.path()).unwrap();
            assert_eq!(
                read_saved(new.path(), KeyGame::Cod2).unwrap(),
                key,
                "{case}"
            );
            write_saved(new.path(), KeyGame::Cod2, "ABCD2345EFGH6789", "0882").unwrap();
        }
        // A file that does not read keeps the other games' keys.
        let file = dir.path().join(SAVED_FILE);
        let torn = b"cod4 AAAAAAAAAAAAAAAA7D1D\n\xff\n";
        std::fs::write(&file, torn).unwrap();
        assert!(write_saved(dir.path(), KeyGame::Cod2, "AAAAAAAAAAAAAAAA", "7d1d").is_err());
        assert_eq!(std::fs::read(&file).unwrap(), torn);
    }
}
