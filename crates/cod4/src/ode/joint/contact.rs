//! Contains routines ported from the Open Dynamics Engine 0.5, Copyright (C) 2001-2004
//! Russell L. Smith, under its BSD license (LICENSE-ODE-BSD.txt beside this file). See NOTICE.
//!
//! The contact joint (type 4; `contactGetInfo1` 0x5b4270,
//! `contactGetInfo2` 0x5b4420): a normal row and, with friction, two more
//! (cod4-player-anims.md 10.4).

use super::Info2;
use crate::ode::body::Body;
use crate::ode::math::{V3, cross, dot, neg, plane_space, sub};
use crate::ode::quickstep::INFINITY;
use crate::ode::world::Params;

/// `dSurfaceParameters` (joint +0x44) as IW fills them, always in mode
/// 0x301c (0x5a6040, 0x5a2ba0): bounce, soft ERP and CFM, the friction
/// pyramid with one `mu` for both directions.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Surface {
    pub mu: f32,
    pub bounce: f32,
    pub bounce_vel: f32,
    pub soft_erp: f32,
    pub soft_cfm: f32,
}

/// A contact (`dContact` without the geoms): where, along which normal
/// (from body 2 into body 1) and how deep.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Contact {
    pub surface: Surface,
    pub pos: V3,
    pub normal: V3,
    pub depth: f32,
}

impl Contact {
    /// The normal row, and both friction rows when there is friction.
    pub(crate) fn info1(&self) -> usize {
        if self.surface.mu > 0.0 { 3 } else { 1 }
    }

    pub(crate) fn info2(&self, b: [Option<&Body>; 2], params: &Params, info: &mut Info2) {
        let s = &self.surface;
        let b1 = b[0].expect("contact attached");
        let n = self.normal;
        let c1 = sub(self.pos, b1.pos);
        let c2 = b[1].map(|b2| sub(self.pos, b2.pos));
        let row = |info: &mut Info2, k: usize, t: V3| {
            let r = &mut info.rows[k];
            r.j1l = t;
            r.j1a = cross(c1, t);
            if let Some(c2) = c2 {
                r.j2l = neg(t);
                r.j2a = neg(cross(c2, t));
            }
        };
        row(info, 0, n);

        let k = (info.fps as f64 * s.soft_erp as f64) as f32;
        let mut depth = (self.depth as f64 - params.contact_min_depth as f64) as f32;
        if depth < 0.0 {
            depth = 0.0;
        }
        // The cap compares against the product before it is stored.
        let kd = depth as f64 * k as f64;
        info.c[0] = if (params.contact_max_vel as f64) < kd {
            params.contact_max_vel
        } else {
            kd as f32
        };
        info.cfm[0] = s.soft_cfm;
        let r = info.rows[0];
        let mut out = (dot(r.j1l, b1.lvel) as f64 + dot(r.j1a, b1.avel) as f64) as f32;
        if let Some(b2) = b[1] {
            out = ((dot(r.j2l, b2.lvel) as f64 + dot(r.j2a, b2.avel) as f64) + out as f64) as f32;
        }
        if s.bounce_vel >= 0.0 && s.bounce_vel < -out {
            let nc = (-(s.bounce as f64) * out as f64) as f32;
            if info.c[0] < nc {
                info.c[0] = nc;
            }
        }
        info.rows[0].lo = 0.0;
        info.rows[0].hi = INFINITY;

        if s.mu > 0.0 {
            let (t1, t2) = plane_space(n);
            for (k, t) in [(1, t1), (2, t2)] {
                row(info, k, t);
                info.rows[k].lo = -s.mu;
                info.rows[k].hi = s.mu;
                info.findex[k] = 0;
            }
        }
    }
}
