//! The server console: the three commands the map cycle is made of, the
//! handful rcon is for, and `sv_mapRotation`'s token grammar. Numbers and
//! addresses are in docs/research/cod11-map-cycle.md sections 3 to 5 and
//! docs/research/cod11-server-handshake.md, "rcon".

use std::collections::VecDeque;

/// `SNAPFLAG_SERVERCOUNT`, toggled by every map load and restart (doc 3
/// step 13, doc 4 step 4).
pub const SNAPFLAG_SERVERCOUNT: u32 = 4;

/// `sv_serverid` after a map load: the high nibble climbs by one and skips
/// zero on wrap, the low nibble (restarts) is kept (doc 3, step 16).
pub fn next_map_id(id: u8) -> u8 {
    let mut n = id.wrapping_add(0x10);
    if n & 0xf0 == 0 {
        n = n.wrapping_add(0x10);
    }
    n
}

/// `sv_serverid` after a restart: only the low nibble climbs (doc 4, step 5).
pub fn next_restart_id(id: u8) -> u8 {
    (id & 0xf0) | (id.wrapping_add(1) & 0x0f)
}

/// The commands [`Command::parse`] knows on every version, spelled as
/// retail registers them: what the tty console's tab completes.
pub const COMMANDS: &[&str] = &[
    "map",
    "devmap",
    "map_restart",
    "map_rotate",
    "status",
    "clientkick",
    "kick",
    "dumpuser",
    "serverinfo",
    "systeminfo",
    "say",
    "set",
    "seta",
    "heartbeat",
    "gameCompleteStatus",
    "scriptUsage",
    "stringUsage",
    "quit",
    "killserver",
    "banUser",
    "banClient",
    "cvarlist",
    "addbot",
    "removebot",
    "listbots",
    "exec",
];

/// The ones 1.5 and UO add.
pub const COMMANDS_15: &[&str] = &[
    "unbanUser",
    "tempBanUser",
    "tempBanClient",
    "setdrawfriend",
    "setfriendlyfire",
    "setkillcam",
];

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// `SV_Map_f` (0x8083c68), registered as `map` and `devmap`: the map
    /// with a leading `mp/` or `mp\` cut, the bsp path the existence check
    /// names, and whether it was `devmap`, which sets `sv_cheats`. UO's
    /// skips the map's config when argument 2 is `noautoexec`
    /// (coduo-diff.md 26).
    Map {
        map: String,
        bsp: String,
        cheats: bool,
        noautoexec: bool,
    },
    /// `Cmd_Exec_f` (UO 0x805fc9a): the file, `None` unless there is exactly
    /// one argument, which prints the usage line.
    Exec(Option<String>),
    MapRestart,
    MapRotate,
    /// `SV_Status_f` (0x80846b4).
    Status,
    /// `SV_KickNum_f` (0x8084be4); `None` when the argument count is not
    /// exactly one, which prints the usage line.
    ClientKick(Option<String>),
    /// `SV_Kick_f` (0x8084288): a player name or `all`; `None` unless
    /// there is exactly one argument.
    Kick(Option<String>),
    /// `SV_DumpUser_f` (0x8084cc0), by player name; `None` unless there is
    /// exactly one argument.
    DumpUser(Option<String>),
    /// `SV_Serverinfo_f` (0x8084c68).
    ServerInfo,
    /// `SV_Systeminfo_f` (0x8084c94).
    SystemInfo,
    /// `SV_ConSay_f` (0x8084974): the arguments joined, `None` without any.
    Say(Option<String>),
    /// `Cvar_Set_f` / `Cvar_SetA_f`: the name and `argv[2..]` joined by
    /// spaces, or `None` for the usage line, which names the command.
    Set {
        cmd: &'static str,
        args: Option<(String, String)>,
    },
    /// `SV_Heartbeat_f` (0x8084bd0).
    Heartbeat,
    /// `SV_GameCompleteStatus_f` (0x8084d54): `SV_MasterGameCompleteStatus`,
    /// with `argv[1]` as the packet's `challenge`.
    GameCompleteStatus(String),
    /// `scriptUsage` (0x8084d64) and `stringUsage` (0x8084d74): the VM's
    /// thread and string reports.
    ScriptUsage,
    StringUsage,
    /// `quit`: `SV_Shutdown`, which flatlines the masters, then exit.
    Quit,
    /// `SV_KillServer_f` (0x8084d3c): `SV_Shutdown("EXE_SERVERKILLED")`
    /// and keep the process.
    KillServer,
    /// `SV_BanUser_f` (0x8084394), by player name; `None` unless there is
    /// exactly one argument.
    BanUser(Option<String>),
    /// `SV_BanNum_f` (0x8084524), by slot; `None` unless there is exactly
    /// one argument.
    BanClient(Option<String>),
    /// 1.5's `unbanUser` (cod_lnxded 1.5b 0x808801b): drops the
    /// `ban.txt` lines that name the argument; `None` unless there is
    /// exactly one.
    Unban(Option<String>),
    /// 1.5's `tempBanUser` and `tempBanClient` (cod_lnxded 1.5b): a kick
    /// whose address may not come back for `sv_kickBanTime` seconds. The
    /// flag says whether the argument is a slot.
    TempBan {
        by_num: bool,
        arg: Option<String>,
    },
    /// 1.5's `setdrawfriend`, `setfriendlyfire` and `setkillcam`
    /// (0x808863e, 0x80886a9, 0x8088714): `scr_<name>` and `ui_<name>` both
    /// set to the argument, read-only or not. `word` is the command as
    /// typed, for the usage line.
    SetScr {
        word: String,
        name: &'static str,
        value: Option<String>,
    },
    /// `Cvar_List_f` (0x806f530) and its optional filter.
    CvarList(Option<String>),
    /// vcod's `addbot [allies|axis|auto] [count]`: the arguments as typed
    /// (`server/bot_admin.rs`).
    AddBot(Vec<String>),
    /// vcod's `removebot [name|all|count]`: the arguments joined, so a name
    /// with spaces needs no quotes.
    RemoveBot(Option<String>),
    /// vcod's `listbots`.
    ListBots,
    /// Anything else, tokenized: `Cvar_Command` gets the first look, which
    /// prints a cvar named alone and sets it given a value.
    Unknown(Vec<String>),
}

impl Command {
    /// `Cmd_TokenizeString` plus the dispatch each command registers itself
    /// under (`SV_AddOperatorCommands`, 0x8084a3c). Names fold case.
    pub fn parse(line: &str) -> Command {
        let argv = crate::game::say::tokenize(line);
        let one_arg = || (argv.len() == 2).then(|| argv[1].clone());
        match argv.first().map(|w| w.to_ascii_lowercase()).as_deref() {
            Some(w @ ("map" | "devmap")) => {
                let arg = argv.get(1).map_or("", String::as_str);
                let (map, bsp) = match arg.strip_prefix("mp/").or(arg.strip_prefix("mp\\")) {
                    Some(rest) => (rest, format!("maps/{arg}.bsp")),
                    None => (arg, format!("maps/mp/{arg}.bsp")),
                };
                Command::Map {
                    map: map.to_string(),
                    bsp,
                    cheats: w == "devmap",
                    noautoexec: argv
                        .get(2)
                        .is_some_and(|a| a.eq_ignore_ascii_case("noautoexec")),
                }
            }
            Some("map_restart") => Command::MapRestart,
            Some("map_rotate") => Command::MapRotate,
            Some("status") => Command::Status,
            Some("clientkick") => Command::ClientKick(one_arg()),
            Some("kick") => Command::Kick(one_arg()),
            Some("dumpuser") => Command::DumpUser(one_arg()),
            Some("serverinfo") => Command::ServerInfo,
            Some("systeminfo") => Command::SystemInfo,
            Some("say") => Command::Say(crate::game::say::concat_args(
                line.trim_start().get(3..).unwrap_or(""),
            )),
            Some(w @ ("set" | "seta")) => Command::Set {
                cmd: if w == "set" { "set" } else { "seta" },
                args: crate::cvars::set_args(&argv).map(|(n, v)| (n.to_string(), v)),
            },
            Some("heartbeat") => Command::Heartbeat,
            Some("gamecompletestatus") => {
                Command::GameCompleteStatus(argv.get(1).cloned().unwrap_or_default())
            }
            Some("scriptusage") => Command::ScriptUsage,
            Some("stringusage") => Command::StringUsage,
            Some("quit") => Command::Quit,
            Some("killserver") => Command::KillServer,
            Some("banuser") => Command::BanUser(one_arg()),
            Some("banclient") => Command::BanClient(one_arg()),
            Some("unbanuser") => Command::Unban(one_arg()),
            Some("cvarlist") => Command::CvarList(argv.get(1).cloned()),
            Some("addbot") => Command::AddBot(argv[1..].to_vec()),
            Some("removebot") => Command::RemoveBot((argv.len() > 1).then(|| argv[1..].join(" "))),
            Some("listbots") => Command::ListBots,
            Some("exec") => Command::Exec(one_arg()),
            Some(w @ ("tempbanuser" | "tempbanclient")) => Command::TempBan {
                by_num: w == "tempbanclient",
                arg: one_arg(),
            },
            Some(w @ ("setdrawfriend" | "setfriendlyfire" | "setkillcam")) => Command::SetScr {
                word: argv[0].clone(),
                name: match w {
                    "setdrawfriend" => "drawfriend",
                    "setfriendlyfire" => "friendlyfire",
                    _ => "killcam",
                },
                value: one_arg(),
            },
            _ => Command::Unknown(argv),
        }
    }
}

/// `Cbuf_Execute`'s split of a buffered line: `;` and newlines end a
/// command outside double quotes. Empty commands are dropped.
pub fn split_commands(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                cur.push(c);
            }
            ';' | '\n' | '\r' if !quoted => {
                if !cur.trim().is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                cur.clear();
            }
            _ => cur.push(c),
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

/// `Info_Print`: one line per pair, the key padded to 20 columns and not
/// cut when longer.
pub fn info_print(info: &str) -> String {
    let mut out = String::new();
    let mut parts = info.strip_prefix('\\').unwrap_or(info).split('\\');
    while let Some(k) = parts.next() {
        if k.is_empty() {
            break;
        }
        let v = parts.next().unwrap_or("MISSING VALUE");
        out.push_str(&format!("{k:<20}{v}\n"));
    }
    out
}

#[derive(Debug, PartialEq, Eq)]
pub enum Rotate {
    /// `noautoexec`: UO's `map <m> noautoexec`, after an `exec` word.
    Map {
        map: String,
        noautoexec: bool,
    },
    Restart,
}

/// `sv_mapRotationCurrent`: a queue eaten one token at a time, refilled from
/// `sv_mapRotation` when empty (doc 5).
#[derive(Default, Debug)]
pub struct Rotation {
    pub current: String,
    pub warnings: Vec<String>,
    /// UO's `exec`, `allow_jeeps` and `allow_tanks`, for the caller to run.
    pub uo: Vec<crate::engine::rotation::UoWord>,
}

impl Rotation {
    /// `SV_MapRotate_f`'s loop (doc 5.2) through
    /// [`crate::engine::rotation::next_map`]: returns the map to load, or
    /// `Restart` when the rotation names none. A `gametype` token writes
    /// `gametype` and the caller clears its stashed `savePersist` when the
    /// token differs from the live value.
    pub fn rotate(
        &mut self,
        full: &str,
        gametype: &mut String,
        keywords: crate::engine::rotation::Keywords,
        exists: impl Fn(&str) -> bool,
    ) -> Rotate {
        use crate::engine::rotation::{End, Words, next_map};
        let mut walk = next_map(full, &mut self.current, Words::Cod1, keywords, exists);
        let noautoexec = walk.noautoexec();
        self.uo.append(&mut walk.uo);
        if let Some(g) = walk.gametype {
            *gametype = g;
        }
        for w in walk.unknown {
            self.warnings
                .push(format!("Unknown keyword '{w}' in sv_mapRotation."));
        }
        if let Some(w) = walk.end.warning() {
            self.warnings.push(w.into());
        }
        match walk.end {
            End::Map(map) => Rotate::Map { map, noautoexec },
            _ => Rotate::Restart,
        }
    }
}

/// `SV_Status_f`'s ping column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ping {
    Connecting,
    Zombie,
    Ms(i32),
}

/// A client's address as `NET_AdrToString` (0x8080ef4) prints it.
#[derive(Clone, Copy)]
pub enum Adr {
    Ip(std::net::SocketAddr),
    /// A type-0 (bot) address with this port, stored as `SV_AddTestClient`
    /// writes it (host order, 0x80875e3).
    Bot(u16),
}

impl std::fmt::Display for Adr {
    // The port goes through `BigShort` and prints as a signed short
    // (`127.0.0.1:-17522`); a bot's type falls to the IPX branch, whose
    // ten address bytes are zero (0x8080f60, format at 0x80d3180).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Adr::Ip(a) => write!(f, "{}:{}", a.ip(), a.port() as i16),
            Adr::Bot(port) => write!(f, "00000000.000000000000:{}", port.swap_bytes() as i16),
        }
    }
}

/// One row of `status`, in `SV_Status_f`'s format (0x80846b4, strings at
/// 0x80d3f5c..0x80d3fa8).
pub struct StatusRow<'a> {
    pub num: usize,
    pub score: i32,
    pub ping: Ping,
    pub name: &'a str,
    pub last_msg_ms: i64,
    pub addr: Adr,
    pub qport: u16,
    pub rate: i32,
}

impl std::fmt::Display for StatusRow<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:3} {:5} ", self.num, self.score)?;
        match self.ping {
            Ping::Connecting => f.write_str("CNCT ")?,
            Ping::Zombie => f.write_str("ZMBI ")?,
            Ping::Ms(ms) => write!(f, "{:4} ", ms.min(9999))?,
        }
        let addr = self.addr.to_string();
        writeln!(
            f,
            "{:<16}{:7} {:<22}{:5} {:5}",
            self.name, self.last_msg_ms, addr, self.qport, self.rate
        )
    }
}

/// The lines a builtin queued and `Server::drain_console` eats, one per
/// `tick` (`Cbuf_Execute`).
pub type Console = VecDeque<String>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::rotation::Keywords::Base;

    #[test]
    fn a_map_id_bumps_the_high_nibble_and_skips_zero() {
        assert_eq!(next_map_id(0x10), 0x20);
        assert_eq!(next_map_id(0x13), 0x23); // restarts in the low nibble survive
        assert_eq!(next_map_id(0xf0), 0x10); // 0xf0 + 0x10 wraps to 0x00, then +0x10
    }

    /// The tab's list and the parser agree.
    #[test]
    fn every_completed_command_parses() {
        for c in COMMANDS.iter().chain(COMMANDS_15) {
            assert!(
                !matches!(Command::parse(c), Command::Unknown(_)),
                "{c} is not a command"
            );
        }
    }

    #[test]
    fn a_restart_id_bumps_only_the_low_nibble() {
        assert_eq!(next_restart_id(0x10), 0x11);
        assert_eq!(next_restart_id(0x1f), 0x10);
    }

    #[test]
    fn map_rotate_consumes_one_map_per_call_and_wraps() {
        let mut r = Rotation::default();
        let mut gt = "dm".to_string();
        let full = "gametype tdm map mp_carentan map mp_brecourt";
        assert_eq!(
            r.rotate(full, &mut gt, Base, |_| true),
            Rotate::Map {
                map: "mp_carentan".into(),
                noautoexec: false
            }
        );
        assert_eq!(gt, "tdm");
        assert_eq!(
            r.rotate(full, &mut gt, Base, |_| true),
            Rotate::Map {
                map: "mp_brecourt".into(),
                noautoexec: false
            }
        );
        // The queue is empty: refill once from the full list.
        assert_eq!(
            r.rotate(full, &mut gt, Base, |_| true),
            Rotate::Map {
                map: "mp_carentan".into(),
                noautoexec: false
            }
        );
    }

    #[test]
    fn map_rotate_without_a_map_falls_back_to_restart() {
        let mut r = Rotation::default();
        let mut gt = "dm".to_string();
        assert_eq!(r.rotate("", &mut gt, Base, |_| true), Rotate::Restart);
        assert_eq!(
            r.rotate("gametype tdm", &mut gt, Base, |_| true),
            Rotate::Restart
        );
        assert_eq!(gt, "tdm");
    }

    #[test]
    fn map_rotate_warns_on_an_unknown_keyword_and_continues() {
        let mut r = Rotation::default();
        let mut gt = "dm".to_string();
        assert_eq!(
            r.rotate("bogus map mp_ship", &mut gt, Base, |_| true),
            Rotate::Map {
                map: "mp_ship".into(),
                noautoexec: false
            }
        );
        assert_eq!(
            r.warnings,
            vec!["Unknown keyword 'bogus' in sv_mapRotation.".to_string()]
        );
    }

    /// Rows from a retail capture (docs/research/cod11-server-handshake.md,
    /// "rcon").
    #[test]
    fn status_rows_match_retail() {
        let row = |ping, name, last_msg_ms| {
            StatusRow {
                num: 0,
                score: 0,
                ping,
                name,
                last_msg_ms,
                addr: Adr::Ip("127.0.0.1:48014".parse().unwrap()),
                qport: 12038,
                rate: 25000,
            }
            .to_string()
        };
        assert_eq!(
            row(Ping::Ms(0), "vcod", 0),
            "  0     0    0 vcod                  0 127.0.0.1:-17522      12038 25000\n"
        );
        assert_eq!(
            row(Ping::Zombie, "", 1550),
            "  0     0 ZMBI                    1550 127.0.0.1:-17522      12038 25000\n"
        );
    }

    #[test]
    fn a_buffered_line_splits_on_semicolons_outside_quotes() {
        assert_eq!(
            split_commands("g_gametype dm; map_restart"),
            ["g_gametype dm", " map_restart"]
        );
        assert_eq!(split_commands("say \"a;b\";;"), ["say \"a;b\""]);
    }

    #[test]
    fn console_lines_parse() {
        assert_eq!(
            Command::parse("map mp_ship\n"),
            Command::Map {
                map: "mp_ship".into(),
                bsp: "maps/mp/mp_ship.bsp".into(),
                cheats: false,
                noautoexec: false
            }
        );
        // Retail's replies: `devmap` alone looks for `maps/mp/.bsp`, and an
        // `mp/` prefix is cut from the map but kept in the path.
        assert_eq!(
            Command::parse("devmap"),
            Command::Map {
                map: String::new(),
                bsp: "maps/mp/.bsp".into(),
                cheats: true,
                noautoexec: false
            }
        );
        assert_eq!(
            Command::parse("devmap mp/mp_carentan"),
            Command::Map {
                map: "mp_carentan".into(),
                bsp: "maps/mp/mp_carentan.bsp".into(),
                cheats: true,
                noautoexec: false
            }
        );
        assert_eq!(
            Command::parse("map mp_cassino NoAutoExec"),
            Command::Map {
                map: "mp_cassino".into(),
                bsp: "maps/mp/mp_cassino.bsp".into(),
                cheats: false,
                noautoexec: true
            }
        );
        assert_eq!(
            Command::parse("exec my.cfg"),
            Command::Exec(Some("my.cfg".into()))
        );
        assert_eq!(Command::parse("exec"), Command::Exec(None));
        assert_eq!(Command::parse("map_restart"), Command::MapRestart);
        assert_eq!(Command::parse("MAP_ROTATE"), Command::MapRotate);
        assert_eq!(
            Command::parse("clientkick 3 "),
            Command::ClientKick(Some("3".into()))
        );
        assert_eq!(Command::parse("clientkick"), Command::ClientKick(None));
        assert_eq!(Command::parse("clientkick 1 2"), Command::ClientKick(None));
        assert_eq!(
            Command::parse("vstr nextmap"),
            Command::Unknown(vec!["vstr".into(), "nextmap".into()])
        );
    }

    /// The argument rules each retail command checks, with rcon's requoting.
    #[test]
    fn admin_commands_parse() {
        assert_eq!(
            Command::parse("kick \"my name\" "),
            Command::Kick(Some("my name".into()))
        );
        assert_eq!(Command::parse("kick a b"), Command::Kick(None));
        assert_eq!(Command::parse("dumpuser"), Command::DumpUser(None));
        assert_eq!(Command::parse("banUser a b"), Command::BanUser(None));
        assert_eq!(
            Command::parse("banclient 3"),
            Command::BanClient(Some("3".into()))
        );
        assert_eq!(Command::parse("cvarlist"), Command::CvarList(None));
        assert_eq!(
            Command::parse("cvarlist g_* x"),
            Command::CvarList(Some("g_*".into()))
        );
        assert_eq!(Command::parse("say"), Command::Say(None));
        assert_eq!(
            Command::parse("say \"quoted words\" tail "),
            Command::Say(Some("quoted words tail".into()))
        );
        assert_eq!(
            Command::parse("set foo a b c"),
            Command::Set {
                cmd: "set",
                args: Some(("foo".into(), "a b c".into()))
            }
        );
        assert_eq!(
            Command::parse("seta foo"),
            Command::Set {
                cmd: "seta",
                args: None
            }
        );
    }

    /// Lines from retail's `systeminfo` (handshake doc, "rcon"): the key
    /// padded to 20, a longer key runs straight into its value.
    #[test]
    fn info_print_matches_retail() {
        assert_eq!(
            info_print("\\bg_fallDamageMaxHeight\\480\\pmove_msec\\8"),
            "bg_fallDamageMaxHeight480\npmove_msec          8\n"
        );
    }
}
