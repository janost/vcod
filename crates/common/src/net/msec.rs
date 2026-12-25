//! [`Msec`]: a wire or level clock in milliseconds. Arithmetic wraps as retail's `int` does, in
//! vcod's dev profile too, where a bare `i32` traps. Durations stay `i32`.
//!
//! `<` and `>=` are the plain signed compare retail makes on two clocks, not wrap-aware
//! (`SV_UserMove`, `cod_lnxded` 1.1d 0x8087286, `cod11-combat.md` 3.6; `CG_ProcessSnapshots`,
//! `cod2-protocol.md` 18.5). [`Msec::since`] is the wrapping difference
//! (`CG_SetFrameInterpolation`, `cod2-protocol.md` 18.5; `G_Spawn`, CoD2 0x811e9ad,
//! `cod2-protocol.md` 15.1).

use std::ops::{Add, AddAssign, Sub, SubAssign};

/// A clock in ms as retail's `int` holds it. Arithmetic wraps.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Msec(i32);

impl Msec {
    pub const ZERO: Msec = Msec(0);
    pub const MIN: Msec = Msec(i32::MIN);
    pub const MAX: Msec = Msec(i32::MAX);

    /// The clock a raw wire word or legacy `i32` holds.
    pub const fn from_raw(ms: i32) -> Msec {
        Msec(ms)
    }

    /// The raw `int`, as the wire carries it.
    pub const fn raw(self) -> i32 {
        self.0
    }

    /// `self - earlier` as retail's `int` subtraction: wraps, so a clock
    /// just past `i32::MAX` is still a few ms after one just below it.
    pub const fn since(self, earlier: Msec) -> i32 {
        self.0.wrapping_sub(earlier.0)
    }
}

/// The raw ms, as a capture or log line prints the `int`.
impl std::fmt::Display for Msec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// The raw ms too, so a struct's `{:?}` reads as it did with an `i32`.
impl std::fmt::Debug for Msec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.0, f)
    }
}

impl Add<i32> for Msec {
    type Output = Msec;
    fn add(self, ms: i32) -> Msec {
        Msec(self.0.wrapping_add(ms))
    }
}

impl Sub<i32> for Msec {
    type Output = Msec;
    fn sub(self, ms: i32) -> Msec {
        Msec(self.0.wrapping_sub(ms))
    }
}

/// The wrapping difference, [`Msec::since`].
impl Sub for Msec {
    type Output = i32;
    fn sub(self, earlier: Msec) -> i32 {
        self.since(earlier)
    }
}

impl AddAssign<i32> for Msec {
    fn add_assign(&mut self, ms: i32) {
        *self = *self + ms;
    }
}

impl SubAssign<i32> for Msec {
    fn sub_assign(&mut self, ms: i32) {
        *self = *self - ms;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arithmetic_wraps_as_a_c_int() {
        assert_eq!(Msec::MAX + 1, Msec::MIN);
        assert_eq!(Msec::MIN - 1, Msec::MAX);
        let mut t = Msec::MAX;
        t += 10;
        assert_eq!(t.raw(), i32::MIN + 9);
        t -= 10;
        assert_eq!(t, Msec::MAX);
        assert_eq!(Msec::MIN - Msec::MAX, 1);
        assert_eq!(Msec::MAX - Msec::MIN, -1);
    }

    #[test]
    fn since_is_wrap_aware_and_ord_is_not() {
        let before = Msec::MAX - 5;
        let after = before + 10;
        assert_eq!(after.since(before), 10);
        // The plain signed compare retail's `jg`/`jle` make reads the
        // wrapped clock as the earlier one.
        assert!(after < before);
    }
}
