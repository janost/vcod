//! CoD2's connectionless packets (docs/research/cod2-protocol.md 1):
//! `getchallenge`, the plain-text `connect`, `getinfo`, `getstatus` and
//! `rcon`, and the table of the console the last runs.

use std::net::SocketAddr;
use std::time::Instant;

use vcod_common::net::connectionless::{Info, string_line};

use super::{Cod2Game, Cod2Server};
use crate::cvars::Domain;
use crate::engine::bans::{Guid, guid_of};
use crate::engine::console::{Command, ConsoleGame, Seat, StatusForm, chat};
use crate::engine::{Engine, conn};
use crate::rcon::Redirect;
use crate::server::bot_admin;

/// The engine dvars the two info strings and `getinfo` read, at the
/// values a stock `cod2_lnxded` registers them with (9).
pub(super) const ENGINE_CVARS: &[(&str, &str)] = &[
    ("g_antilag", "1"),
    ("gamename", "Call of Duty 2"),
    ("protocol", "118"),
    ("shortversion", "1.3"),
    // `SV_Init`'s default; the config's hostname is set over it.
    ("sv_hostname", "CoD2Host"),
    ("scr_friendlyfire", "0"),
    ("scr_killcam", "1"),
    ("sv_allowAnonymous", "0"),
    ("sv_floodProtect", "1"),
    ("sv_maxPing", "0"),
    ("sv_maxRate", "0"),
    ("sv_minPing", "0"),
    ("sv_privateClients", "0"),
    ("sv_punkbuster", "0"),
    // `SV_Init` registers it on (11).
    ("sv_pure", "1"),
    ("sv_voice", "0"),
    ("sv_voiceQuality", "1"),
    ("sv_disableClientConsole", "0"),
    ("sv_cheats", "0"),
    ("g_synchronousClients", "0"),
    ("bg_fallDamageMaxHeight", "480"),
    ("bg_fallDamageMinHeight", "256"),
    ("timescale", "1"),
    ("rcon_password", ""),
    ("g_password", ""),
    ("fs_game", ""),
    // Retail registers 2 (cod2-protocol.md 1.6); vcod heartbeats only when
    // asked, as on CoD1.
    ("dedicated", "1"),
    // Housekeeping (`SV_Init` 0x8093adc, cod2-protocol.md 17).
    ("sv_privatePassword", ""),
    ("sv_timeout", super::house::TIMEOUT_S),
    ("sv_zombietime", super::house::ZOMBIETIME_S),
    ("sv_reconnectlimit", super::house::RECONNECT_LIMIT_S),
    ("sv_allowDownload", "1"),
    ("sv_wwwDownload", "0"),
    ("sv_wwwBaseURL", ""),
    ("sv_wwwDlDisconnected", "0"),
    // `SV_Init`: 300 s, 0..3600 (`Dvar_RegisterFloat`, 17.7).
    ("sv_kickBanTime", "300"),
    // `G_InitGame` (Mac 0x1addca) registers the relay's rules and `isTalking`'s
    // window (cod2-voice.md 3).
    ("voice_global", "0"),
    ("voice_localEcho", "0"),
    ("voice_deadChat", "0"),
    ("g_voiceChatTalkingDuration", "500"),
    // The drop ring's size: 16, 1..32 (0x8108740, cod2-combat.md 6.3).
    ("g_maxDroppedWeapons", "16"),
    // Archived dvars nothing here reads, at the values a retail `writeconfig` wrote (17.9).
    ("com_hunkMegs", "160"),
    ("com_introPlayed", "0"),
    ("loc_forceEnglish", "0"),
    ("loc_language", "0"),
    // Where `download` finds its files: the install, set by `main.rs`.
    ("fs_basepath", ""),
];

/// `Com_Init`'s domains over [`ENGINE_CVARS`] rows: name, domain, flags
/// (cod2-protocol.md 15.4.1). These dvars exist before the command line's
/// first pass of `+set`s, which they refuse (15.4.1.1).
pub(super) const COM_INIT_DOMAINS: &[(&str, Domain, u16)] = &[
    ("dedicated", Domain::Int(0, 2), 0x1040),
    ("timescale", Domain::Float(0.001, 1000.0), 0x1088),
];

/// `SV_Init`'s domains over the engine dvars vcod registers: name, domain,
/// flags (cod2-protocol.md 15.4.1). `SV_Init` runs after the command
/// line's first pass of `+set`s, so it clamps those (15.4.1.1).
pub(super) const SV_INIT_DOMAINS: &[(&str, Domain, u16)] = &[
    ("protocol", Domain::Int(118, 118), 0x1044),
    ("sv_privateClients", Domain::Int(0, 64), 0x1004),
    ("sv_maxclients", Domain::Int(1, 64), 0x1025),
    ("sv_punkbuster", Domain::Bool, 0x1015),
    ("sv_maxRate", Domain::Int(0, 25000), 0x1005),
    ("sv_minPing", Domain::Int(0, 999), 0x1005),
    ("sv_maxPing", Domain::Int(0, 999), 0x1005),
    ("sv_floodProtect", Domain::Bool, 0x1005),
    ("sv_allowAnonymous", Domain::Bool, 0x1004),
    ("sv_disableClientConsole", Domain::Bool, 0x1008),
    ("sv_voice", Domain::Bool, 0x100d),
    ("sv_voiceQuality", Domain::Int(0, 9), 0x1008),
    ("sv_cheats", Domain::Bool, 0x1018),
    ("sv_pure", Domain::Bool, 0x100c),
    ("sv_timeout", Domain::Int(0, 1800), 0x1000),
    ("sv_zombietime", Domain::Int(0, 1800), 0x1000),
    ("sv_allowDownload", Domain::Bool, 0x1001),
    ("sv_reconnectlimit", Domain::Int(0, 1800), 0x1001),
    ("sv_kickBanTime", Domain::Float(0.0, 3600.0), 0x1000),
    ("sv_wwwDownload", Domain::Bool, 0x1001),
    ("sv_wwwDlDisconnected", Domain::Bool, 0x1001),
    // Registered at 0x8093dc6; each spawn and restart sets it.
    ("sv_serverid", Domain::Int(i32::MIN, i32::MAX), 0x1048),
];

/// The dvars of vcod's table with a flag the console refuses or holds on that
/// no domain table here carries: name and flags, OR'd over a dvar's
/// registrations (`tools/re/cod2_dvars.py`, cod2-protocol.md 15.4.1.2).
pub(super) const DVAR_FLAGS: &[(&str, u16)] = &[
    ("fixedtime", 0x1080),
    ("viewlog", 0x1080),
    ("sv_paused", 0x1040),
    ("cl_paused", 0x1040),
    ("sv_running", 0x1040),
    ("version", 0x1040),
    ("shortversion", 0x1044),
    ("fs_game", 0x101c),
    ("g_gametype", 0x1024),
    ("mapname", 0x1044),
    ("com_expectedHunkUsage", 0x1040),
    ("fs_copyfiles", 0x1010),
    ("fs_cdpath", 0x1010),
    ("fs_basepath", 0x1010),
    ("fs_basegame", 0x1010),
    ("fs_homepath", 0x1010),
    ("fs_restrict", 0x1010),
    ("com_hunkMegs", 0x1021),
    ("loc_forceEnglish", 0x1021),
    ("loc_language", 0x1021),
    ("com_introPlayed", 0x1001),
    ("com_maxfps", 0x1001),
    ("g_banIPs", 0x1001),
    ("g_log", 0x1001),
    ("sv_hostname", 0x1005),
    ("sv_wwwBaseURL", 0x1001),
    ("arch", 0x1040),
    ("username", 0x1040),
    ("ttycon", 0x1010),
    ("net_ip", 0x1010),
    ("net_port", 0x1010),
    ("net_noudp", 0x1010),
    ("gamename", 0x1044),
    ("gamedate", 0x1040),
    ("sv_mapname", 0x1044),
];

/// Configstring 0's engine dvars besides the map, gametype, hostname and slot
/// count (cod2-protocol.md 9). A script's `setCvar(name, value, true)` adds the
/// stock `scr_friendlyfire` and `scr_killcam` (15.4.1.5).
pub(super) const SERVERINFO: &[&str] = &[
    "fs_game",
    "g_antilag",
    "gamename",
    "protocol",
    "shortversion",
    "sv_allowAnonymous",
    "sv_floodProtect",
    "sv_maxPing",
    "sv_maxRate",
    "sv_minPing",
    "sv_privateClients",
    "sv_punkbuster",
    "sv_pure",
    "sv_voice",
];

/// CoD2's engine dvars in the configstring mirror (142..237 names, 238..333 values;
/// cod2-protocol.md 15.4) at their registered defaults, each with flag 0x100. The
/// gametypes' team setup overwrites some. Axis' colour bytes are not measured.
pub(super) const MIRRORED: &[(&str, &str)] = &[
    ("bg_aimSpreadMoveSpeedThreshold", "11"),
    ("bg_bobAmplitudeDucked", "0.0075"),
    ("bg_bobAmplitudeProne", "0.03"),
    ("bg_bobAmplitudeStanding", "0.007"),
    ("bg_bobMax", "8"),
    ("bg_fallDamageMaxHeight", "480"),
    ("bg_fallDamageMinHeight", "256"),
    ("bg_foliagesnd_fastinterval", "500"),
    ("bg_foliagesnd_maxspeed", "180"),
    ("bg_foliagesnd_minspeed", "40"),
    ("bg_foliagesnd_resetinterval", "500"),
    ("bg_foliagesnd_slowinterval", "1500"),
    ("bg_ladder_yawcap", "100"),
    ("bg_prone_yawcap", "85"),
    ("friction", "5.5"),
    ("g_ScoresBanner_Allies", "mpflag_american"),
    ("g_ScoresBanner_Axis", "mpflag_german"),
    ("g_ScoresBanner_None", "mpflag_none"),
    ("g_ScoresBanner_Spectators", "mpflag_spectator"),
    ("g_TeamColor_Allies", "0.501961 0.501961 1 1"),
    ("g_TeamColor_Axis", "1 0.501961 0.501961 1"),
    ("g_TeamName_Allies", "GAME_ALLIES"),
    ("g_TeamName_Axis", "GAME_AXIS"),
    ("inertiaAngle", "0"),
    ("inertiaDebug", "0"),
    ("inertiaMax", "50"),
    ("jump_height", "39"),
    ("jump_ladderPushVel", "128"),
    ("jump_slowdownEnable", "1"),
    ("jump_spreadAdd", "64"),
    ("jump_stepSize", "18"),
    ("mantle_check_angle", "60"),
    ("mantle_check_radius", "0.1"),
    ("mantle_check_range", "20"),
    ("mantle_debug", "0"),
    ("mantle_enable", "1"),
    ("mantle_view_yawcap", "60"),
    ("player_adsExitDelay", "0"),
    ("player_backSpeedScale", "0.7"),
    ("player_breath_fire_delay", "0"),
    ("player_breath_gasp_lerp", "6"),
    ("player_breath_gasp_scale", "4.5"),
    ("player_breath_gasp_time", "1"),
    ("player_breath_hold_lerp", "4"),
    ("player_breath_hold_time", "4.5"),
    ("player_breath_snd_delay", "1"),
    ("player_breath_snd_lerp", "2"),
    ("player_dmgtimer_flinchTime", "500"),
    ("player_dmgtimer_maxTime", "750"),
    ("player_dmgtimer_minScale", "0"),
    ("player_dmgtimer_stumbleTime", "500"),
    ("player_dmgtimer_timePerPoint", "100"),
    ("player_footstepsThreshhold", "0"),
    ("player_moveThreshhold", "10"),
    ("player_scopeExitOnDamage", "0"),
    ("player_spectateSpeedScale", "2"),
    ("player_strafeSpeedScale", "0.8"),
    ("player_toggleBinoculars", "1"),
    ("player_turnAnims", "0"),
    ("player_view_pitch_down", "85"),
    ("player_view_pitch_up", "85"),
    ("stopspeed", "100"),
];

/// Configstring 1's dvars besides the iwd lists and `sv_serverid` (9, 11.3).
pub(super) const SYSTEMINFO: &[&str] = &[
    "bg_fallDamageMaxHeight",
    "bg_fallDamageMinHeight",
    "fs_game",
    "g_synchronousClients",
    "sv_cheats",
    "sv_disableClientConsole",
    "sv_voice",
    "sv_voiceQuality",
    "timescale",
];

/// The commands of retail's `cmdlist` that vcod runs, in its order (live,
/// cod2-protocol.md 17.9).
const COMMANDS: &[Command<Cod2Game>] = &[
    ("cmdlist", Engine::list_commands),
    ("touchFile", Engine::touch_file),
    ("map", Engine::load_map),
    ("set", Engine::set_command),
    ("tell", Engine::console_tell),
    ("say", Engine::console_say),
    ("killserver", Engine::kill_server),
    ("devmap", Engine::load_map),
    ("map_rotate", Engine::rotate_map),
    ("fast_restart", Engine::restart_fast),
    ("map_restart", Engine::restart_map),
    ("dumpuser", Engine::dump_user),
    ("systeminfo", Engine::system_info),
    ("serverinfo", Engine::server_info),
    ("status", Engine::status),
    ("clientkick", Engine::kick_by_number),
    ("unbanUser", Engine::unban_user),
    ("tempBanClient", Engine::kick_by_number),
    ("tempBanUser", Engine::kick_by_name),
    ("kick", Engine::kick_by_name),
    ("banClient", Engine::ban_player),
    ("banUser", Engine::ban_player),
    ("onlykick", Engine::kick_by_name),
    ("heartbeat", Engine::beat),
    ("writeconfig", Engine::write_config),
    ("quit", Engine::quit),
    ("exec", Engine::exec_file),
    ("wait", Engine::wait),
    ("vstr", Engine::vstr),
    ("setu", Engine::set_command),
    ("dvar_float", Engine::dvar_typed),
    ("dvar_int", Engine::dvar_typed),
    ("dvar_bool", Engine::dvar_typed),
    ("reset", Engine::reset),
    ("setfromdvar", Engine::set_from_cvar),
    ("seta", Engine::set_command),
    ("sets", Engine::set_command),
    ("togglep", Engine::toggle),
    ("toggle", Engine::toggle),
];
const BOT_COMMANDS: &[Command<Cod2Game>] = &bot_admin::commands();

impl ConsoleGame for Cod2Game {
    const NO_GUID: &'static str = "Can't ban user, GUID is 0\n";

    fn commands(_: &Cod2Server) -> [&'static [Command<Self>]; 3] {
        [COMMANDS, &[], BOT_COMMANDS]
    }
    fn cvar_command(e: &mut Cod2Server, args: &[String], out: &mut Redirect) -> bool {
        let query = e.game.cvars().query(&args[0]);
        e.dvar_line(args, query, out)
    }
    fn console_set(e: &mut Cod2Server, name: &str, value: &str, out: &mut Redirect) {
        e.console_set(name, value, out);
    }
    fn add_cvar_flags(e: &mut Cod2Server, name: &str, bits: u16) {
        e.game.cvars_mut().add_flags(name, bits);
    }
    /// `SVC_Status` (0x8094cc9) and `SV_Serverinfo_f` (0x808cbc1) read
    /// the dvars, not configstring 0 (cod2-protocol.md 15.4.1.5).
    fn serverinfo(e: &Cod2Server) -> Info {
        e.game.cvars().serverinfo()
    }
    /// `SV_Systeminfo_f`'s `Dvar_InfoString(8)` (0x808cbe9).
    fn systeminfo(e: &Cod2Server) -> String {
        e.systeminfo()
    }
    fn say_to_all(e: &mut Cod2Server, text: &str) {
        e.send_to_all(&chat(text));
    }
    fn send_command(e: &mut Cod2Server, slot: usize, cmd: &str) {
        e.send_server_command(slot, cmd);
    }
    fn map(e: &Cod2Server) -> &str {
        &e.game.cfg.map
    }
    fn status_form(_: &Cod2Server) -> StatusForm {
        StatusForm::DRAWN
    }
    fn script(e: &mut Cod2Server) -> Option<&mut crate::game::script::ScriptRuntime> {
        e.game.level.as_mut().map(|l| &mut l.rt)
    }
    fn seat(e: &Cod2Server, slot: usize) -> Option<Seat<'_>> {
        let c = e.core.clients.get(slot)?.as_ref()?;
        Some(conn::seat::<Self>(c, ""))
    }
    /// vcod's stand-in for the authorize server's ([`guid_of`]).
    fn guid(addr: SocketAddr, _: &str) -> Guid {
        Guid::Num(guid_of(crate::engine::Lan::Cod2, addr))
    }
    fn kick_ban_time(e: &Cod2Server) -> f32 {
        e.game.cvars().float("sv_kickBanTime")
    }
    fn drop_client(e: &mut Cod2Server, slot: usize, reason: &str) {
        e.drop_client(slot, reason);
    }
}

impl Cod2Server {
    pub(super) fn connectionless(&mut self, from: SocketAddr, payload: &[u8], now: Instant) {
        // `v` and the binary rest past its line (`SV_VoicePacket`, 1.7).
        if let Some(body) = vcod_cod2::net::voice::oob_body(payload) {
            self.voice_packet(from, body);
            return;
        }
        let text = string_line(payload, false);
        let args = vcod_common::text::cmd_tokenize(vcod_common::game::Game::Cod2, &text);
        self.core.argv1 = args.get(1).cloned().unwrap_or_default();
        let Some(cmd) = args.first() else {
            return;
        };
        let arg = |i: usize| args.get(i).map_or("", String::as_str);
        let cmd = cmd.to_ascii_lowercase();
        // vcod's own limiter (`engine::ratelimit`); retail answers every query.
        if self.core.limiter.limited(&cmd, from.ip(), now) {
            log::debug!("cod2: {from}: {cmd} rate limited");
            return;
        }
        match cmd.as_str() {
            "getstatus" => {
                crate::engine::answer_status(self, from, crate::engine::StatusQuery::Status, arg(1))
            }
            "getinfo" => {
                crate::engine::answer_status(self, from, crate::engine::StatusQuery::Info, arg(1))
            }
            "getchallenge" => self.get_challenge(from),
            "connect" => self.direct_connect(from, &conn::kept_userinfo(arg(1))),
            "rcon" => self.remote_command(from, &args, now),
            // Matched and ignored (1).
            "disconnect" => {}
            other => log::debug!("cod2: {from}: unhandled oob {other:?}"),
        }
    }

    /// `SV_GetChallenge` (0x808d18e) on its LAN path. Off the LAN retail waits
    /// on the authorize server first (cod2-protocol.md 1.1, 1.3), which vcod
    /// does not ask.
    fn get_challenge(&mut self, from: SocketAddr) {
        if self.refuse_banned(from, "") || self.refuse_per_ip(from, true) {
            return;
        }
        let (svs, xor) = (self.core.sv_time_ms, self.wall_ms());
        let rng = &mut self.core.rng;
        // Retail's process has one `rand()`: a level's challenge draws come
        // off the game's stream (cod2-combat.md 9.6).
        let game = self.game.level.as_ref().map(|l| l.combat.rand.clone());
        let challenge = self.core.challenges.issue(from, svs, || match &game {
            Some(r) => ((r.rand() << 16) ^ r.rand()) as i32 ^ xor,
            None => (rng.rand() << 16) ^ rng.rand() ^ xor,
        });
        self.send_oob(from, &format!("challengeResponse {challenge}"));
    }

    /// `SV_DirectConnect` (0x808e2aa) on a plain-text `connect "<userinfo>"`
    /// (cod2-protocol.md 1.2, 17.1), then `SV_Heartbeat_f` when the clients
    /// past `CS_ZOMBIE` number 1 or `sv_maxclients`.
    fn direct_connect(&mut self, from: SocketAddr, userinfo: &str) {
        let Some(a) = self.connect_slot(from, userinfo) else {
            return;
        };
        self.admit(a.slot, from, a.qport, a.challenge, userinfo);
        // The connect took a client: the stored ping goes (0x808e2aa).
        self.core.challenges.taken(a.ci);
        if let Some(c) = self.core.clients[a.slot].as_ref() {
            log::info!("cod2: {from} connected as client {} ({})", a.slot, c.name);
        }
        self.send_oob(from, "connectResponse");
        let n = self.client_count();
        if n == 1 || n == self.core.clients.len() {
            self.core.masters.force();
        }
    }

    /// The `mod` test tokenizes `sv_referencedIwdNames` when the server is
    /// pure with no `fs_game` (`SVC_Status` 0x8094c84), so the next status
    /// reads its second name as `challenge`.
    pub(super) fn status_argv1(&mut self) {
        if self.pure()
            && self.game.cvars().get("fs_game").is_empty()
            && !self.game.iwds.referenced.is_empty()
        {
            self.core.argv1 = self
                .game
                .iwds
                .referenced
                .get(1)
                .map_or(String::new(), |(_, n)| n.clone());
        }
    }

    /// `mod`: 1 off pure, with `fs_game`, or with a referenced iwd that is
    /// not a stock `iw_` one (1.4).
    pub(super) fn modded(&self) -> bool {
        !self.pure()
            || !self.game.cvars().get("fs_game").is_empty()
            || self.game.iwds.referenced.iter().any(|(_, n)| {
                !n.strip_prefix("main/iw_")
                    .is_some_and(|d| d.len() == 2 && d.bytes().all(|b| b.is_ascii_digit()))
            })
    }
}
