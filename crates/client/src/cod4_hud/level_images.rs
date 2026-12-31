//! The images a level's HUD may draw, for [`crate::renderer::Renderer::prewarm_hud`]: retail holds
//! them with the zones, before the first frame.

use std::collections::BTreeSet;

use vcod_cod4::menuexp;
use vcod_cod4::scriptmenu::LayoutItem;

use super::weapon_info::{CLIP_MATERIALS, NVG_ICON, PARABOLIC_ICON, VOICE_OFF, VOICE_ON};
use super::*;
use crate::hud::cod2elem::NEEDLE;
use crate::hud::{killfeed, scoreboard};

/// The menus the HUD draws off the zones.
const MENUS: [&str; 8] = [
    h::KILLCAM_MENU,
    LOW_HEALTH_MENU,
    h::COMPASS_MENU,
    h::WEAPON_INFO_MENU,
    DPAD_MENU,
    TALKERS_MENU,
    menus::SCOREBOARD_MENU,
    fullmap::FULLSCREEN_MENU,
];

/// What the HUD draws under names of its own.
const MATERIALS: [&str; 28] = [
    "white",
    "compass_radarline",
    "compassping_friendly_mp",
    "compassping_friendlyyelling_mp",
    "compassping_friendlyfiring_mp",
    "compassping_enemy",
    "compassping_enemyfiring",
    "compass_objpoint_helicopter_busy",
    "compass_objpoint_helicopter_friendly",
    "compass_objpoint_airstrike_busy",
    "compass_objpoint_airstrike_friendly",
    "objective_friendly_chat",
    "hint_mantle",
    "stance_stand",
    "stance_crouch",
    "stance_prone",
    "decode_characters",
    "net_disconnect",
    "hudcolorbar",
    NVG_ICON,
    PARABOLIC_ICON,
    VOICE_ON,
    VOICE_OFF,
    crate::cod4_damage::HIT_DIRECTION,
    crate::cod4_waypoints::POINTER,
    world::NIGHT_VISION_OVERLAY,
    crate::hud::grenades::ICON,
    grenades::THROWBACK_ICON,
];

impl Cod4Hud {
    /// The materials the level's sprites in the scene may take. Empty before the zones load.
    pub(crate) fn scene_materials(&self, s: &Cod4Session) -> BTreeSet<String> {
        let Some(l) = &self.loaded else {
            return BTreeSet::new();
        };
        let named = (h::CS_MATERIALS..=h::CS_HEAD_ICONS + 15).map(|i| s.configstring(i));
        let signs = crate::cod2_world_hud::SIGNS.into_iter().map(str::to_string);
        named.chain(signs).filter(|m| l.in_scene(m)).collect()
    }

    /// Empty before the zones load. A menu item's material expression reads as it stands now.
    pub(crate) fn level_images(&self, s: &Cod4Session, shell: &Shell) -> BTreeSet<String> {
        let (Some(l), Some(gs)) = (&self.loaded, s.gamestate()) else {
            return BTreeSet::new();
        };
        let mut materials: BTreeSet<&str> = MATERIALS
            .into_iter()
            .chain([crate::hud::grenades::POINTER])
            .chain(hints::HINT_MATERIALS)
            .chain(CLIP_MATERIALS)
            .chain(killfeed::iw_mod_icons(true))
            .chain(scoreboard::SCROLL_IMAGES.into_iter().flatten())
            .collect();
        let menus: Vec<&LayoutItem> = MENUS
            .into_iter()
            .chain(menus::BAR_MENUS)
            .chain(menus::HINT_MENUS)
            .filter_map(|m| l.layout(m))
            .flat_map(|layout| &layout.items)
            .collect();
        materials.extend(menus.iter().filter_map(|i| i.background.as_deref()));
        materials.extend(l.rank_icons.values().map(String::as_str));
        let weapons = crate::play::cod4::weapon_list(gs);
        for name in weapons.iter() {
            materials.extend(l.kill_icons.get(name).map(|k| k.material.as_str()));
            let Some(w) = l.weapon_hud.get(name) else {
                continue;
            };
            let r = &w.reticle;
            let icons = [
                &w.hud_icon,
                &w.ammo_counter_icon,
                &w.dpad_icon,
                &r.center,
                &r.side,
                &r.overlay,
                &r.overlay_low_res,
            ];
            materials.extend(icons.into_iter().filter_map(|m| m.as_deref()));
        }
        let env = self.env(s, 0, shell);
        let named: Vec<String> = (h::CS_MATERIALS..=h::CS_HEAD_ICONS + 15)
            .chain(fullmap::CS_LOC_SEL_MTLS..fullmap::CS_LOC_SEL_MTLS + 3)
            .map(|i| s.configstring(i))
            .chain(self.minimap(s).map(|(material, _)| material))
            .chain(
                (0..4)
                    .map(crate::cod4_scoreboard::team_suffix)
                    .filter_map(|t| self.server_dvar(s, &format!("g_TeamIcon_{t}"))),
            )
            .chain(
                menus
                    .iter()
                    .map(|i| menuexp::string(&i.exps.material, &env)),
            )
            .collect();
        materials.extend(named.iter().map(String::as_str));
        let needles: Vec<String> = named.iter().map(|m| format!("{m}{NEEDLE}")).collect();
        materials.extend(needles.iter().map(String::as_str));
        let images = materials
            .iter()
            .filter_map(|m| image_of(l, &menus::material_name(l, m)))
            .map(|i| crate::hud::split_blend(&i).1.to_string());
        let pages = l.fonts.pages().map(|p| p.to_string());
        images.chain(pages).collect()
    }
}
