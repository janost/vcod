//! The axial box a trace walk tests the sweep's own box against at every
//! node, its corners padded to four lanes so that a test is two compares.

use glam::{Vec3, Vec3A};

/// An axial box; inverted when nothing is in it.
#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    pub lo: Vec3A,
    pub hi: Vec3A,
}

impl Bounds {
    pub const ALL: Bounds = Bounds {
        lo: Vec3A::NEG_INFINITY,
        hi: Vec3A::INFINITY,
    };
    pub const NONE: Bounds = Bounds {
        lo: Vec3A::INFINITY,
        hi: Vec3A::NEG_INFINITY,
    };

    pub fn new(lo: Vec3, hi: Vec3) -> Bounds {
        Bounds {
            lo: lo.into(),
            hi: hi.into(),
        }
    }

    /// Whether the two boxes overlap or touch; false for a NaN.
    #[inline]
    pub fn meets(&self, o: &Bounds) -> bool {
        (self.lo.cmple(o.hi) & self.hi.cmpge(o.lo)).all()
    }

    /// Whether a gap lies between the two on some axis; false for a NaN.
    #[inline]
    pub fn apart(&self, o: &Bounds) -> bool {
        (self.hi.cmplt(o.lo) | self.lo.cmpgt(o.hi)).any()
    }

    #[inline]
    pub fn holds(&self, p: Vec3A) -> bool {
        (self.lo.cmple(p) & self.hi.cmpge(p)).all()
    }

    /// The box with each side moved out by `by`.
    pub fn grown(&self, by: f32) -> Bounds {
        Bounds {
            lo: self.lo - Vec3A::splat(by),
            hi: self.hi + Vec3A::splat(by),
        }
    }

    pub fn union(&self, o: &Bounds) -> Bounds {
        Bounds {
            lo: self.lo.min(o.lo),
            hi: self.hi.max(o.hi),
        }
    }
}
