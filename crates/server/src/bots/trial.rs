//! Candidate rules on trial: a rule a branch is still judging, read with
//! [`on`] and off unless a test turns it on (`Server::test_bot_trial`, a
//! scenario line's `trial=`, `bot_match`'s `TRIAL=`). A replay line then
//! plays the census's match to the stall window without the rule and the
//! window with it (bot-navigation.md 3.13.107; docs/dev/testing.md, "Bot
//! scenarios"). Master lists none: a rule merges unconditional. Without
//! the `testing` feature [`on`] is `false` and the bots' pass sets nothing.
//!
//! The control is not a rule: [`Trials::CONTROL`] (a replay line's
//! `control=1`, `bot_match`'s `CONTROL=1`) makes [`control`] true, and
//! `Bot::rand` then steps its generator once more on each draw. Nothing
//! else changes, so a line it frees is a line any change to the bots' play
//! frees (bot-navigation.md 3.13.110).

/// Every candidate's name, one bit each in [`Trials`]. A branch adds its
/// own here and reads it with [`on`].
pub const TRIALS: &[&str] = &["frag_wait"];

const _: () = assert!(TRIALS.len() <= 31, "Trials holds 31 and the control");

/// A set of [`TRIALS`], by bit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trials(u32);

impl Trials {
    /// The control's bit, past every [`TRIALS`] index.
    pub const CONTROL: Trials = Trials(1 << 31);

    /// The trial `name`; an error listing [`TRIALS`] for any other.
    pub fn named(name: &str) -> Result<Trials, String> {
        TRIALS
            .iter()
            .position(|t| *t == name)
            .map(|i| Trials(1 << i))
            .ok_or_else(|| format!("no trial {name:?} (bots::trial::TRIALS: {TRIALS:?})"))
    }

    /// Both sets' trials.
    pub fn with(self, t: Trials) -> Trials {
        Trials(self.0 | t.0)
    }

    /// These trials but `t`'s.
    pub fn without(self, t: Trials) -> Trials {
        Trials(self.0 & !t.0)
    }
}

#[cfg(any(test, feature = "testing"))]
thread_local! {
    /// The trials on for this thread's bots' pass ([`enter`]).
    static ON: std::cell::Cell<Trials> = const { std::cell::Cell::new(Trials(0)) };
}

/// Whether candidate `name` is on in this bots' pass. Panics on a name not
/// in [`TRIALS`] once any trial is on.
#[inline]
pub fn on(name: &'static str) -> bool {
    #[cfg(any(test, feature = "testing"))]
    {
        let set = Trials(ON.get().0 & !Trials::CONTROL.0);
        set.0 != 0 && set.0 & Trials::named(name).unwrap_or_else(|e| panic!("{e}")).0 != 0
    }
    #[cfg(not(any(test, feature = "testing")))]
    {
        let _ = name;
        false
    }
}

/// Whether the control is on in this bots' pass: every bot's random draws
/// turned over. `false` without the `testing` feature.
#[inline]
pub fn control() -> bool {
    #[cfg(any(test, feature = "testing"))]
    {
        ON.get().0 & Trials::CONTROL.0 != 0
    }
    #[cfg(not(any(test, feature = "testing")))]
    {
        false
    }
}

/// This thread's trials, for a worker that thinks for it
/// (`bots::driver::par`).
pub(crate) fn here() -> Trials {
    #[cfg(any(test, feature = "testing"))]
    return ON.get();
    #[cfg(not(any(test, feature = "testing")))]
    Trials::default()
}

/// Runs `f` with `t` on.
pub(crate) fn enter<R>(t: Trials, f: impl FnOnce() -> R) -> R {
    #[cfg(any(test, feature = "testing"))]
    {
        let was = ON.replace(t);
        let r = f();
        ON.set(was);
        r
    }
    #[cfg(not(any(test, feature = "testing")))]
    {
        let _ = t;
        f()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The control is read inside [`enter`] only and is no named rule:
    /// [`on`] stays quiet for it with [`TRIALS`] empty.
    #[test]
    fn the_control_is_on_only_inside_its_pass() {
        assert!(!control());
        enter(Trials::CONTROL, || {
            assert!(control());
            if let Some(&name) = TRIALS.first() {
                assert!(!on(name));
            }
        });
        assert!(!control());
    }
}
