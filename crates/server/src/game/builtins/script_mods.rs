//! What a mod's script calls on CoD2 and CoD4 and no stock script does: one handler where the two
//! binaries agree. An address pair is `cod2_lnxded` 1.3's, then `cod4_lnxded` 1.7's; the rules are in
//! cod2-gsc-diff.md 5.2.3 and cod4-gsc.md 9.5.3.

use vcod_gsc::{Cx, EntId, ErrorKind, Value};

use super::args::{int, string};
use super::{Builtin, Recv, Ret};
use crate::game::host::GameHost;

pub const NAMES: &[(&str, Builtin)] = &[
    ("setvotestring", set_vote_string),
    ("setvotetime", |h, cx, _, a| {
        vote_number(h, cx, a, GameHost::script_vote_time)
    }),
    ("setvoteyescount", |h, cx, _, a| {
        vote_number(h, cx, a, GameHost::script_vote_yes)
    }),
    ("setvotenocount", |h, cx, _, a| {
        vote_number(h, cx, a, GameHost::script_vote_no)
    }),
    ("setwinningplayer", set_winning_player),
    ("setwinningteam", set_winning_team),
    // Constants of the binaries (0x81105c0, 0x81105d4; 0x80bb2a4, 0x80bb294).
    ("getclanid", |_, cx, _, _| {
        Ok(Value::String(cx.intern_exact("0")))
    }),
    ("getclanname", empty_string),
];

pub(super) fn empty_string(_: &mut GameHost, cx: &mut Cx, _: Recv, _: &[Value]) -> Ret {
    Ok(Value::String(cx.intern_exact("")))
}

/// `setVoteString(text)` (0x8116e3a, 0x80bb7e0).
fn set_vote_string(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    if !a.is_empty() {
        let text = string(cx, a.first(), "setVoteString takes a string")?;
        host.script_vote_string(text.into_owned());
    }
    Ok(Value::Undefined)
}

/// `setVoteTime(ms)` (0x8116ee2, 0x80bb73e), `setVoteYesCount(n)` (0x8116f72, 0x80bb360) and
/// `setVoteNoCount(n)` (0x8116fdc, 0x80bb320).
fn vote_number(host: &mut GameHost, cx: &Cx, a: &[Value], set: fn(&mut GameHost, i32)) -> Ret {
    if !a.is_empty() {
        set(host, int(cx, a.first(), "the vote takes a number")?);
    }
    Ok(Value::Undefined)
}

/// The live entity an argument names.
fn entity_arg(host: &GameHost, v: Option<&Value>) -> Result<EntId, ErrorKind> {
    match v {
        Some(&Value::Entity(id)) if host.ents.get(id).is_some_and(|e| e.hud.is_none()) => Ok(id),
        _ => Err(ErrorKind::BadType("not an entity")),
    }
}

/// `setWinningPlayer(player)` (0x8115a82, 0x80bd504): one past his number.
fn set_winning_player(host: &mut GameHost, _: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let id = entity_arg(host, a.first())?;
    set_winner(host, id.0 as i32 + 1)
}

/// `setWinningTeam(team)` (0x8115b40, 0x80bd412), in the team's own case.
fn set_winning_team(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let team = string(cx, a.first(), "setWinningTeam takes a team")?;
    let winner = match &*team {
        "allies" => -2,
        "axis" => -1,
        "none" => 0,
        _ => {
            return Err(ErrorKind::Custom(format!(
                "Illegal team string '{team}'. Must be allies, axis, or none."
            )));
        }
    };
    set_winner(host, winner)
}

/// `winner` is the one key of its configstring.
fn set_winner(host: &mut GameHost, winner: i32) -> Ret {
    let slot = host.allocators.layout().winner;
    host.configstrings.set(slot, format!("\\winner\\{winner}"));
    Ok(Value::Undefined)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_gsc::Vm;

    /// A call that is wrong and what its thread dies of, on both games but for the last rows. `self`
    /// is a player.
    #[test]
    fn a_wrong_call_ends_its_thread_with_retails_error() {
        use crate::game::profile::{COD2, COD4};
        const TEAM: &str = "Illegal team string 'Allies'. Must be allies, axis, or none.";
        const BOTH: &[(&str, &str)] = &[
            ("setWinningTeam(\"Allies\");", TEAM),
            ("setWinningPlayer(3);", "not an entity"),
            ("setVoteTime(\"soon\");", "the vote takes a number"),
        ];
        const COD2_ONLY: &[(&str, &str)] = &[];
        const COD4_ONLY: &[(&str, &str)] = &[];
        for (profile, own) in [(&COD2, COD2_ONLY), (&COD4, COD4_ONLY)] {
            for (call, error) in BOTH.iter().chain(own) {
                let mut vm = Vm::new();
                vm.apply_profile(&profile.vm);
                let src = format!("#using_animtree(\"multiplayer\");\ncall() {{ {call} }}");
                let ast = vcod_gsc::parse::parse_file(&src).unwrap();
                let fns = vcod_gsc::compile::compile_file(&ast, "mod", vm.interner_mut()).unwrap();
                vm.install(fns).unwrap();
                let mut host = GameHost::new(profile, vec![String::new(); 4096]);
                let me = vm.with_cx(|cx| host.connect_client(cx, 0, "p0"));
                let call_fn = vm.func_ref("mod", "call");
                let me = me.map(vcod_gsc::Target::Entity);
                let got = vm.call_now(&mut host, call_fn, me, Vec::new());
                let got = format!("{:?}", got.expect_err(call));
                // `Debug` escapes the quotes and line ends of the texts.
                let want = format!("{error:?}");
                assert!(
                    got.contains(want.trim_matches('"')),
                    "{:?} {call}: {got}",
                    profile.game
                );
            }
        }
    }
}
