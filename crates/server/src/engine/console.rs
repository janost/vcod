//! The server console: each game's table of commands, and the handlers the
//! games share. What retail's engines do apart is a [`ConsoleGame`] hook.

mod dvar;

use std::net::SocketAddr;

pub(crate) use dvar::default_cfg;

use vcod_common::net::connectionless::Info;
use vcod_common::net::protocol::WireGame;

use super::bans::Guid;
use super::conn::ConnGame;
use super::{Engine, GameModule};
use crate::game::say::clean_name;
use crate::game::script::ScriptRuntime;
use crate::rcon::Redirect;

/// A command as its game registers it, and what runs it: the tokenized line,
/// and where its prints go.
pub type Command<G> = (&'static str, fn(&mut Engine<G>, &[String], &mut Redirect));

/// A game whose server runs the shared console.
pub trait ConsoleGame: GameModule + 'static {
    /// The commands that hold whom they kick out for `sv_kickBanTime`, in
    /// lower case.
    const BRIEF_BANS: &'static [&'static str] = &["kick", "tempbanuser", "tempbanclient"];
    /// `SV_BanClient`'s refusal of a client without a GUID.
    const NO_GUID: &'static str;
    /// Whether its cvars are dvars (CoD2, CoD4), not Quake 3's (CoD1).
    const DVARS: bool = true;

    /// The commands: what `cmdlist` prints, what a later version of the game
    /// adds, vcod's own.
    fn commands(e: &Engine<Self>) -> [&'static [Command<Self>]; 3];
    /// `Cvar_Command`: a line whose first word names a cvar prints it, or sets
    /// it to what follows. False when no such cvar exists.
    fn cvar_command(e: &mut Engine<Self>, args: &[String], out: &mut Redirect) -> bool;
    /// The console's write of a cvar, which its flags may refuse or hold.
    fn console_set(e: &mut Engine<Self>, name: &str, value: &str, out: &mut Redirect);
    /// ORs [`crate::cvars::flag`] bits into a cvar.
    fn add_cvar_flags(e: &mut Engine<Self>, name: &str, bits: u16);
    /// The info strings the console's `serverinfo` and `systeminfo` print,
    /// and the first one's `getstatus`.
    fn serverinfo(e: &Engine<Self>) -> Info;
    fn systeminfo(e: &Engine<Self>) -> String;
    /// The console's `say`: [`chat`] to every client past `CS_CONNECTED`.
    fn say_to_all(e: &mut Engine<Self>, text: &str);
    /// `SV_SendServerCommand` to one client.
    fn send_command(e: &mut Engine<Self>, slot: usize, cmd: &str);
    /// The map `status` names.
    fn map(e: &Engine<Self>) -> &str;
    /// The columns of `status`.
    fn status_form(e: &Engine<Self>) -> StatusForm;
    /// The running level's script, `None` on a bare server.
    fn script(e: &mut Engine<Self>) -> Option<&mut ScriptRuntime>;
    /// `slot` as the console reads it, `None` for a free one.
    fn seat(e: &Engine<Self>, slot: usize) -> Option<Seat<'_>>;
    /// The GUID of a client from `addr` whose challenge kept `hex`.
    fn guid(addr: SocketAddr, hex: &str) -> Guid;
    /// A second GUID vcod bans beside [`Self::guid`].
    fn address_guid(_addr: SocketAddr) -> Option<Guid> {
        None
    }
    /// `sv_kickBanTime` in seconds, read at each check: a change reaches the
    /// bans already made.
    fn kick_ban_time(e: &Engine<Self>) -> f32;
    /// The usage line of the kick `cmd`, by name or by client number.
    fn kick_usage(_e: &Engine<Self>, cmd: &str, by_name: bool) -> String {
        kick_usage(cmd, by_name)
    }
    /// `SV_DropClient`.
    fn drop_client(e: &mut Engine<Self>, slot: usize, reason: &str);
    /// A kick's drop with its `<slot>:<name> <reason>` line. Neither happens
    /// to a zombie: `SV_DropClient` returns at once.
    fn kick(e: &mut Engine<Self>, slot: usize, out: &mut Redirect) {
        if let Some(s) = Self::seat(e, slot).filter(|s| s.ping != Ping::Zombie) {
            out.print(&format!("{slot}:{} EXE_PLAYERKICKED\n", s.name));
            Self::drop_client(e, slot, "EXE_PLAYERKICKED");
        }
    }
    /// `SV_BanClient` (CoD2 0x808d75a, CoD4 0x8171360): a client without a
    /// GUID or with a listed one is refused, any other goes into `ban.txt`
    /// and is kicked.
    fn ban_client(e: &mut Engine<Self>, slot: usize, out: &mut Redirect) {
        let Some(s) = Self::seat(e, slot) else {
            return;
        };
        let (guids, name) = (s.guids::<Self>(), clean_name(s.name));
        let Some(first) = guids.first() else {
            out.print(Self::NO_GUID);
            return;
        };
        let bans = &mut e.core.bans;
        if guids.iter().all(|g| bans.is_banned(g.clone())) {
            out.print(&format!("This GUID ({first}) is already banned\n"));
            return;
        }
        for g in guids {
            if !bans.is_banned(g.clone()) {
                bans.append(g, &name);
            }
        }
        Self::kick(e, slot, out);
    }
}

/// [`ConsoleGame::kick_usage`] on 1.5, UO, CoD2 and CoD4.
pub fn kick_usage(cmd: &str, by_name: bool) -> String {
    if by_name {
        format!("Usage: {cmd} <player name>\n{cmd} all = kick everyone\n")
    } else {
        format!("Usage: {cmd} <client number>\n")
    }
}

/// A slot in use as the console reads it.
pub struct Seat<'a> {
    /// Empty for a zombie, as the userinfo: `SV_FreeClient` clears both.
    pub name: &'a str,
    pub userinfo: &'a str,
    /// `CS_ACTIVE`.
    pub active: bool,
    pub ping: Ping,
    /// On `svs.time`.
    pub last_packet_ms: i32,
    pub addr: Adr,
    pub qport: u16,
    pub rate: i32,
    pub guid: Guid,
}

impl Seat<'_> {
    /// What a ban of the client names, none for one without a GUID.
    fn guids<G: ConsoleGame>(&self) -> Vec<Guid> {
        let addr = match self.addr {
            Adr::Ip(a) => Some(a),
            Adr::Bot(_) => None,
        };
        guids::<G>(self.guid.clone(), addr)
    }
}

fn guids<G: ConsoleGame>(guid: Guid, addr: Option<SocketAddr>) -> Vec<Guid> {
    let guid = Some(guid).filter(|g| !g.is_none());
    guid.into_iter()
        .chain(addr.and_then(G::address_guid))
        .collect()
}

/// `SV_Status_f`'s ping column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ping {
    Connecting,
    Zombie,
    Ms(i32),
}

impl std::fmt::Display for Ping {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Ping::Connecting => f.write_str("CNCT "),
            Ping::Zombie => f.write_str("ZMBI "),
            Ping::Ms(ms) => write!(f, "{:4} ", ms.min(&9999)),
        }
    }
}

/// What `status` prints apart per game.
pub struct StatusForm {
    /// The GUID column's width; 1.1, at 0, has none and no `^7` after the name.
    pub guid: usize,
    /// The name's length as its padding to 16 counts it.
    pub name_len: fn(&str) -> usize,
}

impl StatusForm {
    /// 1.5b 0x80880d0, UO and CoD2 0x808c706.
    pub const DRAWN: StatusForm = StatusForm {
        guid: 6,
        name_len: draw_len,
    };

    fn head(&self) -> String {
        let (name, rule) = match self.guid {
            0 => (String::new(), String::new()),
            w => (format!("{:<w$} ", "guid"), "-".repeat(w) + " "),
        };
        format!(
            "num score ping {name}name            lastmsg address               qport rate\n\
             --- ----- ---- {rule}--------------- ------- --------------------- ----- -----\n"
        )
    }

    fn row(&self, slot: usize, score: i32, svs_ms: i32, s: &Seat) -> String {
        let pad = " ".repeat(16usize.saturating_sub((self.name_len)(s.name)));
        let name = match self.guid {
            0 => format!("{}{pad}", s.name),
            w => format!("{:>w$} {}^7{pad}", s.guid, s.name),
        };
        format!(
            "{slot:3} {score:5} {}{name}{:7} {:<22}{:5} {:5}\n",
            s.ping,
            svs_ms.wrapping_sub(s.last_packet_ms),
            s.addr.to_string(),
            s.qport,
            s.rate
        )
    }
}

/// `strlen`, one char here being one byte there.
pub fn raw_len(s: &str) -> usize {
    s.chars().count()
}

/// `I_DrawStrlen`: the characters drawn, `^` and the colour digit after it
/// not counted.
fn draw_len(s: &str) -> usize {
    let mut chars = s.chars().peekable();
    let mut n = 0;
    while let Some(c) = chars.next() {
        if c != '^' || chars.next_if(char::is_ascii_digit).is_none() {
            n += 1;
        }
    }
    n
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
    // `BigShort`, printed as a signed short (`127.0.0.1:-17522`); a bot's type
    // falls to the IPX branch, its ten address bytes zero (0x8080f60).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Adr::Ip(a) => write!(f, "{}:{}", a.ip(), a.port() as i16),
            Adr::Bot(port) => write!(f, "00000000.000000000000:{}", port.swap_bytes() as i16),
        }
    }
}

/// What `SV_ConSay_f` and `SV_ConTell_f` say: the arguments joined by one
/// space, a leading quote and the last character cut (cod4-handshake.md 14).
fn console_text(words: &[String]) -> String {
    let mut text = words.join(" ");
    if text.starts_with('"') {
        text.pop();
        text = text.split_off(1.min(text.len()));
    }
    format!("console: {text}")
}

/// `text` as a chat line.
pub fn chat(text: &str) -> String {
    format!("h \"\u{15}{text}\"")
}

impl<G: ConsoleGame> Engine<G> {
    /// `Cmd_ExecuteString`: one line of the console or of rcon.
    pub(crate) fn exec(&mut self, line: &str, out: &mut Redirect) {
        #[cfg(test)]
        super::contain::inject::fire(super::contain::inject::Site::Console);
        let args = vcod_common::text::cmd_tokenize(G::wire(self).id().game, line);
        self.core.argv1 = args.get(1).cloned().unwrap_or_default();
        let Some(word) = args.first() else {
            return;
        };
        let mut commands = G::commands(self).into_iter().flatten();
        if let Some((_, run)) = commands.find(|(name, _)| name.eq_ignore_ascii_case(word)) {
            run(self, &args, out);
        } else if !G::cvar_command(self, &args, out) {
            out.print(&crate::rcon::unknown_command(word));
        }
    }

    /// `SV_Serverinfo_f` and `SV_Systeminfo_f`: `Info_Print`.
    pub(crate) fn server_info(&mut self, _: &[String], out: &mut Redirect) {
        let info = crate::console::info_print(&G::serverinfo(self).to_string());
        out.print(&format!("Server info settings:\n{info}"));
    }

    pub(crate) fn system_info(&mut self, _: &[String], out: &mut Redirect) {
        let info = crate::console::info_print(&G::systeminfo(self));
        out.print(&format!("System info settings:\n{info}"));
    }

    /// `SV_ConSay_f` (1.1 0x8084974, CoD2 Mac 0x171d16, CoD4 0x816d328).
    pub(crate) fn console_say(&mut self, args: &[String], out: &mut Redirect) {
        match &args[1..] {
            [] => out.print(crate::rcon::SAY_USAGE),
            words => G::say_to_all(self, &console_text(words)),
        }
    }

    /// `SV_Heartbeat_f` (1.1 0x8084bd0, CoD4 0x816c180): the next one is due
    /// at once.
    pub(crate) fn beat(&mut self, _: &[String], _: &mut Redirect) {
        self.core.masters.force();
    }

    /// `SV_KillServer_f` (1.1 0x8084d3c, CoD4 0x816c2f2): the process stays,
    /// idle until a console `map` (cod11-server-handshake.md, "Shutdown").
    pub(crate) fn kill_server(&mut self, _: &[String], _: &mut Redirect) {
        G::shutdown(self, "EXE_SERVERKILLED");
    }

    /// `quit`: `SV_Shutdown`, then exit.
    pub(crate) fn quit(&mut self, _: &[String], _: &mut Redirect) {
        G::shutdown(self, "EXE_SERVERQUIT");
        self.core.quit = true;
    }

    /// `Cmd_List_f` (1.1 0x805b4f8, CoD2 0x80609e0): the names retail has that
    /// match an optional filter, then their count.
    pub(crate) fn list_commands(&mut self, args: &[String], out: &mut Redirect) {
        let [retail, added, _] = G::commands(self);
        let mut n = 0;
        for (name, _) in retail.iter().chain(added) {
            if (args.get(1)).is_none_or(|f| crate::cvars::com_filter(f, name)) {
                out.print(&format!("{name}\n"));
                n += 1;
            }
        }
        out.print(&format!("{n} commands\n"));
    }

    /// `Cmd_Echo_f` (1.1 0x805b4b0): each word and a space, then the line's end.
    pub(crate) fn echo(&mut self, args: &[String], out: &mut Redirect) {
        let words: String = args[1..].iter().map(|w| format!("{w} ")).collect();
        out.print(&format!("{words}\n"));
    }

    /// `SV_ConTell_f` (UO 0x808921b, CoD4 0x816cca6): the chat line to one
    /// client in the world.
    pub(crate) fn console_tell(&mut self, args: &[String], out: &mut Redirect) {
        let [_, to, words @ ..] = args else {
            out.print(crate::rcon::TELL_USAGE);
            return;
        };
        if words.is_empty() {
            out.print(crate::rcon::TELL_USAGE);
            return;
        }
        let to = usize::try_from(crate::game::builtins::cvar::atoi(to)).ok();
        if let Some(slot) = to
            && G::seat(self, slot).is_some_and(|s| s.active)
        {
            G::send_command(self, slot, &chat(&console_text(words)));
        }
    }

    /// How `from` or `hex`, the GUID a challenge kept, is banned:
    /// `permanently`, `temporarily` or not at all.
    pub(crate) fn ban_on(&mut self, from: SocketAddr, hex: &str) -> Option<&'static str> {
        let guids = guids::<G>(G::guid(from, hex), Some(from));
        let bans = &mut self.core.bans;
        if guids.iter().any(|g| bans.is_banned(g.clone())) {
            return Some("permanently");
        }
        let (now, secs) = (self.core.sv_time_ms, G::kick_ban_time(self));
        let held = self.core.run.temp_bans.banned(&guids, now, secs);
        held.then_some("temporarily")
    }

    /// `SV_Status_f` (1.1 0x80846b4, CoD4 0x816c658): a row a slot in use,
    /// `lastmsg` on the server's clock, then an empty line.
    pub(crate) fn status(&mut self, _: &[String], out: &mut Redirect) {
        let (form, svs_ms) = (G::status_form(self), G::svs_time_ms(self));
        let mut text = format!("map: {}\n{}", G::map(self), form.head());
        for slot in 0..self.core.clients.len() {
            let score = self.client_score(slot);
            if let Some(s) = G::seat(self, slot) {
                text.push_str(&form.row(slot, score, svs_ms, &s));
            }
        }
        text.push('\n');
        out.print(&text);
    }

    /// `G_GetClientScore` (CoD4 0x80b384e): the script's `score`, 0 without
    /// one.
    pub(crate) fn client_score(&mut self, slot: usize) -> i32 {
        G::script(self)
            .and_then(|rt| rt.client_field(slot, "score"))
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    }

    /// `SV_KickUser_f` (1.1 0x8084288, CoD2 0x808c3bc, CoD4 0x816ca14). The
    /// name is looked up first, so `all` prints the miss before it kicks
    /// every slot in use; it bans nobody.
    pub(crate) fn kick_by_name(&mut self, args: &[String], out: &mut Redirect) {
        let [cmd, who] = args else {
            out.print(&G::kick_usage(self, &args[0], true));
            return;
        };
        if let Some(slot) = self.player_by_name(who, out) {
            self.kick_player(cmd, slot, out);
        } else if who.eq_ignore_ascii_case("all") {
            for slot in 0..self.core.clients.len() {
                G::kick(self, slot, out);
            }
        }
    }

    /// `SV_KickClient_f` (1.1 0x8084be4, CoD2 0x808c4d0, CoD4 0x816d06c).
    pub(crate) fn kick_by_number(&mut self, args: &[String], out: &mut Redirect) {
        let [cmd, num] = args else {
            out.print(&G::kick_usage(self, &args[0], false));
            return;
        };
        if let Some(slot) = self.player_by_num(num, out) {
            self.kick_player(cmd, slot, out);
        }
    }

    /// The kick, then for a [`ConsoleGame::BRIEF_BANS`] command the line and
    /// the ban (`SV_TempBan_f`, 1.5b 0x8087f2a, CoD2 0x808c55e, CoD4
    /// 0x816cb4a). A `%i` GUID of 0 gets neither.
    fn kick_player(&mut self, cmd: &str, slot: usize, out: &mut Redirect) {
        let Some(s) = G::seat(self, slot) else {
            return;
        };
        let (guid, guids, name) = (s.guid.clone(), s.guids::<G>(), clean_name(s.name));
        G::kick(self, slot, out);
        let brief = G::BRIEF_BANS.iter().any(|b| cmd.eq_ignore_ascii_case(b));
        if brief && guid != Guid::Num(0) {
            let guid = guid.shown();
            out.print(&format!("{name} (guid {guid}) was kicked for cheating\n"));
            self.core.run.temp_bans.add(guids, self.core.sv_time_ms);
        }
    }

    /// `banUser` and `banClient`.
    pub(crate) fn ban_player(&mut self, args: &[String], out: &mut Redirect) {
        let by_name = args[0].eq_ignore_ascii_case("banuser");
        let found = match args {
            [_, who] if by_name => self.player_by_name(who, out),
            [_, num] => self.player_by_num(num, out),
            _ => {
                out.print(if by_name {
                    "Usage: banUser <player name>\n"
                } else {
                    "Usage: banClient <client number>\n"
                });
                None
            }
        };
        if let Some(slot) = found {
            G::ban_client(self, slot, out);
        }
    }

    /// `unbanUser` into `SV_UnbanClient`.
    pub(crate) fn unban_user(&mut self, args: &[String], out: &mut Redirect) {
        let [_, name] = args else {
            out.print("Usage: unban <client name>\n");
            return;
        };
        if let Some(reply) = self.core.bans.unban_command(name) {
            out.print(&reply);
        }
    }

    /// `SV_DumpUser_f` (1.1 0x8084cc0, CoD4 0x816cc0a): `userinfo`, a rule,
    /// then the pairs.
    pub(crate) fn dump_user(&mut self, args: &[String], out: &mut Redirect) {
        let [_, who] = args else {
            out.print("Usage: info <userid>\n");
            return;
        };
        if let Some(slot) = self.player_by_name(who, out)
            && let Some(s) = G::seat(self, slot)
        {
            let info = crate::console::info_print(s.userinfo);
            out.print(&format!("userinfo\n--------\n{info}"));
        }
    }

    /// `SV_GetPlayerByName` (1.1 0x8083aa0, CoD2 Mac 0x1713d8, CoD4
    /// 0x816c1b6): the first slot in use whose name matches as sent or cleaned
    /// of colours, case folded.
    fn player_by_name(&self, name: &str, out: &mut Redirect) -> Option<usize> {
        let found = (0..self.core.clients.len()).find(|&slot| {
            G::seat(self, slot).is_some_and(|s| {
                s.name.eq_ignore_ascii_case(name) || clean_name(s.name).eq_ignore_ascii_case(name)
            })
        });
        if found.is_none() {
            out.print(&format!("Player {name} is not on the server\n"));
        }
        found
    }

    /// `SV_GetPlayerByNum` (1.1 0x8083b9c, CoD2 Mac 0x1714f6, CoD4
    /// 0x816cefc): digits only, below `sv_maxclients`, a slot in use, a
    /// zombie's too.
    fn player_by_num(&self, arg: &str, out: &mut Redirect) -> Option<usize> {
        if !arg.bytes().all(|b| b.is_ascii_digit()) {
            out.print(&format!("Bad slot number: {arg}\n"));
            return None;
        }
        let n = crate::game::builtins::cvar::atoi(arg);
        if n < 0 || n as usize >= self.core.clients.len() {
            out.print(&format!("Bad client slot: {n}\n"));
            return None;
        }
        if G::seat(self, n as usize).is_none() {
            out.print(&format!("Client {n} is not active\n"));
            return None;
        }
        Some(n as usize)
    }
}

/// The map cycle, alike on CoD2 and CoD4.
impl<G: ConnGame> Engine<G> {
    /// `map` and `devmap`.
    pub(crate) fn load_map(&mut self, args: &[String], out: &mut Redirect) {
        let cmd = &args[0];
        let name = args.get(1).map_or("", String::as_str);
        if name.is_empty() {
            out.print(&crate::rcon::map_usage(cmd));
            return;
        }
        let r = G::map_command(self, name, cmd.eq_ignore_ascii_case("devmap"), out);
        self.go_on(cmd, r, out);
    }

    pub(crate) fn restart_map(&mut self, args: &[String], out: &mut Redirect) {
        let r = G::map_restart(self, out);
        self.go_on(&args[0], r, out);
    }

    pub(crate) fn restart_fast(&mut self, args: &[String], out: &mut Redirect) {
        let r = G::fast_restart(self, out);
        self.go_on(&args[0], r, out);
    }

    pub(crate) fn rotate_map(&mut self, args: &[String], out: &mut Redirect) {
        let r = G::map_rotate(self, out);
        self.go_on(&args[0], r, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1.1's rows: cod11-server-handshake.md, "rcon"; CoD4's: cod4-handshake.md
    /// 14.3; CoD2's guid: cod2-protocol.md 17.7.
    #[test]
    fn status_rows_match_retail() {
        let row = |form: &StatusForm, ping, name, addr, guid: Guid| {
            let s = Seat {
                name,
                userinfo: "",
                active: true,
                ping,
                last_packet_ms: 100,
                addr,
                qport: 12038,
                rate: 25000,
                guid,
            };
            form.row(0, 0, 1650, &s)
        };
        let ip = Adr::Ip("127.0.0.1:48014".parse().unwrap());
        let raw = |guid| StatusForm {
            guid,
            name_len: raw_len,
        };
        assert_eq!(
            row(&raw(0), Ping::Ms(0), "vcod", ip, Guid::Num(0)),
            "  0     0    0 vcod               1550 127.0.0.1:-17522      12038 25000\n"
        );
        assert_eq!(
            row(&raw(0), Ping::Zombie, "", ip, Guid::Num(0)),
            "  0     0 ZMBI                    1550 127.0.0.1:-17522      12038 25000\n"
        );
        assert_eq!(
            row(
                &StatusForm::DRAWN,
                Ping::Connecting,
                "^1Bad^7Guy",
                ip,
                4242.into()
            ),
            "  0     0 CNCT   4242 ^1Bad^7Guy^7             1550 127.0.0.1:-17522      12038 25000\n"
        );
        assert_eq!(
            row(&raw(32), Ping::Ms(99999), "^1bot", Adr::Bot(0), "".into()),
            format!(
                "  0     0 9999 {:32} ^1bot^7              1550 00000000.000000000000:012038 25000\n",
                ""
            )
        );
    }
}
