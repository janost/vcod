//! Builtins that produce output. `println` and `logPrint` go to the server
//! log; `iPrintLn` is a reliable command to the clients.

use crate::game::host::GameHost;
use crate::game::profile::LostWord;
use vcod_gsc::{Cx, ErrorKind, Target, Value};

use super::{Builtin, Recv, Ret};

pub const NAMES: &[(&str, Builtin)] = &[
    ("println", print_line),
    ("print", print_line),
    // Empty on every build (1.1d 0x5cf34).
    ("assert", super::args::noop),
    ("logprint", log_print),
    ("iprintln", iprint_line),
    // To every client, also when a script names a receiver.
    ("announcement", |h, cx, _, a| announcement(h, cx, None, a)),
    ("clientannouncement", client_announcement),
];

pub fn print_line(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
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
fn log_print(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    host.log_printf(render(cx, args));
    print_line(host, cx, None, args)
}

/// `iPrintLn(message [, args...])` (`Scr_MakeGameMessage` 0x5ccd8): the reliable command `f
/// "<message>"`, to the receiver alone when there is one. The log line is vcod's: the probe reads
/// it.
pub fn iprint_line(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let text = game_message(host, cx, recv, args, "f")?;
    log::info!("script: iprintln {text}");
    Ok(Value::Undefined)
}

/// Sends the message of `args` under the command `word` and returns it.
pub(super) fn game_message(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Recv,
    args: &[Value],
    word: &str,
) -> Result<String, ErrorKind> {
    let text = super::message::construct(host, cx, args)?;
    let is_player = |a: &&Value| match a {
        Value::Entity(id) => host.ents.get(*id).is_some_and(|e| e.client.is_some()),
        _ => false,
    };
    // With two players retail sends a player's name for the word, a command he could pick for
    // every client, so vcod keeps the letter (cod2-protocol.md 15.5).
    let one_player = args.iter().filter(is_player).count() == 1;
    let lost = match host.profile.print.lost_word {
        LostWord::None => false,
        LostWord::PrintLn => word == "f",
        LostWord::ToAll => recv.is_none(),
    };
    let word = if one_player && lost { "" } else { word };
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
    Ok(text)
}

/// `announcement(message [, args...])` (0x5f0f0) and `clientAnnouncement(player, message [,
/// args...])` (0x5f134): the reliable command `c "<message>" 2` (cod11-gametypes-re-bel.md 3).
fn announcement(host: &mut GameHost, cx: &mut Cx, to: Recv, args: &[Value]) -> Ret {
    let text = super::message::construct(host, cx, args)?;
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

fn client_announcement(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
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
            // A print is a log line, not a runtime error, so it prints something rather than
            // failing the thread.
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

    /// The lines of `tests/fixtures/netchan/mp_carentan-dm-mapchange.txt`.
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

    /// The table of cod2-protocol.md 15.5, by the player arguments past the key.
    #[test]
    fn a_print_that_names_a_player_goes_out_under_retails_word() {
        use super::super::uo::iprint_line_bold;
        use crate::game::profile::{COD1_11, COD2, COD4};
        // `iPrintLn` and `iPrintLnBold` to all, then the two to one player
        for (profile, one) in [
            (&COD1_11, ["f", "g", "f", "g"]),
            (&COD2, ["", "g", "", "g"]),
            (&COD4, ["", "", "f", "g"]),
        ] {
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
            let Value::Entity(me) = players[0] else {
                unreachable!()
            };
            let key = vm.with_cx(|cx| Value::Localized(cx.intern_exact("MP_CONNECTED")));
            let forms: [(Builtin, Recv); 4] = [
                (iprint_line, None),
                (iprint_line_bold, None),
                (iprint_line, Some(Target::Entity(me))),
                (iprint_line_bold, Some(Target::Entity(me))),
            ];
            for (k, (print, recv)) in forms.into_iter().enumerate() {
                let mut word = |args: &[Value]| {
                    vm.with_cx(|cx| print(&mut host, cx, recv, args).unwrap());
                    let sent = std::mem::take(&mut host.client_commands);
                    assert_eq!(sent.len(), if recv.is_some() { 1 } else { 4 });
                    sent[0].1.split(" \"").next().unwrap().to_string()
                };
                let letter = ["f", "g", "f", "g"][k];
                let game = profile.game;
                for named in [0, 2, 3, 4] {
                    let args = [&[key], &players[..named]].concat();
                    assert_eq!(word(&args), letter, "{game:?}, form {k}, {named} players");
                }
                assert_eq!(word(&[key, players[1]]), one[k], "{game:?}, form {k}");
                let args = [key, players[1], Value::Int(30)];
                assert_eq!(word(&args), one[k], "{game:?}, form {k}, and a number");
            }
        }
    }

    /// cod11-gametypes-re-bel.md 3.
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

    /// `f32::to_string` gives `"0.33333334"` here, retail's `%g` `"0.333333"`.
    #[test]
    fn print_line_renders_floats_through_format_number() {
        let mut vm = vcod_gsc::Vm::new();
        vm.with_cx(|cx| assert_eq!(render(cx, &[Value::Float(1.0 / 3.0)]), "0.333333"));
    }
}
