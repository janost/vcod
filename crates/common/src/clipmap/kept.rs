//! Values on the x87 stack as the 1.7 ports keep them: an `f64` at the
//! client's 53 bits, an [`F80`] at the server's 64, or a [`Bounded`]
//! double that answers as the server's 64 bits where it can tell what they
//! hold and asks for the [`F80`] run where it cannot ([`exact`],
//! cod4-collision.md 3.1, 3.2).

use std::cell::Cell;
use std::ops::{Add, Div, Mul, Neg, Sub};

use glam::Vec3;

use crate::x87::F80;

/// A value on the x87 stack as a port keeps it.
pub(super) trait Kept:
    Copy
    + PartialOrd
    + Add<Output = Self>
    + Sub<Output = Self>
    + Mul<Output = Self>
    + Div<Output = Self>
    + Neg<Output = Self>
{
    /// A float or a double constant, exactly.
    fn of(x: f64) -> Self;
    /// `fstps`.
    fn st(self) -> f32;
    /// `fstpl` and its reload.
    fn dbl(self) -> Self;
    /// `fsqrt`.
    fn sqrt(self) -> Self;
}

impl Kept for f64 {
    fn of(x: f64) -> f64 {
        x
    }
    fn st(self) -> f32 {
        self as f32
    }
    fn dbl(self) -> f64 {
        self
    }
    fn sqrt(self) -> f64 {
        f64::sqrt(self)
    }
}

impl Kept for F80 {
    fn of(x: f64) -> F80 {
        F80::from_f64(x)
    }
    fn st(self) -> f32 {
        self.to_f32()
    }
    fn dbl(self) -> F80 {
        F80::from_f64(self.to_f64())
    }
    fn sqrt(self) -> F80 {
        F80::sqrt(self)
    }
}

pub(super) fn kf<K: Kept>(x: f32) -> K {
    K::of(f64::from(x))
}

/// `(a.x b.x + a.y b.y) + a.z b.z`, kept.
pub(super) fn dot_k<K: Kept>(a: [K; 3], b: [K; 3]) -> K {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

pub(super) fn vk<K: Kept>(v: Vec3) -> [K; 3] {
    v.to_array().map(kf)
}

/// A kept value stored to a float and loaded back.
pub(super) fn stk<K: Kept>(x: K) -> K {
    kf(x.st())
}

/// Twice a double's unit roundoff: a step's rounding at 53 bits and at the
/// server's 64, as a share of its result.
pub(super) const U: f64 = f64::EPSILON;

/// A bound grown at its check for the rounding of its own sums.
pub(super) const GROW: f64 = 1.0 + 1e-12;

/// The mantissa bits under a float's.
const LOW29: u64 = (1 << 29) - 1;

/// Whether every value within `e` of `v` stores `v`'s float, sign and
/// all: rounding is monotonic, and the bound grown by an ulp of `v` takes a
/// `v` on a float midpoint past it.
#[inline]
pub(super) fn clear(v: f64, e: f64) -> bool {
    let e = e * GROW + v.abs() * U;
    let b = (v as f32).to_bits();
    ((v - e) as f32).to_bits() == b && ((v + e) as f32).to_bits() == b
}

thread_local! {
    /// Set when a [`Bounded`] store or compare could have gone otherwise
    /// at 64 bits.
    static UNSURE: Cell<bool> = const { Cell::new(false) };
}

#[cold]
fn unsure() {
    UNSURE.with(|u| u.set(true));
}

/// `fast`'s answer when no [`Bounded`] step in it was unsure, else
/// `slow`'s. `fast` runs no other `exact`.
pub(super) fn exact<T>(fast: impl FnOnce() -> T, slow: impl FnOnce() -> T) -> T {
    UNSURE.with(|u| u.set(false));
    let t = fast();
    if UNSURE.with(|u| u.replace(false)) {
        slow()
    } else {
        t
    }
}

/// A double and a bound on its distance from what the server's 64-bit
/// stack holds for the same steps on the same floats, each step's own
/// rounding within `U` of its result; exact (0) off exact terms whose
/// double sum or product is. A store that a float midpoint within the
/// bound could round otherwise, or a compare the bound straddles, marks
/// the run unsure ([`exact`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Bounded {
    v: f64,
    e: f64,
}

impl Bounded {
    /// `v` off inputs whose bounds come to `prop`.
    #[inline]
    fn new(v: f64, prop: f64) -> Bounded {
        Bounded {
            v,
            e: prop + U * v.abs(),
        }
    }
}

impl Kept for Bounded {
    #[inline]
    fn of(x: f64) -> Bounded {
        Bounded { v: x, e: 0.0 }
    }
    #[inline]
    fn st(self) -> f32 {
        if self.e != 0.0 && !clear(self.v, self.e) {
            unsure();
        }
        self.v as f32
    }
    #[inline]
    fn dbl(self) -> Bounded {
        Bounded::new(self.v, self.e)
    }
    #[inline]
    fn sqrt(self) -> Bounded {
        let v = self.v.sqrt();
        let e = if v > 0.0 {
            (self.e / v).min(self.e.sqrt())
        } else {
            self.e.sqrt()
        };
        Bounded::new(v, e)
    }
}

impl PartialOrd for Bounded {
    #[inline]
    fn partial_cmp(&self, o: &Bounded) -> Option<std::cmp::Ordering> {
        let e = self.e + o.e;
        // A NaN gap is unsure too.
        #[allow(clippy::neg_cmp_op_on_partial_ord)]
        if e != 0.0 && !((self.v - o.v).abs() > e * GROW) {
            unsure();
        }
        self.v.partial_cmp(&o.v)
    }
}

impl Neg for Bounded {
    type Output = Bounded;
    #[inline]
    fn neg(self) -> Bounded {
        Bounded {
            v: -self.v,
            e: self.e,
        }
    }
}

impl Add for Bounded {
    type Output = Bounded;
    #[inline]
    fn add(self, o: Bounded) -> Bounded {
        let v = self.v + o.v;
        // Knuth's two-sum: exact terms whose double sum is exact.
        let bb = v - self.v;
        if self.e + o.e == 0.0 && (self.v - (v - bb)) + (o.v - bb) == 0.0 {
            return Bounded { v, e: 0.0 };
        }
        Bounded::new(v, self.e + o.e)
    }
}

impl Sub for Bounded {
    type Output = Bounded;
    #[inline]
    fn sub(self, o: Bounded) -> Bounded {
        self + -o
    }
}

impl Mul for Bounded {
    type Output = Bounded;
    #[inline]
    fn mul(self, o: Bounded) -> Bounded {
        let v = self.v * o.v;
        // Two exact floats multiply exactly.
        if self.e + o.e == 0.0 && (self.v.to_bits() | o.v.to_bits()) & LOW29 == 0 {
            return Bounded { v, e: 0.0 };
        }
        let prop = self.v.abs() * o.e + (o.v.abs() + o.e) * self.e;
        Bounded::new(v, prop)
    }
}

impl Div for Bounded {
    type Output = Bounded;
    #[inline]
    fn div(self, o: Bounded) -> Bounded {
        let v = self.v / o.v;
        let room = o.v.abs() - o.e;
        let e = if room > 0.0 {
            (self.e + v.abs() * o.e) / room
        } else {
            f64::INFINITY
        };
        Bounded::new(v, e)
    }
}
