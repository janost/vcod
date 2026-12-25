//! Builtins that produce output. `println` and `logPrint` go to the server
//! log; `iPrintLn` is a reliable command to the clients.

use crate::game::host::GameHost;
use vcod_gsc::{Cx, ErrorKind, Target, Value};

use super::Builtin;

pub const NAMES: &[(&str, Builtin)] = &[
    ("println", print_line),
    ("logprint", log_print),
    ("iprintln", iprint_line),
    // To every client, also when a script names a receiver.
    ("announcement", |h, cx, _, a| announcement(h, cx, None, a)),
    ("clientannouncement", client_announcement),
];

pub fn print_line(
    host: &mut GameHost,
    cx: &mut Cx,
    _: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let line = render(cx, args);
    log::info!("script: {line}");
    // Retail's log splits a multi-line string into separate log lines; a
    // capture diff reads it the same way.
    for l in line.lines() {
        host.keep_script_line(l.to_string());
    }
    Ok(Value::Undefined)
}

/// `logPrint`: the joined text to `games_mp.log` as given
/// (`GScr_LogPrint`, CoD1 1.1 game.mp, CoD2 1.3), and to the script log.
fn log_print(
    host: &mut GameHost,
    cx: &mut Cx,
    _: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    host.log_printf(render(cx, args));
    print_line(host, cx, None, args)
}

/// `iPrintLn(message [, args...])` and its receiver form: the reliable
/// command `f "<message>"` to every client, or to the receiver alone when
/// one is given (`Scr_MakeGameMessage` 0x5ccd8 with the word `f`, reached
/// from 0x5cd28 with client -1 and from 0x45594 with the receiver). The
/// message itself is packed by [`super::message::construct`].
///
/// Retail writes no log line here; this one is vcod's, because the probe
/// reads the server log to see what a run did.
pub fn iprint_line(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let text = super::message::construct(host, cx, args);
    log::info!("script: iprintln {text}");
    let is_player = |a: &&Value| match a {
        Value::Entity(id) => host.ents.get(*id).is_some_and(|e| e.client.is_some()),
        _ => false,
    };
    let word = if host.profile.print.one_player_print_has_no_word {
        cod2_print_word(args.iter().filter(is_player).count())
    } else {
        "f"
    };
    // The same rewrite `setClientCvar` does: the message is the line's only
    // quoted argument, so a `"` in it would close that argument early.
    let cmd = format!("{word} \"{}\"", text.replace('"', "'"));
    match recv {
        Some(_) => {
            let slot = super::client::client_receiver(host, recv)?;
            host.client_commands.push(slot, cmd);
        }
        None => {
            for slot in host.client_slots() {
                host.client_commands.push(slot, cmd.clone());
            }
        }
    }
    Ok(Value::Undefined)
}

/// The word CoD2's and CoD4's `iPrintLn` sends for `players` player
/// arguments. Retail formats the word and the names through `va`'s two
/// buffers, so with one player it reads empty: `iprintln(&"MP_CONNECTED",
/// self)` goes out as ` "MP_CONNECTED\x15<name>^7"`, VERIFIED live. With two
/// it reads as a player's name there, a command he could pick for every
/// client; vcod sends `f` (cod2-protocol.md 15.5).
fn cod2_print_word(players: usize) -> &'static str {
    if players == 1 { "" } else { "f" }
}

/// `announcement(message [, args...])` (0x5f0f0) and
/// `clientAnnouncement(player, message [, args...])` (0x5f134): the reliable
/// command `c "<message>" 2`, to every client or to `player` alone. The
/// message is packed by [`super::message::construct`], the same packer
/// `iPrintLn` uses (docs/research/cod11-gametypes-re-bel.md, section 3).
fn announcement(
    host: &mut GameHost,
    cx: &mut Cx,
    to: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let text = super::message::construct(host, cx, args);
    log::info!("script: announcement {text}");
    let cmd = format!("c \"{}\" 2", text.replace('"', "'"));
    match to {
        Some(_) => {
            let slot = super::client::client_receiver(host, to)?;
            host.client_commands.push(slot, cmd);
        }
        None => {
            for slot in host.client_slots() {
                host.client_commands.push(slot, cmd.clone());
            }
        }
    }
    Ok(Value::Undefined)
}

fn client_announcement(
    host: &mut GameHost,
    cx: &mut Cx,
    _: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let (who, rest) = args.split_first().ok_or(ErrorKind::BadType(
        "clientAnnouncement needs a player and a message",
    ))?;
    let Value::Entity(id) = *who else {
        return Err(ErrorKind::BadType("not an entity"));
    };
    announcement(host, cx, Some(Target::Entity(id)), rest)
}

/// The rendered log line, split out from `print_line` so a test can pin it
/// without a log-capturing harness.
pub(crate) fn render(cx: &Cx, args: &[Value]) -> String {
    let mut out = String::new();
    for a in args {
        match cx.format_number(*a) {
            Some(s) => out.push_str(&s),
            // Undefined, entities, structs, arrays, function pointers and
            // anim references: none of these render for concatenation
            // either, but a print is a log line, not a runtime error, so
            // it prints something rather than failing the thread.
            None => out.push_str(&format!("{a:?}")),
        }
    }
    out
}

#[cfg(test)]
mod iprintln_tests {
    use super::*;
    use crate::game::commands::one;
    use crate::game::host::GameHost;

    /// The two forms, against the retail capture's own lines: the global
    /// `iprintln(&"MPSCRIPT_CONNECTED", self)` reaches every client as
    /// `f "MPSCRIPT_CONNECTED\x15vcod^7"`, and the receiver form reaches one
    /// (`tests/fixtures/netchan/mp_carentan-dm-mapchange.txt`).
    #[test]
    fn iprintln_goes_out_as_the_f_reliable_command() {
        let mut vm = vcod_gsc::Vm::new();
        let mut host = GameHost::new(&crate::game::profile::COD1_11, vec![String::new(); 2048]);
        let (a, b, key) = vm.with_cx(|cx| {
            let a = host.connect_client(cx, 0, "vcod").expect("a client");
            let b = host.connect_client(cx, 1, "other").expect("a client");
            (a, b, cx.intern_exact("MPSCRIPT_CONNECTED"))
        });
        vm.with_cx(|cx| {
            iprint_line(
                &mut host,
                cx,
                None,
                &[Value::Localized(key), Value::Entity(a)],
            )
            .unwrap();
            iprint_line(
                &mut host,
                cx,
                Some(Target::Entity(b)),
                &[Value::Localized(key)],
            )
            .unwrap();
        });
        assert_eq!(
            host.client_commands,
            vec![
                (one(0), "f \"MPSCRIPT_CONNECTED\u{15}vcod^7\"".to_string()),
                (one(1), "f \"MPSCRIPT_CONNECTED\u{15}vcod^7\"".to_string()),
                (one(1), "f \"MPSCRIPT_CONNECTED\u{15}\"".to_string()),
            ]
        );
    }

    /// CoD2's and CoD4's print word is empty for one player, as captured,
    /// and `f` for any other count: a name is never in front of the first
    /// quote, where `w x` would drop everybody.
    #[test]
    fn a_print_that_names_two_players_keeps_the_names_in_the_quotes() {
        use crate::game::profile::{COD2, COD4};
        for profile in [&COD2, &COD4] {
            let mut vm = vcod_gsc::Vm::new();
            let mut host = GameHost::new(profile, vec![String::new(); 2048]);
            let players: Vec<Value> = ["a", "w x", "v cg_fov 1", "d 5 x"]
                .iter()
                .enumerate()
                .map(|(slot, name)| {
                    vm.with_cx(|cx| {
                        Value::Entity(host.connect_client(cx, slot, name).expect("a client"))
                    })
                })
                .collect();
            let key = vm.with_cx(|cx| cx.intern_exact("MP_CONNECTED"));
            let mut print = |args: &[Value]| {
                vm.with_cx(|cx| iprint_line(&mut host, cx, None, args).unwrap());
                let sent = std::mem::take(&mut host.client_commands);
                assert_eq!(sent.len(), 4);
                sent[0].1.clone()
            };
            for n in [0, 2, 3, 4] {
                let cmd = print(&players[..n]);
                assert!(cmd.starts_with("f \""), "{n} players: {cmd:?}");
            }
            assert_eq!(
                print(&[Value::Localized(key), players[1]]),
                " \"MP_CONNECTED\u{15}w x^7\""
            );
        }
    }

    /// `announcement` reaches every client as `c "<message>" 2`, the form
    /// retail sent for `re`'s `RE_MATCHSTARTING`, and `clientAnnouncement`'s
    /// receiver form reaches one (docs/research/cod11-gametypes-re-bel.md 3).
    #[test]
    fn announcement_goes_out_as_the_c_reliable_command() {
        let mut vm = vcod_gsc::Vm::new();
        let mut host = GameHost::new(&crate::game::profile::COD1_11, vec![String::new(); 2048]);
        let ents = &mut host.ents;
        let (b, key) = vm.with_cx(|cx| {
            ents.spawn_client(cx, 0, None).expect("a client");
            let b = ents.spawn_client(cx, 1, None).expect("a client");
            (b, cx.intern_exact("RE_MATCHSTARTING"))
        });
        vm.with_cx(|cx| {
            announcement(&mut host, cx, None, &[Value::Localized(key)]).unwrap();
            announcement(
                &mut host,
                cx,
                Some(Target::Entity(b)),
                &[Value::Localized(key)],
            )
            .unwrap();
        });
        let cmd = "c \"RE_MATCHSTARTING\u{15}\" 2".to_string();
        assert_eq!(
            host.client_commands,
            vec![(one(0), cmd.clone()), (one(1), cmd.clone()), (one(1), cmd)]
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use vcod_gsc::{Atom, EntId, Host, Target};

    /// A `Host` that hands `render`'s output back to the test instead of
    /// the server log, so the assertion below does not need a log-capturing
    /// harness. Its `builtin` ignores `name` and always renders `args`,
    /// since the test only needs one call site.
    struct CaptureHost(RefCell<String>);

    impl Host for CaptureHost {
        fn builtin(
            &mut self,
            cx: &mut Cx,
            _name: Atom,
            _recv: Option<Target>,
            args: &[Value],
        ) -> Result<Value, ErrorKind> {
            *self.0.borrow_mut() = render(cx, args);
            Ok(Value::Undefined)
        }

        fn get_field(&mut self, _cx: &mut Cx, _ent: EntId, _field: Atom) -> Value {
            Value::Undefined
        }

        fn set_field(
            &mut self,
            _cx: &mut Cx,
            _ent: EntId,
            _field: Atom,
            _value: Value,
        ) -> Result<(), ErrorKind> {
            unreachable!("not exercised by this test")
        }

        fn roots(&self, _out: &mut Vec<Value>) {}
    }

    /// `f32::to_string` and `Cx::format_number`'s `%g` renderer diverge for
    /// `1.0 / 3.0`: `"0.33333334"` vs. `"0.333333"`. `print_line` must use
    /// the latter, the same renderer `env::set_cull_fog` uses, so a number
    /// prints identically no matter which builtin printed it.
    #[test]
    fn print_line_renders_floats_through_format_number() {
        let mut vm = vcod_gsc::Vm::new();
        let mut host = CaptureHost(RefCell::new(String::new()));
        let src = "main() { anyBuiltin(1.0 / 3.0); }";
        let ast = vcod_gsc::parse::parse_file(src).unwrap();
        let fns = vcod_gsc::compile::compile_file(&ast, "test", vm.interner_mut()).unwrap();
        vm.install(fns).unwrap();
        let f = vm.func_ref("test", "main");
        vm.call_now(&mut host, f, None, Vec::new()).unwrap();

        assert_eq!(host.0.into_inner(), "0.333333");
    }
}
