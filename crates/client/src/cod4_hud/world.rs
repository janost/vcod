//! The quads over the world view.

use vcod_cod4::hud::{self as h, HudElem};

use super::assets::Loaded;
use super::compass::ENTITYNUM_NONE;
use super::weapon_info::{LOW_HEALTH_MENU, OD_LOW_HEALTH};
use super::{Cod4Hud, PM_SPECTATOR, image_of, in_killcam, quad};
use crate::cod2_world_hud::{CONSTANT_SCALE, Signs, Size, WorldView};
use crate::console::shell::Shell;
use crate::fx::sim::FxQuad;
use crate::hud::HudQuad;
use crate::hud::cod2elem::ScreenPlacement;
use crate::hud::hudelem::{fade, lerp, tween};
use crate::play::cod4::{Cod4Session, ET_PLAYER, client_name, client_team, ent_u32};

/// `cgMedia`'s night vision overlay (registered at `iw3mp.exe` 0x43fdb5).
pub(super) const NIGHT_VISION_OVERLAY: &str = "nightvision_overlay_goggles";

impl Cod4Hud {
    /// 0 before the zones load or for no weapon.
    pub(crate) fn enemy_crosshair_range(&self, s: &Cod4Session, weapon: u32) -> f32 {
        let (Some(Some(l)), Some(gs)) = (&self.loaded, s.gamestate()) else {
            return 0.0;
        };
        let list = crate::play::cod4::weapon_list(gs);
        (weapon as usize)
            .checked_sub(1)
            .and_then(|i| list.get(i))
            .and_then(|n| l.weapon_hud.get(n))
            .map_or(0.0, |d| d.reticle.enemy_range)
    }

    /// Off the drawn playerstate `ps` (cod4-hud.md 17); `tan` holds the fov's half tangents (x, y).
    /// A gunner's comes off the turret he is locked to.
    pub(crate) fn crosshair(
        &self,
        s: &Cod4Session,
        ps: &crate::cod4_viewmodel::ViewPs,
        tan: [f32; 2],
        size: (f32, f32),
        now: i32,
        shell: &Shell,
    ) -> Vec<HudQuad> {
        let Some(Some(l)) = &self.loaded else {
            return Vec::new();
        };
        if ps.pm_type >= PM_SPECTATOR {
            return Vec::new();
        }
        let Some(gs) = s.gamestate() else {
            return Vec::new();
        };
        let list = crate::play::cod4::weapon_list(gs);
        let def_of = |w: u32| {
            (w as usize)
                .checked_sub(1)
                .and_then(|i| list.get(i))
                .and_then(|n| l.weapon_hud.get(n))
        };
        // `CG_PlayerTurretWeaponIdx`: the locked turret entity's weapon.
        let turret = s
            .client()
            .snapshots
            .last()
            .filter(|_| ps.viewlocked != 0 && ps.viewlocked_ent != ENTITYNUM_NONE)
            .and_then(|snap| {
                let e = snap
                    .entities
                    .iter()
                    .find(|e| e.number() == ps.viewlocked_ent)?;
                def_of(crate::play::cod4::ent_u32(e, "weapon"))
            });
        static NO_WEAPON: std::sync::OnceLock<vcod_cod4::hud::WeaponHud> =
            std::sync::OnceLock::new();
        let Some(def) = def_of(ps.view_weapon())
            .or_else(|| turret.map(|_| NO_WEAPON.get_or_init(Default::default)))
        else {
            return Vec::new();
        };
        let rgb = |n: &str| self.team_rgb(s, n);
        let view = crate::cod4_crosshair::View {
            ps,
            def,
            tan_half_fov_y: tan[1],
            tan_half_fov_x: tan[0],
            turret,
            to_ads: ps.pm_flags & crate::cod4_viewmodel::PMF_SIGHT != 0,
            team_rgb: [rgb("g_TeamColor_MyTeam"), rgb("g_TeamColor_EnemyTeam")],
        };
        let sp = ScreenPlacement::cod4(size.0, size.1);
        let mut dv = crate::cod4_crosshair::Dvars::read(shell);
        // A sight's overlay stays (cod4-hud.md 2.1 and 17).
        let shown = !self.hidden(s) && !self.flashed_and_scoped(s, now).0;
        dv.draw &= shown;
        dv.draw_turret &= shown;
        crate::cod4_crosshair::quads(&view, &dv, &sp, &|m| image_of(l, m))
    }

    /// A `g_TeamColor_*` server dvar's colour, white where unset.
    pub(crate) fn team_rgb(&self, s: &Cod4Session, name: &str) -> [f32; 3] {
        let v = self.server_dvar(s, name).unwrap_or_default();
        let mut c = v.split_whitespace().map(|x| {
            x.parse::<f32>()
                .ok()
                .filter(|c| c.is_finite())
                .unwrap_or(1.0)
        });
        [0; 3].map(|_| c.next().unwrap_or(1.0))
    }

    /// cod4-hud.md 17.1: his colour is relative to us (`CG_RelativeTeamColor`), his rank's icon and
    /// level off `mp/rankIconTable.csv` and `mp/rankTable.csv`.
    pub(crate) fn overhead_names(
        &self,
        s: &Cod4Session,
        names: &[crate::cod4_names::Name],
        eye: &crate::cod4_waypoints::Eye,
        dv: &crate::cod4_names::Dvars,
    ) -> Vec<HudQuad> {
        use crate::cod4_names::{Look, Relation, quads};
        use crate::play::cod4::{client_team, client_u32};
        let mut out = Vec::new();
        let (Some(Some(l)), Some(snap), false) =
            (&self.loaded, s.client().snapshots.last(), self.hidden(s))
        else {
            return out;
        };
        let sp = ScreenPlacement::cod4(eye.size[0], eye.size[1]);
        let font = l.fonts.pick(dv.font, 1.0, &sp);
        let client = |n: u32| snap.clients.iter().find(|c| c.0[0] == n);
        let me = s.gamestate().map_or(u32::MAX, |g| g.client_num as u32);
        let mine = client(me).map_or(0, client_team);
        for n in names {
            let Some(c) = client(n.client) else {
                continue;
            };
            let text = client_name(c);
            let rank = client_u32(c, "rank") as i32;
            let prestige = client_u32(c, "prestige") as i32;
            let look = Look {
                font,
                text: &text,
                rgb: self.team_rgb(s, Relation::of(n.client, client_team(c), me, mine).dvar()),
                rank_icon: l
                    .rank_icons
                    .get(&(rank, prestige))
                    .filter(|m| !m.is_empty())
                    .and_then(|m| image_of(l, m)),
                rank_level: l.rank_levels.get(&rank).cloned(),
            };
            quads(n, &look, eye, dv, &mut out);
        }
        out
    }

    /// `CG_DrawNightVisionOverlay` (`iw3mp.exe` 0x4303a0, cod4-hud.md 25): not in the spectator or
    /// intermission arm of the 2D draw.
    pub(crate) fn night_vision_overlay(
        &self,
        ps: &crate::cod4_viewmodel::ViewPs,
        size: (f32, f32),
        disable_effects: bool,
    ) -> Option<HudQuad> {
        let Some(Some(l)) = &self.loaded else {
            return None;
        };
        if matches!(ps.pm_type, PM_SPECTATOR | h::PM_INTERMISSION)
            || !crate::cod4_look::night_vision(ps.weap_flags, disable_effects)
        {
            return None;
        }
        let tex = image_of(l, NIGHT_VISION_OVERLAY)?;
        let sp = ScreenPlacement::cod4(size.0, size.1);
        // 640 by 480 at `HORIZONTAL_ALIGN_FULLSCREEN`, `VERTICAL_ALIGN_FULLSCREEN`.
        let (x, w) = sp.axis(0, 0.0, 640.0, 4);
        let (y, h) = sp.axis(1, 0.0, 480.0, 4);
        Some(quad(x, y, w, h, [1.0; 4], tex, false))
    }

    /// `CG_DrawPlayerLowHealthOverlay` (0x442e70), owner draw 112, at the pulse's alpha.
    pub(super) fn draw_low_health(
        &self,
        l: &Loaded,
        sp: &ScreenPlacement,
        now: i32,
        out: &mut Vec<HudQuad>,
    ) {
        let alpha = self.damage.overlay_alpha(now);
        let Some(layout) = l
            .script_menus
            .get(LOW_HEALTH_MENU)
            .and_then(|m| m.layout.as_ref())
            .filter(|_| alpha != 0.0)
        else {
            return;
        };
        for it in layout
            .items
            .iter()
            .filter(|it| it.owner_draw == OD_LOW_HEALTH)
        {
            let Some(tex) = it.background.as_deref().and_then(|m| image_of(l, m)) else {
                continue;
            };
            let [x, y, w, h] = it.rect;
            let (rx, rw) = sp.axis(0, x, w, it.align[0]);
            let (ry, rh) = sp.axis(1, y, h, it.align[1]);
            let mut rgba = it.fore_color;
            rgba[3] = alpha;
            out.push(quad(rx, ry, rw, rh, rgba, tex, false));
        }
    }

    /// What the live gate reads.
    #[cfg(test)]
    pub(crate) fn low_health_alpha(&self, now: i32) -> f32 {
        self.damage.overlay_alpha(now)
    }

    /// The last hit's damage kick (cod4-client-view.md 14).
    pub(crate) fn damage_kick(&self) -> vcod_cod4::pmove::aim::DamageKick {
        self.damage.kick()
    }

    /// The hit direction slots, what the live gate reads.
    #[cfg(test)]
    pub(crate) fn damage_slots(&self) -> [crate::cod4_damage::Icon; 8] {
        *self.damage.icons()
    }

    /// The view last drawn: under a flashbang's shock (0x53d080), under its weapon's sight overlay
    /// (0x53d0d0).
    pub(super) fn flashed_and_scoped(&self, s: &Cod4Session, now: i32) -> (bool, bool) {
        let scoped = s.drawn_view.is_some_and(|ps| {
            let held = |l: &Loaded| {
                let list = crate::play::cod4::weapon_list(s.gamestate()?);
                let i = (ps.view_weapon() as usize).checked_sub(1)?;
                let def = l.weapon_hud.get(list.get(i)?)?;
                Some(crate::cod4_crosshair::overlay_up(&ps, def))
            };
            let l = self.loaded.as_ref().and_then(|l| l.as_ref());
            l.and_then(|l| held(l)) == Some(true)
        });
        let (parms, start, duration) = crate::play::cod4_shock::of_session(s);
        let flashed = crate::play::cod4_shock::flashbanged(parms.as_ref(), start, duration, now);
        (flashed, scoped)
    }

    /// None under a sight's overlay or a flashbang's shock.
    pub(crate) fn damage_icons(
        &self,
        s: &Cod4Session,
        size: (f32, f32),
        now: i32,
        yaw: f32,
    ) -> Vec<HudQuad> {
        let (Some(Some(l)), false) = (&self.loaded, self.hidden(s)) else {
            return Vec::new();
        };
        let Some(tex) = image_of(l, crate::cod4_damage::HIT_DIRECTION) else {
            return Vec::new();
        };
        let (flashed, scoped) = self.flashed_and_scoped(s, now);
        let sp = ScreenPlacement::cod4(size.0, size.1);
        self.damage
            .icon_quads(&sp, now, yaw, scoped || flashed, &tex)
    }

    /// `CG_AddDrawSurfsFor3dHudElems` (each one `iw3mp.exe` 0x43a190..0x43a2b4, cod4-hud.md 16):
    /// the waypoints without an offscreen material. A sprite's world radius is its height, or with
    /// a `value` above 0 that height times 0.0043 of the screen.
    pub(crate) fn waypoints(&self, s: &Cod4Session, view: &WorldView, now: i32) -> Vec<FxQuad> {
        let mut out = Vec::new();
        let (Some(Some(l)), false) = (&self.loaded, self.hidden(s)) else {
            return out;
        };
        let Some(snap) = s.client().snapshots.last() else {
            return out;
        };
        let mut elems: Vec<HudElem> = h::hud_elems(&snap.ps)
            .into_iter()
            .filter(|e| e.kind == h::kind::WAYPOINT && e.offscreen_material == 0)
            .collect();
        elems.sort_by(|a, b| a.sort.total_cmp(&b.sort));
        for e in &elems {
            let t = tween(e.fade_start_time, e.fade_time, now);
            let rgba = fade(e.from_color, e.color, t);
            if rgba[3] <= 0.0 || e.material == 0 {
                continue;
            }
            let name = self.configstring(s, h::CS_MATERIALS + e.material as u16);
            if !l.in_scene(&name) {
                continue;
            }
            let t = tween(e.scale_start_time, e.scale_time, now);
            let [height] = lerp([e.from_height as f32], [e.height as f32], t);
            if height == 0.0 {
                continue;
            }
            let size = if e.value > 0.0 {
                Size::Constant(height * CONSTANT_SCALE)
            } else {
                Size::World {
                    radius: height,
                    min: 0.0,
                }
            };
            out.extend(view.scene_sprite(glam::Vec3::new(e.x, e.y, e.z), size, rgba, &name));
        }
        out
    }

    /// The players' signs the newest snapshot asks for (`iw3mp.exe` 0x444c10, cod4-hud.md 17.2);
    /// `head` and `origin` place a player entity.
    pub(crate) fn signs(
        s: &Cod4Session,
        third_person: bool,
        head: &dyn Fn(u32) -> Option<glam::Vec3>,
        origin: &dyn Fn(u32) -> glam::Vec3,
    ) -> Vec<Signs> {
        let Some(snap) = s.client().snapshots.last() else {
            return Vec::new();
        };
        let team = |n: u32| snap.clients.iter().find(|c| c.0[0] == n).map(client_team);
        let viewed = snap.ps.word(vcod_cod4::ps_word!("clientNum"));
        let Some(viewer) = team(viewed) else {
            return Vec::new();
        };
        let following = snap.ps.word(vcod_cod4::ps_word!("otherFlags")) & 6 != 0;
        snap.entities
            .iter()
            .filter(|e| e.etype() == ET_PLAYER)
            .filter(|e| !following || e.number() != viewed || third_person)
            .filter_map(|e| {
                Some(Signs {
                    head: head(e.number()),
                    origin: origin(e.number()),
                    icon: ent_u32(e, "iHeadIcon") as i32,
                    icon_team: ent_u32(e, "iHeadIconTeam") as i32,
                    eflags: ent_u32(e, "lerp.eFlags") as i32,
                    team: team(ent_u32(e, "clientNum"))?,
                    viewer,
                    you: in_killcam(snap) && Some(e.number()) == s.own_client(),
                })
            })
            .collect()
    }

    /// `HUD_drawHud` 0 hides none of them.
    pub(crate) fn draw_signs(
        &self,
        s: &Cod4Session,
        signs: &[Signs],
        view: &WorldView,
    ) -> Vec<FxQuad> {
        let mut out = Vec::new();
        if let Some(Some(l)) = &self.loaded {
            let icon = |n: i32| self.configstring(s, h::CS_HEAD_ICONS + n as u16);
            let mut put = |at: glam::Vec3, size: Size, m: &str| {
                if l.in_scene(m) {
                    out.extend(view.scene_sprite(at, size, [1.0; 4], m));
                }
            };
            for p in signs {
                p.draw(&icon, &mut put);
            }
        }
        out
    }

    /// The waypoints with an offscreen material, in the 2D pass (`iw3mp.exe` 0x439a40, cod4-hud.md
    /// 16.3), each at its target entity when the snapshot has it (a player raised by his stance);
    /// none for our own entity.
    pub(crate) fn offscreen_waypoints(
        &self,
        s: &Cod4Session,
        eye: &crate::cod4_waypoints::Eye,
        now: i32,
    ) -> Vec<HudQuad> {
        use crate::cod4_waypoints::{POINTER, dvar::PLAYER_OFFSET};
        let mut out = Vec::new();
        let (Some(Some(l)), Some(snap)) = (&self.loaded, s.client().snapshots.last()) else {
            return out;
        };
        let own = snap.ps.word(vcod_cod4::ps_word!("clientNum"));
        let pointer = image_of(l, POINTER);
        // The foreground pass outlives a hidden HUD, but for a spectator.
        let spectator = snap.ps.word(vcod_cod4::ps_word!("pm_type")) == PM_SPECTATOR;
        let shown = !self.hidden(s);
        let drawn = |e: &HudElem| shown || (e.flags & h::HE_FLAG_FOREGROUND != 0 && !spectator);
        let mut elems: Vec<HudElem> = h::hud_elems(&snap.ps)
            .into_iter()
            .filter(|e| e.kind == h::kind::WAYPOINT && e.offscreen_material != 0 && drawn(e))
            .collect();
        elems.sort_by(|a, b| a.sort.total_cmp(&b.sort));
        for e in &elems {
            let t = tween(e.fade_start_time, e.fade_time, now);
            let rgba = fade(e.from_color, e.color, t);
            if rgba[3] <= 0.0 {
                continue;
            }
            let name = self.configstring(s, h::CS_MATERIALS + e.offscreen_material as u16);
            let Some(tex) = image_of(l, &name) else {
                continue;
            };
            let at = if e.target_ent as u32 == ENTITYNUM_NONE {
                glam::Vec3::new(e.x, e.y, e.z)
            } else if e.target_ent as u32 == own {
                continue;
            } else {
                let Some(t) = snap
                    .entities
                    .iter()
                    .find(|x| x.number() == e.target_ent as u32)
                else {
                    continue;
                };
                let mut at = crate::play::cod4::origin_of(t);
                if t.etype() == crate::play::cod4::ET_PLAYER {
                    let f = crate::play::cod4::ent_u32(t, "lerp.eFlags");
                    at.z += match f {
                        f if f & 8 != 0 => PLAYER_OFFSET[0],
                        f if f & 4 != 0 => PLAYER_OFFSET[1],
                        _ => PLAYER_OFFSET[2],
                    };
                }
                at
            };
            crate::cod4_waypoints::quads(eye, at, rgba, &tex, pointer.as_deref(), &mut out);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `weapFlags` 0x40.
    #[test]
    fn the_goggles_overlay_covers_the_window_while_worn() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let path =
            vcod_common::manifest_path!("/../cod4/tests/fixtures/net/play-1.7-nvg-wearer.txt");
        let mut s = Cod4Session::open_capture(&std::fs::read_to_string(path).unwrap()).unwrap();
        let mut hud = Cod4Hud::default();
        hud.load(install.home(), "mp_crash");
        let tex = hud
            .texture_of(NIGHT_VISION_OVERLAY)
            .expect("the overlay's image");
        let size = (1280.0, 720.0);
        let (mut worn, mut bare) = (0, 0);
        let mut ms = 0.0;
        while !s.finished() {
            ms += 1000.0 / 60.0;
            s.step(ms).unwrap();
            let Some(scene) = s.scene() else { continue };
            let ps = scene.view;
            let q = hud.night_vision_overlay(&ps, size, false);
            if ps.weap_flags & 0x40 == 0 {
                assert!(q.is_none());
                bare += 1;
                continue;
            }
            let q = q.expect("worn: the overlay draws");
            assert_eq!(&*q.texture, tex);
            assert_eq!(q.rgba, [1.0; 4]);
            assert_eq!(
                q.verts,
                [[0.0, 0.0], [1280.0, 0.0], [1280.0, 720.0], [0.0, 720.0]]
            );
            let spectator = crate::cod4_viewmodel::ViewPs {
                pm_type: PM_SPECTATOR,
                ..ps
            };
            assert!(hud.night_vision_overlay(&spectator, size, false).is_none());
            // `nightVisionDisableEffects` 1 turns the test off.
            assert!(hud.night_vision_overlay(&ps, size, true).is_none());
            worn += 1;
        }
        assert!(worn > 0 && bare > 0, "{worn} worn, {bare} bare frames");
    }
}
