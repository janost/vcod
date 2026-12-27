//! `SVC_RemoteCommand` (cod_lnxded 0x808c404): the OOB `rcon <password>
//! <command>`, and the `Com_BeginRedirect` buffer its output goes back
//! through as `print\n` packets. Numbers and captures are in
//! docs/research/cod11-server-handshake.md, "rcon".

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::time::{Duration, Instant};

/// One rcon of any verdict per this window (`cmp eax,0x1f3` at 0x808c423).
/// Retail keeps one window for the whole server; vcod keeps one per source
/// address. A dropped request does not restart it.
pub const INTERVAL: Duration = Duration::from_millis(500);
/// vcod's: wrong passwords an address may send before it is dropped.
const FAIL_BURST: f32 = 8.0;
/// vcod's: how fast an address's wrong-password count drains.
const FAIL_DRAIN: Duration = Duration::from_secs(30);
/// vcod's: addresses tracked at once. Past it a new address takes the place of the one
/// tracked first, and a refusal goes unanswered while that one still counted.
const MAX_TRACKED: usize = 4096;
/// `SV_OUTPUTBUF_LENGTH` (`push 0x3ff0` at 0x808c526).
pub const OUTPUT_BUF: usize = 0x3ff0;
/// The rebuilt command line's buffer (`0x400` at 0x808c5c7).
const MAX_LINE: usize = 0x400;

pub const NO_PASSWORD: &str = "No rconpassword set on the server.\n";
pub const BAD_PASSWORD: &str = "Bad rconpassword.\n";

/// CoD2's and CoD4's refusals (`cod2_lnxded` 0x8097188, `cod4_lnxded`
/// 0x8232838, 0x8232878, 0x82327ee; cod2-protocol.md 1.6, cod4-handshake.md
/// 14.2).
pub const LOGIN_NO_PASSWORD: &str =
    "The server must set 'rcon_password' for clients to use 'rcon'.\n";
pub const LOGIN_NOT_LOGGED_IN: &str =
    "You must log in with 'rcon login <password>' before using 'rcon'.\n";
pub const LOGIN_INVALID: &str = "Invalid password.\n";

/// vcod's usage lines, as [`map_usage`]; retail prints nothing.
pub const SAY_USAGE: &str = "Usage: say <text>\n";
pub const TELL_USAGE: &str = "Usage: tell <client number> <text>\n";

/// `map` or `devmap` with no name on CoD2 and CoD4; CoD1 looks for `maps/mp/.bsp`.
pub fn map_usage(cmd: &str) -> String {
    format!("Usage: {cmd} <mapname>\n")
}

/// CoD2's and CoD4's cvar for a `--set` name: vcod's `rconPassword`
/// (CoD1's, the name docs/usage.md gives every game) is `rcon_password`
/// there; retail would keep it as a dvar nothing reads.
pub fn login_cvar_name(name: &str) -> &str {
    if name.eq_ignore_ascii_case("rconPassword") {
        "rcon_password"
    } else {
        name
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Inside [`INTERVAL`] of the last answered request: no reply at all.
    Limited,
    NoPassword,
    BadPassword,
    /// The command line to execute; `None` when it overflowed the buffer,
    /// which retail answers with an empty `print`.
    Run(Option<String>),
}

/// An address's last request that was not [`Verdict::Limited`].
struct Source {
    at: Instant,
    /// Its wrong passwords as of `at`, a leaky bucket: one per wrong password, draining
    /// one per [`FAIL_DRAIN`]; at [`FAIL_BURST`] the address gets no answer.
    fails: f32,
}

impl Source {
    fn in_window(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.at) < INTERVAL
    }

    /// Its wrong passwords, drained to `now`.
    fn fails(&self, now: Instant) -> f32 {
        let drained =
            now.saturating_duration_since(self.at).as_secs_f32() / FAIL_DRAIN.as_secs_f32();
        (self.fails - drained).max(0.0)
    }
}

/// `lasttime` and the wrong passwords, per source address.
#[derive(Default)]
pub struct Rcon {
    sources: HashMap<IpAddr, Source>,
    /// The keys of `sources`, the one tracked first in front: a full table makes room
    /// without a walk.
    order: VecDeque<IpAddr>,
}

impl Verdict {
    /// The CoD2 and CoD4 refusal a verdict prints, `None` for none: an
    /// empty password given is a client that never ran `rcon login`.
    pub fn login_refusal(&self, args: &[String]) -> Option<&'static str> {
        match self {
            Verdict::NoPassword => Some(LOGIN_NO_PASSWORD),
            Verdict::BadPassword if args.get(1).is_none_or(|p| p.is_empty()) => {
                Some(LOGIN_NOT_LOGGED_IN)
            }
            Verdict::BadPassword => Some(LOGIN_INVALID),
            Verdict::Limited | Verdict::Run(_) => None,
        }
    }
}

impl Rcon {
    /// `args` is the packet tokenized whole: `rcon`, the password, then the
    /// command's own tokens. `from` is the sender's address.
    pub fn check(
        &mut self,
        password: &str,
        args: &[String],
        from: IpAddr,
        now: Instant,
    ) -> Verdict {
        let known = self.sources.get(&from);
        let fails = known.map_or(0.0, |s| s.fails(now));
        if known.is_some_and(|s| s.in_window(now)) || fails >= FAIL_BURST {
            return Verdict::Limited;
        }
        let given = args.get(1).map_or("", String::as_str);
        let verdict = if password.is_empty() {
            Verdict::NoPassword
        } else if given != password {
            Verdict::BadPassword
        } else {
            Verdict::Run(command_line(args.get(2..).unwrap_or(&[])))
        };
        let crowded = known.is_none() && self.make_room(from, now);
        let fails = fails + f32::from(u8::from(verdict == Verdict::BadPassword));
        self.sources.insert(from, Source { at: now, fails });
        if crowded && !matches!(verdict, Verdict::Run(_)) {
            return Verdict::Limited;
        }
        verdict
    }

    /// Queues the new address `from`. True when that pushed out one that still counted.
    fn make_room(&mut self, from: IpAddr, now: Instant) -> bool {
        self.order.push_back(from);
        if self.order.len() <= MAX_TRACKED {
            return false;
        }
        let first = self.order.pop_front();
        first
            .and_then(|ip| self.sources.remove(&ip))
            .is_some_and(|s| s.in_window(now) || s.fails(now) > 0.0)
    }
}

/// The line every game logs before it answers, none for a dropped request: a command that
/// runs whole, where retail has its first word; that word for a refused one
/// (cod11-server-handshake.md, "rcon").
pub fn log_line(verdict: &Verdict, from: std::net::SocketAddr, args: &[String]) -> Option<String> {
    let word = args.get(2).map_or("", String::as_str);
    let (who, shown) = match verdict {
        Verdict::Limited => return None,
        Verdict::Run(line) => ("Rcon", line.as_deref().unwrap_or(word)),
        Verdict::NoPassword | Verdict::BadPassword => ("Bad rcon", word),
    };
    let shown = hide_passwords(shown.trim_end());
    Some(format!("{who} from {from}: {shown}"))
}

/// `line` with `***` for everything behind the first name that contains `password`. All of
/// it is the value: a console `set` joins its arguments, and rcon does not split at a `;`.
fn hide_passwords(line: &str) -> String {
    const WORD: &str = "password";
    let Some(at) = line.to_ascii_lowercase().find(WORD) else {
        return line.to_string();
    };
    let tail = &line[at + WORD.len()..];
    let value = tail.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '_');
    if value.is_empty() {
        return line.to_string();
    }
    format!("{} ***", &line[..line.len() - value.len()])
}

/// vcod's reply to a line that is no command and no cvar, where retail is silent. The word
/// can be a whole quoted line, and the console logs what it prints.
pub fn unknown_command(word: &str) -> String {
    format!("Unknown command \"{}\"\n", hide_passwords(word))
}

/// The command line `SVC_RemoteCommand` rebuilds from argv 2 on: each token
/// quoted when it is empty or holds a byte at or below a space, then one
/// space (0x806dbd4). `None` past the 1 KB buffer, which retail does not run.
pub fn command_line(args: &[String]) -> Option<String> {
    let mut line = String::new();
    for a in args {
        if a.is_empty() || a.bytes().any(|b| b <= b' ') {
            line.push('"');
            line.push_str(a);
            line.push('"');
        } else {
            line.push_str(a);
        }
        line.push(' ');
    }
    (line.chars().count() < MAX_LINE).then_some(line)
}

/// Where a command's `Com_Printf`s go: `Com_BeginRedirect`'s buffer, or
/// [`Redirect::log`]. A print that would overflow the buffer flushes what is
/// there as one packet first, and whatever is left goes when the redirect
/// ends, even if that is nothing.
#[derive(Default)]
pub struct Redirect {
    buf: String,
    full: Vec<String>,
    to_log: bool,
}

impl Redirect {
    /// No redirect is open: each print is a line of the server's log.
    pub fn log() -> Redirect {
        Redirect {
            to_log: true,
            ..Default::default()
        }
    }

    /// Line by line, as retail prints its lists.
    pub fn print(&mut self, msg: &str) {
        if self.to_log {
            let text = msg.trim_end();
            if !text.is_empty() {
                log::info!("{text}");
            }
            return;
        }
        for line in msg.split_inclusive('\n') {
            if self.buf.chars().count() + line.chars().count() > OUTPUT_BUF - 1 {
                self.full.push(std::mem::take(&mut self.buf));
            }
            // `Q_strcat`: what does not fit in an empty buffer is cut.
            let room = OUTPUT_BUF - 1 - self.buf.chars().count();
            self.buf
                .push_str(vcod_common::text::byte_slice(line, 0, room));
        }
    }

    /// The `print\n<text>` payloads, in order.
    pub fn finish(mut self) -> Vec<String> {
        self.full.push(self.buf);
        self.full
            .into_iter()
            .map(|t| format!("print\n{t}"))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &[&str]) -> Vec<String> {
        s.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn one_request_per_half_second_whatever_the_verdict() {
        let t = Instant::now();
        let mut r = Rcon::default();
        let a = args(&["rcon", "wrong", "status"]);
        assert_eq!(r.check("secret", &a, A, t), Verdict::BadPassword);
        assert_eq!(
            r.check("secret", &a, A, t + Duration::from_millis(499)),
            Verdict::Limited
        );
        // The dropped one did not move the window.
        let good = args(&["rcon", "secret", "status"]);
        assert_eq!(
            r.check("secret", &good, A, t + INTERVAL),
            Verdict::Run(Some("status ".into()))
        );
    }

    const A: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(198, 51, 100, 2));
    const B: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(203, 0, 113, 9));
    const C: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(203, 0, 113, 10));

    #[test]
    fn a_flood_of_bad_passwords_from_one_address_leaves_another_s_window() {
        let t = Instant::now();
        let mut r = Rcon::default();
        let bad = args(&["rcon", "guess", "status"]);
        let good = args(&["rcon", "secret", "status"]);
        for ms in (0..2000).step_by(5) {
            let at = t + Duration::from_millis(ms);
            r.check("secret", &bad, A, at);
            if ms % 600 == 0 {
                assert_eq!(
                    r.check("secret", &good, B, at),
                    Verdict::Run(Some("status ".into())),
                    "{ms} ms"
                );
            }
        }
    }

    #[test]
    fn a_burst_of_wrong_passwords_drops_the_address_until_it_drains() {
        let t = Instant::now();
        let mut r = Rcon::default();
        let bad = args(&["rcon", "guess", "status"]);
        let good = args(&["rcon", "secret", "status"]);
        let mut at = t;
        // The bucket drains a little between the tries, so the last fills it.
        for _ in 0..=FAIL_BURST as u32 {
            assert_eq!(r.check("secret", &bad, A, at), Verdict::BadPassword);
            at += INTERVAL;
        }
        assert_eq!(r.check("secret", &good, A, at), Verdict::Limited);
        assert_eq!(r.check("secret", &bad, A, at + INTERVAL), Verdict::Limited);
        let later = at + FAIL_DRAIN * 2;
        assert_eq!(
            r.check("secret", &good, A, later),
            Verdict::Run(Some("status ".into()))
        );
    }

    #[test]
    fn spoofed_sources_stay_bounded_and_the_password_still_gets_in() {
        let t = Instant::now();
        let mut r = Rcon::default();
        let bad = args(&["rcon", "guess", "status"]);
        let good = args(&["rcon", "secret", "status"]);
        let run = Verdict::Run(Some("status ".into()));
        let spoofed = |i: u32| IpAddr::V4(std::net::Ipv4Addr::from(0x0a00_0000 + i));
        for i in 0..20_000u32 {
            let answer = r.check("secret", &bad, spoofed(i), t);
            assert_eq!(answer == Verdict::Limited, i >= MAX_TRACKED as u32, "{i}");
            assert!(r.sources.len() <= MAX_TRACKED && r.order.len() == r.sources.len());
        }
        for i in 0..100 {
            assert_eq!(r.check("secret", &bad, B, t), Verdict::Limited, "guess {i}");
        }
        assert_eq!(
            r.check("secret", &good, B, t),
            Verdict::Limited,
            "the password after a hundred guesses in the same instant"
        );
        assert_eq!(
            r.check("secret", &good, spoofed(19_999), t),
            Verdict::Limited,
            "a tracked address keeps its window"
        );
        assert_eq!(
            r.check("secret", &good, C, t),
            run,
            "the password from a new address"
        );
        // B's burst, a guess a window: the full table counts it as an empty one does.
        for i in 1..=FAIL_BURST as u32 {
            r.check("secret", &bad, B, t + INTERVAL * i);
        }
        let after = t + INTERVAL * (FAIL_BURST as u32 + 1);
        assert_eq!(
            r.check("secret", &good, B, after),
            Verdict::Limited,
            "the password after a burst of guesses"
        );
        let drained = t + FAIL_DRAIN;
        assert_eq!(
            r.check("secret", &bad, IpAddr::from([11, 0, 0, 0]), drained),
            Verdict::BadPassword,
            "the table answers a new address once the old ones drained"
        );
    }

    #[test]
    fn an_answered_request_is_logged_whole_with_no_password() {
        use vcod_common::{game::Game, text::cmd_tokenize};
        let from: std::net::SocketAddr = "198.51.100.2:28960".parse().unwrap();
        let log = |password: &str, line: &str| {
            let args = cmd_tokenize(Game::Cod1, &format!("rcon {line}"));
            let verdict = Rcon::default().check(password, &args, A, Instant::now());
            log_line(&verdict, from, &args)
        };
        for (line, shown) in [
            ("clientkick 3", "clientkick 3"),
            ("say \"hi there\" all", "say \"hi there\" all"),
            ("set rconpassword s3cret", "set rconpassword ***"),
            ("rconPassword s3cret", "rconPassword ***"),
            ("set g_password s3cret", "set g_password ***"),
            (
                "seta sv_privatePassword s3cret",
                "seta sv_privatePassword ***",
            ),
            ("sets G_PASSWORD s3cret", "sets G_PASSWORD ***"),
            ("set my_password2 s3cret", "set my_password2 ***"),
            ("set g_password a s3cret", "set g_password ***"),
            ("set g_password \"a b;s3cret\"", "set g_password ***"),
            ("set \"g_password\" \"s3cret\"", "set g_password ***"),
            ("set g_password a;s3cret; status", "set g_password ***"),
            ("status; g_password s3cret", "status; g_password ***"),
            (
                "set nextcmd \"g_password s3cret; map_restart\"",
                "set nextcmd \"g_password ***",
            ),
            ("\"set g_password s3cret\"", "\"set g_password ***"),
            ("set g_password=s3cret", "set g_password ***"),
            ("g_password", "g_password"),
            ("", ""),
        ] {
            assert_eq!(
                log("pw", &format!("pw {line}")),
                Some(format!("Rcon from {from}: {shown}")),
                "{line}"
            );
        }
        let long = format!("pw say {}", "x".repeat(1100));
        assert_eq!(
            log("pw", &long),
            Some(format!("Rcon from {from}: say")),
            "a line too long to run"
        );
        for password in ["pw", ""] {
            for (line, shown) in [
                ("guess status now", "status"),
                ("guess \"set g_password s3cret\"", "set g_password ***"),
                ("guess", ""),
            ] {
                assert_eq!(
                    log(password, line),
                    Some(format!("Bad rcon from {from}: {shown}")),
                    "{line}"
                );
            }
        }
        let a = args(&["rcon", "pw", "status"]);
        assert_eq!(log_line(&Verdict::Limited, from, &a), None);
        assert_eq!(
            unknown_command("set g_password s3cret"),
            "Unknown command \"set g_password ***\"\n",
            "a quoted line is one word"
        );
    }

    #[test]
    fn an_empty_password_refuses_everything() {
        let mut r = Rcon::default();
        assert_eq!(
            r.check("", &args(&["rcon", "", "status"]), A, Instant::now()),
            Verdict::NoPassword
        );
    }

    #[test]
    fn the_command_line_requotes_tokens_with_spaces() {
        assert_eq!(
            command_line(&args(&["say", "hi there", "", "x"])),
            Some("say \"hi there\" \"\" x ".into())
        );
        assert_eq!(command_line(&[]), Some(String::new()));
        assert_eq!(command_line(&args(&[&"a".repeat(1023)])), None);
    }

    #[test]
    fn output_flushes_a_packet_before_it_would_overflow() {
        for letter in ["x", "\u{f6}"] {
            let mut r = Redirect::default();
            let line = format!("{}\n", letter.repeat(99));
            for _ in 0..200 {
                r.print(&line);
            }
            let out = r.finish();
            // 163 lines of 100 fit under 0x3fef; the 164th starts the next.
            let sizes: Vec<usize> = out.iter().map(|p| p.chars().count()).collect();
            let head = "print\n".len();
            assert_eq!(sizes, [head + 16300, head + 3700], "lines of {letter}");
        }
        let mut r = Redirect::default();
        let list: String = (0..300).map(|i| format!("{i:<99}\n")).collect();
        r.print(&list);
        let out = r.finish();
        assert_eq!(out.len(), 2, "one print of 300 lines");
        assert_eq!(out.concat().replace("print\n", ""), list);
        let mut r = Redirect::default();
        r.print(&"x".repeat(20_000));
        let cut = format!("print\n{}", "x".repeat(OUTPUT_BUF - 1));
        assert_eq!(r.finish(), ["print\n", &cut], "one line over the buffer");
        assert_eq!(Redirect::default().finish(), ["print\n"]);
    }
}
