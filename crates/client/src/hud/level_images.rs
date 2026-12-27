//! The images a level's HUD may draw, for [`crate::renderer::Renderer::prewarm_hud`]: retail
//! registers them behind the loading screen (`CG_RegisterGraphics`, cgame 0x30020da0, and
//! `CG_RegisterWeapon`, 0x30034cf0). An install that lacks one skips it.

use std::collections::BTreeSet;

use vcod_common::net::protocol::{Cod1Wire, CsLayout, CsRange};
use vcod_common::weapon::WeaponDef;

use super::hudelem::clock_needle;
use super::player::{HINTS_V1, objective_images};
use super::{Hud, killfeed, scoreboard, uo};

/// What 1.1's, 1.5's and UO's HUDs draw under names of their own.
const GRAPHICS: [&str; 32] = [
    "white",
    "black",
    "gfx/2d/net.tga",
    "hudNoWeaponIcon",
    "hudColorBar",
    "hudHitDirection",
    "hudSoftLine",
    "hudSoftLineH",
    "hudStanceProne",
    "hudStanceCrouch",
    "hudStanceStand",
    "hudStanceSprint",
    "hudStanceFlash",
    "hudFatigueProne",
    "hudFatigueCrouch",
    "hudFatigueStand",
    "hudFatigueSprint",
    "gfx/hud/hud@health_back.tga",
    "gfx/hud/hud@health.tga",
    "gfx/hud/hud@health_bar.tga",
    "gfx/hud/hud@health_cross.tga",
    "gfx/hud/hud@weaponnameback.tga",
    "gfx/hud/hud@ammocounterback.tga",
    "gfx/hud/hud@compassback.tga",
    "gfx/hud/hud@compasshighlight.tga",
    "gfx/hud/hud@compassface.tga",
    "gfx/hud/hud@compass_arrow.tga",
    "gfx/hud/hud@objective_friendly.tga",
    "gfx/hud/hud@objective_friendly_chat.tga",
    "gfx/hud/hud@objective_jeep.dds",
    "gfx/hud/hud@objective_flak_88.dds",
    "gfx/hud/hud@objective_tank.tga",
];

/// The strings of the blocks a script's `precacheShader`, `precacheStatusIcon` and, where the HUD
/// draws them, `precacheHeadIcon` fill.
pub fn announced<'a>(
    configstrings: &'a [String],
    layout: &'a CsLayout,
    ranges: &'a [CsRange],
) -> impl Iterator<Item = &'a String> {
    ranges
        .iter()
        .map(|&r| layout.bounds(r))
        .flat_map(|(first, last)| configstrings.iter().take(last + 1).skip(first))
        .filter(|s| !s.is_empty())
}

impl Hud {
    /// `cvar` reads a client cvar, the server's mirrored ones in it.
    pub fn level_images(
        &self,
        p: &Cod1Wire,
        configstrings: &[String],
        weapons: &[Option<WeaponDef>],
        cvar: &dyn Fn(&str) -> Option<String>,
    ) -> BTreeSet<String> {
        let hints = if p.is_uo() { &uo::HINTS } else { &HINTS_V1 };
        let mut out: BTreeSet<String> = GRAPHICS
            .into_iter()
            .chain(hints.named.iter().copied())
            .chain(killfeed::mod_icons(p.is_uo()))
            .chain(scoreboard::SCROLL_IMAGES.into_iter().flatten())
            .map(str::to_string)
            .collect();
        if p.is_uo() {
            out.extend(uo::seat_images().map(str::to_string));
        }
        out.extend(self.fonts.pages().map(|p| p.to_string()));
        out.extend(self.hud_menu.images().cloned());
        out.extend(scoreboard::BANNERS.into_iter().filter_map(cvar));
        for def in weapons.iter().flatten() {
            let reticle = [
                &def.reticle_center,
                &def.reticle_side,
                &def.ads_overlay_shader,
            ];
            let reticle = reticle.into_iter().flatten();
            out.extend(super::weapon_icons(def).chain(reticle).cloned());
        }
        for name in announced(
            configstrings,
            &p.cs,
            &[CsRange::Shader, CsRange::StatusIcon],
        ) {
            out.extend(objective_images(name));
            out.insert(clock_needle(name));
            out.insert(name.clone());
        }
        out
    }
}
