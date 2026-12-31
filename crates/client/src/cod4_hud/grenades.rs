//! The grenade indicators (`CG_DrawGrenadeIndicators`, `iw3mp.exe` 0x42ce90,
//! docs/research/cod4-hud.md 21).

use super::hints::FIRST_WEAPON_HINT;
use super::*;
use crate::hud::grenades::{self, ICON, Marker, POINTER};
use glam::Vec3;
use vcod_cod4::net::flags::{PM_SPECTATOR, WEAPTYPE_GRENADE};

/// Faster than this a frag is still flying.
const RESTING_SPEED: f32 = 20.0;
/// What a frame takes at most.
const MAX_GRENADES: usize = 32;
/// A grenade's `projExplosionType`: 0 (grenade) or 6 (heavy).
const FRAG_EXPLOSIONS: [i32; 2] = [0, 6];
pub(super) const THROWBACK_ICON: &str = "hud_grenadethrowback";
/// `otherFlags` 2, a follower: no indicators, as for a spectator.
const OF_FOLLOWING: u32 = 2;

/// A grenade the frame takes: where it is and its icon's material.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HudGrenade {
    pub origin: Vec3,
    pub icon: &'static str,
}

impl Cod4Hud {
    /// `CG_AddHudGrenade` (0x42cd50): at most 32; the one the cursor hint names takes the throw
    /// back icon. `ceiling` is a trace, asked only of a resting frag (cod4-client-perf.md 38).
    pub(crate) fn hud_grenades(
        &self,
        s: &Cod4Session,
        ps: &crate::cod4_viewmodel::ViewPs,
        marker: &Marker,
        ceiling: &dyn Fn() -> f32,
        now: i32,
    ) -> Vec<HudGrenade> {
        use crate::play::cod4::{ET_MISSILE, position_at, weapon_list};
        let (Some(l), Some(gs), Some(snap)) =
            (&self.loaded, s.gamestate(), s.client().snapshots.last())
        else {
            return Vec::new();
        };
        let names = weapon_list(gs);
        let hinted = (snap.ps.word(vcod_cod4::ps_word!("cursorHint")) >= FIRST_WEAPON_HINT)
            .then(|| snap.ps.word(vcod_cod4::ps_word!("cursorHintEntIndex")));
        let resting = |e: &EntityState| {
            let speed2: f32 = vcod_cod4::es_word!(ET_MISSILE, 3 "lerp.pos.trDelta")
                .iter()
                .map(|&w| f32::from_bits(e.0[w]).powi(2))
                .sum();
            speed2 <= RESTING_SPEED * RESTING_SPEED
        };
        snap.entities
            .iter()
            .filter(|e| e.etype() == ET_MISSILE)
            .filter_map(|e| {
                let def = l.weapon(&names, e.0[vcod_cod4::es_word!(ET_MISSILE, "weapon")])?;
                let frag = def.def.weap_type == WEAPTYPE_GRENADE
                    && FRAG_EXPLOSIONS.contains(&def.def.proj_explosion)
                    && def.def.timed_detonation;
                if !frag || !resting(e) {
                    return None;
                }
                let origin = position_at(e, now);
                let offset = origin - ps.origin;
                if !grenades::in_range(
                    offset,
                    marker.reach(def.def.explosion_radius),
                    ps.view_height_current,
                    ceiling(),
                ) {
                    return None;
                }
                let icon = if hinted == Some(e.number()) {
                    THROWBACK_ICON
                } else {
                    ICON
                };
                Some(HudGrenade { origin, icon })
            })
            .take(MAX_GRENADES)
            .collect()
    }

    /// None for a spectator or a follower, or under a sight's overlay.
    pub(crate) fn grenade_indicators(
        &self,
        s: &Cod4Session,
        ps: &crate::cod4_viewmodel::ViewPs,
        marker: &Marker,
        ceiling: &dyn Fn() -> f32,
        size: (f32, f32),
        now: i32,
    ) -> Vec<HudQuad> {
        let (Some(l), false) = (&self.loaded, self.hidden(s)) else {
            return Vec::new();
        };
        if ps.pm_type == PM_SPECTATOR || ps.other_flags & OF_FOLLOWING != 0 {
            return Vec::new();
        }
        let held = s
            .gamestate()
            .and_then(|gs| l.weapon(&crate::play::cod4::weapon_list(gs), ps.view_weapon()));
        if held.is_some_and(|def| crate::cod4_crosshair::overlay_up(ps, def)) {
            return Vec::new();
        }
        let sp = ScreenPlacement::cod4(size.0, size.1);
        let ring = sp.virtual_to_real.map(|s| s * marker.offset);
        let rgba = [1.0, 1.0, 1.0, grenades::pulse_alpha(now)];
        let mut out = Vec::new();
        for g in self.hud_grenades(s, ps, marker, ceiling, now) {
            let images = [image_of(l, POINTER), image_of(l, g.icon)];
            grenades::draw_indicator(
                &sp,
                marker,
                ring,
                g.origin - ps.origin,
                ps.angles.y,
                rgba,
                images,
                &mut out,
            );
        }
        out
    }
}
