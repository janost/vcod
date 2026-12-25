//! Candidate rules on trial: a rule a branch is still judging, read with [`on`] and off unless a
//! test, a scenario line's `trial=` or `bot_match`'s `TRIAL=` turns it on (docs/dev/testing.md,
//! "Bot scenarios"). Master lists none. [`Trials::CONTROL`] (a line's `control=1`) is no rule: it
//! makes `Bot::rand` step its generator once more a draw, so a line it frees is one any change to
//! the bots' play frees.

/// Every candidate's name, one bit each in [`Trials`]. A branch adds its
/// own here and reads it with [`on`].
pub const TRIALS: &[&str] = &[];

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
