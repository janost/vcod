//! `Scr_ConstructMessageString` (`game.mp.i386.so` 0x594d0): the one string a
//! localized message and its substitution arguments are packed into, which
//! `setClientCvar`, `iPrintLn` and the pickup messages all send verbatim.
//!
//! The two separators and where each goes are on `ARG_SEP`, `PART_SEP` and
//! `construct` below; the live cases are `cod11-map-cycle.md` 8.2 and
//! `cod11-chat.md` 1.

use crate::game::host::GameHost;
use crate::game::profile::Packer;
use crate::game::slot::ClientSlot;
use vcod_gsc::{Cx, ErrorKind, Value};

/// The separator before an argument the client substitutes into the key it
/// follows (0x59797, 0x599e5).
const ARG_SEP: char = '\u{15}';

/// The separator between two message parts, either of which the client
/// localizes on its own (0x5967d, 0x59924).
const PART_SEP: char = '\u{14}';

/// `Scr_ConstructMessageString`: a localized key joins with [`PART_SEP`], anything else as the
/// game's [`Packer`] marks it. A player renders as his name with a `^7` colour reset (0x767d9).
pub fn construct(host: &GameHost, cx: &Cx, args: &[Value]) -> Result<String, ErrorKind> {
    let mut out = String::new();
    // Retail opens with the flag set, so a message that opens with a number gets a leading `\x15`.
    let mut after_key = true;
    let packer = host.profile.print.packer;
    for &a in args {
        match a {
            Value::Localized(k) => {
                if !out.is_empty() {
                    out.push(PART_SEP);
                }
                out.push_str(cx.resolve(k));
                after_key = true;
            }
            other => {
                let text = match other {
                    Value::Entity(id) => match ClientSlot::of_entity(&host.ents, id) {
                        Some(s) => format!("{}^7", host.client_name(s.index())),
                        None => return Err(ErrorKind::BadType("Entity is not a player")),
                    },
                    _ => cx.format_number(other).ok_or_else(|| {
                        ErrorKind::Custom(format!("cannot cast {} to string", other.type_name()))
                    })?,
                };
                if text.is_empty() && packer == Packer::Cod4 {
                    continue;
                }
                // A part with letters is another message the client localizes; anything else is an
                // argument for the key before it.
                if packer == Packer::Cod1
                    && text.chars().any(|c| c.is_ascii_alphabetic())
                    && !matches!(other, Value::Entity(_))
                {
                    if !out.is_empty() {
                        out.push(PART_SEP);
                    }
                } else if after_key || packer == Packer::Cod4 {
                    out.push(ARG_SEP);
                }
                out.push_str(&text);
                after_key = false;
            }
        }
    }
    if after_key && packer == Packer::Cod1 {
        out.push(ARG_SEP);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::profile::{COD1_11, COD2, COD4};

    /// A host with one client entity named `vcod` in slot 0, the name the two
    /// retail captures were taken under.
    fn host_with_client(vm: &mut vcod_gsc::Vm) -> GameHost {
        let mut host = GameHost::new(&COD1_11, vec![String::new(); 2048]);
        let id = vm.with_cx(|cx| host.connect_client(cx, 0, "vcod")).unwrap();
        assert_eq!(id, vcod_gsc::EntId(0, 0));
        host
    }

    /// From `tests/fixtures/netchan/mp_carentan-dm-mapchange.txt`.
    #[test]
    fn a_localized_message_packs_the_way_retail_packs_it() {
        let mut vm = vcod_gsc::Vm::new();
        let host = host_with_client(&mut vm);
        let key = vm.with_cx(|cx| cx.intern_exact("MPSCRIPT_WINS"));
        assert_eq!(
            vm.with_cx(|cx| construct(&host, cx, &[Value::Localized(key)]).unwrap()),
            "MPSCRIPT_WINS\u{15}"
        );
        assert_eq!(
            vm.with_cx(|cx| construct(
                &host,
                cx,
                &[Value::Localized(key), Value::Entity(vcod_gsc::EntId(0, 0))]
            )
            .unwrap()),
            "MPSCRIPT_WINS\u{15}vcod^7"
        );
    }

    /// Retail's own strings: `GAME_PICKUP_HEALTH\x15%i`, `GAME_PICKUP_AMMO\x14%s`.
    #[test]
    fn a_number_argument_and_a_second_key_take_different_separators() {
        let mut vm = vcod_gsc::Vm::new();
        let host = GameHost::new(&COD1_11, vec![String::new(); 2048]);
        let (a, b) = vm.with_cx(|cx| (cx.intern_exact("GAME_A"), cx.intern_exact("GAME_B")));
        assert_eq!(
            vm.with_cx(|cx| construct(&host, cx, &[Value::Localized(a), Value::Int(25)]).unwrap()),
            "GAME_A\u{15}25"
        );
        assert_eq!(
            vm.with_cx(
                |cx| construct(&host, cx, &[Value::Localized(a), Value::Localized(b)]).unwrap()
            ),
            "GAME_A\u{14}GAME_B\u{15}"
        );
        for (profile, two) in [
            (&COD1_11, "GAME_A\u{15}12"),
            (&COD2, "GAME_A\u{15}12"),
            (&COD4, "GAME_A\u{15}1\u{15}2"),
        ] {
            let host = GameHost::new(profile, vec![String::new(); 2048]);
            assert_eq!(
                vm.with_cx(|cx| construct(
                    &host,
                    cx,
                    &[Value::Localized(a), Value::Int(1), Value::Int(2)]
                )
                .unwrap()),
                two,
                "two arguments on {:?}",
                profile.game
            );
            let bad = [
                Value::Undefined,
                vm.with_cx(|cx| Value::Array(cx.new_array())),
                Value::Entity(vcod_gsc::EntId(1, 0)),
            ];
            for v in bad {
                let args = [Value::Localized(a), v];
                let r = vm.with_cx(|cx| construct(&host, cx, &args));
                assert!(r.is_err(), "{v:?} on {:?}", profile.game);
            }
        }
        // `isalpha` in the C locale: letters past ASCII are no message.
        let accents = vm.with_cx(|cx| cx.intern_exact("\u{cf}\u{f0}"));
        assert_eq!(
            vm.with_cx(
                |cx| construct(&host, cx, &[Value::Localized(a), Value::String(accents)]).unwrap()
            ),
            "GAME_A\u{15}\u{cf}\u{f0}"
        );
    }
}
