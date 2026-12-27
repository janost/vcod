//! The server console every game shares: finding, kicking and banning
//! players. What retail's engines do apart is a [`ConsoleGame`] hook.

use std::net::SocketAddr;

use super::bans::Guid;
use super::{Engine, GameModule};
use crate::game::say::clean_name;
use crate::rcon::Redirect;

/// A game whose server runs the shared console.
pub trait ConsoleGame: GameModule {
    /// The commands that hold whom they kick out for `sv_kickBanTime`, in
    /// lower case.
    const BRIEF_BANS: &'static [&'static str] = &["kick", "tempbanuser", "tempbanclient"];
    /// `SV_BanClient`'s refusal of a client without a GUID.
    const NO_GUID: &'static str;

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

impl<G: ConsoleGame> Engine<G> {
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

    /// The commands that name a player. False for any other.
    pub(crate) fn player_command(&mut self, args: &[String], out: &mut Redirect) -> bool {
        match args[0].to_ascii_lowercase().as_str() {
            "kick" | "onlykick" | "tempbanuser" => self.kick_by_name(args, out),
            "clientkick" | "tempbanclient" => self.kick_by_number(args, out),
            "banuser" | "banclient" => self.ban_player(args, out),
            "unbanuser" => self.unban_user(args, out),
            "dumpuser" => self.dump_user(args, out),
            _ => return false,
        }
        true
    }

    /// `SV_KickUser_f` (1.1 0x8084288, CoD2 0x808c3bc, CoD4 0x816ca14). The
    /// name is looked up first, so `all` prints the miss before it kicks
    /// every slot in use; it bans nobody.
    fn kick_by_name(&mut self, args: &[String], out: &mut Redirect) {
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
    fn kick_by_number(&mut self, args: &[String], out: &mut Redirect) {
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
    fn ban_player(&mut self, args: &[String], out: &mut Redirect) {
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
    fn unban_user(&mut self, args: &[String], out: &mut Redirect) {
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
    fn dump_user(&mut self, args: &[String], out: &mut Redirect) {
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
