//! The compass and radar: the minimap, the sweep, the ticker, objective
//! marks and the players' and vehicles' icons.

use vcod_cod4::es_word;
use vcod_cod4::hud as h;
use vcod_cod4::net::delta;
use vcod_cod4::net::events::Event;
use vcod_cod4::net::parse::Snapshot;
use vcod_cod4::ps_word;
use vcod_cod4::scriptmenu::Layout;

use super::assets::Loaded;
use super::env::HudEnv;
use super::ticker::{draw_tape_marks, draw_ticker};
use super::{
    Cod4Hud, EF_COMPASS_PING, EF_PING, EF_TURRET_ACTIVE, ET_HELICOPTER, ET_PLANE, image_of, quad,
};
use crate::cod4_radar::{COMPASS_RANGE, MapAxes, SWEEP_HALF};
use crate::hud::HudQuad;
use crate::hud::cod2elem::{ScreenPlacement, placed};
use crate::play::cod4::{Cod4Session, ET_GENERAL, ET_PLAYER, Fired, client_team};

/// `compass_old`'s owner draws (cod4-hud.md 15.7).
mod od {
    pub const TICKER_OBJECTIVES: i32 = 145;
    pub const TICKER: i32 = 146;
    pub const PLAYER: i32 = 150;
    pub const BACK: i32 = 151;
    pub const POINTERS: i32 = 152;
    pub const HELICOPTERS: i32 = 155;
    pub const PLANES: i32 = 156;
    pub const FRIENDLIES: i32 = 158;
    pub const MAP: i32 = 159;
    pub const ENEMIES: i32 = 170;
}

impl Cod4Hud {
    /// One frame of the compass's radar at `now` (cod4-hud.md 15).
    pub(super) fn step_radar(&mut self, s: &Cod4Session, fired: &[Fired], now: i32) {
        use crate::cod4_radar::{Body, Frame, Info, Vehicle};
        let Some(snap) = s.client().snapshots.last() else {
            return;
        };
        // Every helicopter and plane in the snapshot (cod4-hud.md 15.7).
        for e in snap
            .entities
            .iter()
            .filter(|e| matches!(e.etype(), ET_HELICOPTER | ET_PLANE))
        {
            let o = crate::play::cod4::position_at(e, now);
            let tao = e.0[es_word!(ET_HELICOPTER, "lerp.u.vehicle.teamAndOwnerIndex")];
            self.vehicles.seen(
                now,
                Vehicle {
                    entity: e.number(),
                    etype: e.etype(),
                    last_update: now,
                    pos: [o.x, o.y],
                    yaw: crate::play::cod4::yaw_at(e, now),
                    team: tao & 3,
                    owner: tao >> 2,
                },
            );
        }
        let shots = self.shots(snap, fired);
        let mut infos = [Info::default(); 64];
        for c in &snap.clients {
            if let Some(i) = infos.get_mut(c.0[0] as usize) {
                *i = Info {
                    valid: true,
                    team: client_team(c) as u32,
                    perks: c.0[const { delta::cs_word("perks") }],
                };
            }
        }
        let bodies: Vec<Body> = snap
            .entities
            .iter()
            .filter(|e| e.etype() == crate::play::cod4::ET_PLAYER)
            .map(|e| {
                let o = crate::play::cod4::origin_of(e);
                let client = e.0[es_word!(ET_PLAYER, "clientNum")];
                let eflags = e.0[es_word!(ET_GENERAL, "lerp.eFlags")];
                Body {
                    client: client as usize,
                    pos: [o.x, o.y],
                    turret: eflags & EF_TURRET_ACTIVE != 0,
                    yaw: crate::play::cod4::ent_f32(e, es_word!(ET_GENERAL, "lerp.apos.trBase[1]")),
                    pinged: eflags & EF_PING != 0,
                    talking: s.is_talking(client),
                }
            })
            .collect();
        let ps = &snap.ps;
        let map = self.minimap(s).map(|(_, m)| m);
        self.radar.step(&Frame {
            time: now,
            radar: ps.word(ps_word!("radarEnabled")) != 0,
            map,
            me: ps.word(ps_word!("clientNum")) as usize,
            infos: &infos,
            bodies: &bodies,
            compass_info: ps.word(ps_word!("iCompassPlayerInfo")),
            compass_pinged: ps.word(ps_word!("eFlags")) & EF_COMPASS_PING != 0,
            view: ps_word!(2 "origin").map(|w| ps.word_f32(w)),
            shots: &shots,
        });
    }

    /// The fire sound's length the audio gave a shot from `client` this frame.
    pub(crate) fn hold_shot(&mut self, client: usize, ms: i32) {
        self.radar.hold_shot(client, ms);
    }

    /// The shots the compass hears (cod4-hud.md 15.7), a turret's at the turret, its gunner the
    /// event's parm. A player's shot holds 0 ms here; the audio then hands the fire sound's length
    /// to [`Self::hold_shot`].
    fn shots(&self, snap: &Snapshot, fired: &[Fired]) -> Vec<crate::cod4_radar::Shot> {
        let mut out = Vec::new();
        let Some(l) = &self.loaded else {
            return out;
        };
        let me = snap.ps.word(ps_word!("clientNum"));
        let player = |n: u32| {
            snap.entities
                .iter()
                .find(|e| e.number() == n && e.etype() == ET_PLAYER)
        };
        for f in fired {
            let Some(n) = f.entity else { continue };
            match f.event {
                Event::FireWeapon | Event::FireWeaponLastshot => {
                    let Some(e) = f.state.as_ref().filter(|e| e.etype() == ET_PLAYER) else {
                        continue;
                    };
                    let client = e.0[es_word!(ET_PLAYER, "clientNum")];
                    let def = l.weapon(&self.weapons, f.weapon);
                    if client == me || def.is_none_or(|d| d.silenced || d.def.weap_type == 1) {
                        continue;
                    }
                    out.push(crate::cod4_radar::Shot {
                        client: client as usize,
                        pos: [f.origin.x, f.origin.y],
                        hold_ms: 0,
                    });
                }
                Event::FireWeaponMg42 => {
                    let Some(gunner) = player(f.parm) else {
                        continue;
                    };
                    if snap.ps.word(ps_word!("viewlocked_entNum")) == n {
                        continue;
                    }
                    out.push(crate::cod4_radar::Shot {
                        client: gunner.0[es_word!(ET_PLAYER, "clientNum")] as usize,
                        pos: [f.origin.x, f.origin.y],
                        hold_ms: 50,
                    });
                }
                _ => {}
            }
        }
        out
    }
}

impl Cod4Hud {
    /// configstring 822, the north yaw in degrees (0 when unset).
    pub(super) fn north_yaw(&self, s: &Cod4Session) -> f32 {
        vcod_common::text::cvar_float(&s.configstring(h::CS_NORTH_YAW))
    }

    /// Configstring 823, `compass_map_<map> x0 y0 x1 y1` (cod4-hud.md 6). A corner that does not
    /// parse reads 0; `None` while the string is empty.
    pub(crate) fn minimap(&self, s: &Cod4Session) -> Option<(String, MapAxes)> {
        let cs = s.configstring(h::CS_MINIMAP);
        let mut words =
            vcod_common::text::cmd_tokenize(vcod_common::game::Game::Cod4, &cs).into_iter();
        let material = words.next()?;
        let mut n = [0.0f32; 4];
        for (slot, w) in n.iter_mut().zip(words) {
            *slot = w.parse().unwrap_or(0.0);
        }
        let map = MapAxes::new(self.north_yaw(s), [n[0], n[1]], [n[2], n[3]]);
        Some((material, map))
    }

    /// cod4-hud.md 10, 22: the icon is configstring 2002 + `icon`, the place its entity's, else its
    /// own origin.
    pub(super) fn objective_marks(&self, s: &Cod4Session, snap: &Snapshot) -> Vec<ObjectiveMark> {
        macro_rules! word {
            ($o:ident $name:literal) => {
                $o.words[const { delta::word_named(&vcod_cod4::net::fields::OBJECTIVE, $name) }]
            };
        }
        snap.ps
            .objectives
            .iter()
            .filter(|o| o.state == OBJST_ACTIVE || o.state == OBJST_CURRENT)
            .map(|o| {
                let ent = word!(o "entNum");
                let entity = (ent != ENTITYNUM_NONE)
                    .then(|| snap.entities.iter().find(|e| e.number() == ent))
                    .flatten();
                let axis = [
                    word!(o "origin[0]"),
                    word!(o "origin[1]"),
                    word!(o "origin[2]"),
                ];
                let at = match entity {
                    Some(e) => crate::play::cod4::origin_of(e),
                    // on the player himself, whose entity no snapshot carries
                    None if ent == snap.ps.word(ps_word!("clientNum")) => [
                        ps_word!("origin[0]"),
                        ps_word!("origin[1]"),
                        ps_word!("origin[2]"),
                    ]
                    .map(|k| f32::from_bits(snap.ps.word(k)))
                    .into(),
                    None => axis.map(f32::from_bits).into(),
                };
                ObjectiveMark {
                    material: s.configstring(h::CS_MATERIALS + word!(o "icon") as u16),
                    at,
                    current: o.state == OBJST_CURRENT,
                }
            })
            .collect()
    }

    /// `compass_old` (cod4-hud.md 6, 15.7), item by item off their owner draws.
    pub(super) fn draw_compass(
        &self,
        l: &Loaded,
        s: &Cod4Session,
        (menu, env): (&Layout, &HudEnv),
        (eye, yaw): (glam::Vec3, f32),
        now: i32,
        sp: &ScreenPlacement,
        out: &mut Vec<HudQuad>,
    ) {
        for it in menu.items.iter().filter(|it| it.visible(env)) {
            let rect = menu.item_rect(it, env);
            let to_screen = |r| placed(sp, (r, it.align));
            let tex = it.background.as_deref().and_then(|m| image_of(l, m));
            match it.owner_draw {
                od::BACK => {
                    if let Some(tex) = tex {
                        let [x, y, w, h] = to_screen(rect);
                        let [r, g, b, _] = it.fore_color;
                        out.push(quad(x, y, w, h, [r, g, b, 1.0], tex, false));
                    }
                }
                od::TICKER | od::TICKER_OBJECTIVES => {
                    if let Some(tex) = tex {
                        let turn = self.north_yaw(s) - yaw;
                        draw_ticker(to_screen(rect), turn, it.fore_color, tex, out);
                    }
                    if it.owner_draw == od::TICKER_OBJECTIVES
                        && let Some(snap) = s.client().snapshots.last()
                    {
                        let marks = self.objective_marks(s, snap);
                        draw_tape_marks(l, &marks, it, rect, (eye, yaw), sp, out);
                    }
                }
                od::MAP => {
                    let Some((material, map)) = self.minimap(s) else {
                        continue;
                    };
                    let at = to_screen(rect);
                    let over_map = |uvs, texture: String| HudQuad {
                        uvs,
                        ..HudQuad::rect(at, it.fore_color, texture)
                    };
                    if let Some(tex) = image_of(l, &material) {
                        out.push(over_map(minimap_uvs(&map, [eye.x, eye.y], yaw), tex));
                    }
                    let uav = s
                        .client()
                        .snapshots
                        .last()
                        .is_some_and(|snap| snap.ps.word(ps_word!("radarEnabled")) != 0);
                    if uav && let Some(tex) = image_of(l, "compass_radarline") {
                        let progress = self.radar.progress_at(now);
                        let uvs = sweep_uvs(&map, progress, [eye.x, eye.y], yaw);
                        out.push(over_map(uvs, tex));
                    }
                }
                od::PLAYER => {
                    if let Some(tex) = tex {
                        let [rx, ry, rw, rh] = rect;
                        let [x, y, w, h] = to_screen([
                            rx + 0.5 * (rw - PLAYER_ARROW),
                            ry + 0.5 * (rh - PLAYER_ARROW),
                            PLAYER_ARROW,
                            PLAYER_ARROW,
                        ]);
                        out.push(quad(x, y, w, h, it.fore_color, tex, false));
                    }
                }
                owner_draw => {
                    for icon in self.compass_icons(s, owner_draw, rect, eye, yaw) {
                        let Some(mark) = image_of(l, &icon.material) else {
                            continue;
                        };
                        let [cx, cy] = icon.centre;
                        if icon.lines
                            && let Some(line) = &tex
                        {
                            let [rx, ry, rw, rh] = rect;
                            for r in [[rx, cy - 1.0, rw, 2.0], [cx - 1.0, ry, 2.0, rh]] {
                                let [x, y, w, h] = to_screen(r);
                                out.push(quad(x, y, w, h, [1.0; 4], line.clone(), false));
                            }
                        }
                        let [x, y, _, _] = to_screen([cx, cy, 0.0, 0.0]);
                        let [_, _, w, h] = to_screen([0.0, 0.0, icon.size, icon.size]);
                        let (turn, rgba) = ((-icon.turn).to_radians(), [1.0, 1.0, 1.0, icon.alpha]);
                        out.push(HudQuad::turned([x, y], [w, h], turn, rgba, mark));
                    }
                }
            }
        }
    }

    /// `owner_draw`'s icons on `rect` (cod4-hud.md 10, 15). Friendlies need us on a team. An icon
    /// past the compass's edge sits on the edge (`compassClampIcons` 1).
    fn compass_icons(
        &self,
        s: &Cod4Session,
        owner_draw: i32,
        rect: [f32; 4],
        eye: glam::Vec3,
        yaw: f32,
    ) -> Vec<CompassIcon> {
        let mut out = Vec::new();
        let Some(snap) = s.client().snapshots.last() else {
            return out;
        };
        let centre = [rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5];
        let (ys, yc) = yaw.to_radians().sin_cos();
        let at = |x: f32, y: f32| {
            let o = world_to_compass(rect, [yc, ys], eye, glam::Vec3::new(x, y, 0.0));
            [centre[0] + o[0], centre[1] + o[1]]
        };
        let icon =
            |material: String, centre: [f32; 2], size: f32, turn: f32, alpha: f32| CompassIcon {
                material,
                centre,
                size,
                turn,
                lines: false,
                alpha,
            };
        let me = snap.ps.word(ps_word!("clientNum"));
        let team_of = |n: u32| snap.client(n).map_or(0, |c| client_team(c) as u32);
        let my_team = team_of(me);
        match owner_draw {
            od::POINTERS => {
                for mark in self.objective_marks(s, snap) {
                    out.push(CompassIcon {
                        lines: mark.current,
                        ..icon(
                            mark.material,
                            at(mark.at.x, mark.at.y),
                            OBJECTIVE_SIZE,
                            0.0,
                            1.0,
                        )
                    });
                }
            }
            // The radar's teammates (0x429880). Under a shot's or a talker's
            // ping at full alpha the arrow itself is not drawn.
            od::FRIENDLIES if matches!(my_team, 1 | 2) => {
                for f in self.radar.friendlies(self.radar.time(), me as usize) {
                    let spot = at(f.pos[0], f.pos[1]);
                    if f.chat_icon {
                        out.push(icon(
                            "objective_friendly_chat".into(),
                            spot,
                            FRIENDLY_SIZE,
                            0.0,
                            1.0,
                        ));
                        continue;
                    }
                    let arrow = (f.firing != Some(1.0) && f.voice != Some(1.0))
                        .then_some(("compassping_friendly_mp", 1.0));
                    let voice = f.voice.map(|a| ("compassping_friendlyyelling_mp", a));
                    let shot = f.firing.map(|a| ("compassping_friendlyfiring_mp", a));
                    for (material, alpha) in arrow.into_iter().chain(voice).chain(shot) {
                        out.push(icon(
                            material.into(),
                            spot,
                            FRIENDLY_SIZE,
                            f.yaw - yaw,
                            alpha,
                        ));
                    }
                }
            }
            // The radar's enemy pings, upright; none for a spectator.
            od::ENEMIES if my_team != 3 => {
                let show_all = self
                    .server_dvar(s, "g_compassShowEnemies")
                    .is_some_and(|v| vcod_cod4::menuexp::atoi(&v) != 0);
                for p in self.radar.pings(self.radar.time(), show_all) {
                    let material = match p.firing {
                        true => "compassping_enemyfiring",
                        false => "compassping_enemy",
                    };
                    out.push(icon(
                        material.into(),
                        at(p.pos[0], p.pos[1]),
                        FRIENDLY_SIZE,
                        0.0,
                        p.alpha,
                    ));
                }
            }
            od::HELICOPTERS | od::PLANES => {
                let (etype, kind, size) = match owner_draw {
                    od::HELICOPTERS => (ET_HELICOPTER, "helicopter", HELICOPTER_SIZE),
                    _ => (ET_PLANE, "airstrike", PLANE_SIZE),
                };
                // cod4-hud.md 15.7: `_busy` for another team's (in free for all another owner's),
                // `_friendly` for ours.
                let own = s.gamestate().map_or(me, |g| g.client_num as u32);
                let own_team = team_of(own);
                for v in self.vehicles.drawn(self.radar.time(), etype) {
                    let theirs = match own_team {
                        0 => own != v.owner,
                        team => team != v.team,
                    };
                    let side = if theirs { "busy" } else { "friendly" };
                    let material = format!("compass_objpoint_{kind}_{side}");
                    out.push(icon(
                        material,
                        at(v.pos[0], v.pos[1]),
                        size,
                        v.yaw - yaw,
                        1.0,
                    ));
                }
            }
            _ => {}
        }
        out
    }
}

/// `compassPlayerWidth` / `Height` 18.75 (cod4-hud.md 6).
const PLAYER_ARROW: f32 = 18.75;
/// `compassFriendlyWidth` / `Height` 18.75 (0x6c6884) times `compassSize`
/// 1, `compassObjectiveWidth` / `Height` 20 (0x6df498); cod4-hud.md 10.
pub(super) const FRIENDLY_SIZE: f32 = 18.75;
pub(super) const OBJECTIVE_SIZE: f32 = 20.0;
/// A helicopter's icon is 40 square and a plane's 20, times `compassSize`
/// (cod4-hud.md 15.7).
const HELICOPTER_SIZE: f32 = 40.0;
const PLANE_SIZE: f32 = 20.0;
/// Objective states 1 (active) and 4 (current).
const OBJST_ACTIVE: u32 = 1;
const OBJST_CURRENT: u32 = 4;
/// An objective with this entity sits at its own origin.
pub(super) const ENTITYNUM_NONE: u32 = 1023;

/// An objective the compass and the full map draw.
#[derive(Clone)]
pub(crate) struct ObjectiveMark {
    pub material: String,
    pub at: glam::Vec3,
    pub current: bool,
}

/// One icon on the compass, on the grid: its centre, size and turn.
#[derive(Clone, Debug, PartialEq)]
struct CompassIcon {
    pub(super) material: String,
    pub(super) centre: [f32; 2],
    pub(super) size: f32,
    /// Degrees, counterclockwise on screen.
    pub(super) turn: f32,
    /// A current objective's crosshair through it.
    pub(super) lines: bool,
    pub(super) alpha: f32,
}

/// At the corners upper left, upper right, lower right, lower left, for a window of the texture of
/// half size `half` round `centre`.
fn window_uvs(centre: [f32; 2], half: [f32; 2], degrees: f32) -> [[f32; 2]; 4] {
    let (sin, cos) = degrees.to_radians().sin_cos();
    [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(a, b): (f32, f32)| {
        let (u, v) = (a * cos - b * sin, a * sin + b * cos);
        [centre[0] + u * half[0], centre[1] + v * half[1]]
    })
}

/// cod4-hud.md 6: centred on the view's place on the map, `compassMaxRange` across, turned by
/// `northYaw - viewYaw` so the view points up.
fn minimap_uvs(map: &MapAxes, eye: [f32; 2], yaw: f32) -> [[f32; 2]; 4] {
    let half = map.extent.map(|e| 0.5 * COMPASS_RANGE / e);
    window_uvs(map.fraction(eye), half, map.north_yaw - yaw)
}

/// cod4-hud.md 15.7: `compass_radarline` placed by the view's distance from the line, turned as the
/// map is.
fn sweep_uvs(map: &MapAxes, progress: f32, eye: [f32; 2], yaw: f32) -> [[f32; 2]; 4] {
    let s = crate::cod4_radar::sweep_texture(map, progress, eye);
    window_uvs([s, 0.0], [SWEEP_HALF; 2], map.north_yaw - yaw)
}

/// Off the rect's centre (cod4-hud.md 10): the offset from the eye at the rect's height over
/// `compassMaxRange` an inch, the view's yaw vector `up` pointing up the screen. A point past an
/// edge slides in along its line from the centre.
fn world_to_compass(rect: [f32; 4], up: [f32; 2], eye: glam::Vec3, at: glam::Vec3) -> [f32; 2] {
    let scale = rect[3] / COMPASS_RANGE;
    let d = [(at.x - eye.x) * scale, (at.y - eye.y) * scale];
    let right = [up[1], -up[0]];
    let screen = [
        d[0] * right[0] + d[1] * right[1],
        -(d[0] * up[0] + d[1] * up[1]),
    ];
    let fit = (0..2)
        .map(|k| {
            let half = rect[2 + k] * 0.5;
            if screen[k].abs() > half {
                half / screen[k].abs()
            } else {
                1.0
            }
        })
        .fold(1.0, f32::min);
    screen.map(|v| v * fit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_cod4::scriptmenu::LayoutItem;

    use super::super::tests::{close, not_prewarmed, replay};
    use crate::console::shell::Shell;

    /// cod4-hud.md 6.
    #[test]
    fn the_minimap_turns_with_the_view() {
        // North up, twice the compass's reach each way, the view on its middle.
        let m = MapAxes::new(0.0, [2500.0, 2500.0], [-2500.0, -2500.0]);
        let window = |yaw| minimap_uvs(&m, [0.0, 0.0], yaw);
        let [nw, ne, se, sw] = [[0.25, 0.25], [0.75, 0.25], [0.75, 0.75], [0.25, 0.75]];
        for (yaw, want) in [(0.0, [nw, ne, se, sw]), (90.0, [sw, nw, ne, se])] {
            for (got, want) in window(yaw).into_iter().zip(want) {
                close(got, want);
            }
        }
    }

    /// cod4-hud.md 10.
    #[test]
    fn world_points_land_on_the_compass() {
        let cases = [
            (
                30.0f32,
                [0.0, 0.0, 0.0],
                [500.0, 200.0, 50.0],
                [3.1332335, -21.74692],
            ),
            (0.0, [100.0, 100.0, 0.0], [100.0, 1100.0, 0.0], [-40.8, 0.0]),
            (
                90.0,
                [0.0, 0.0, 0.0],
                [5000.0, 100.0, 0.0],
                [51.0, -1.0199977],
            ),
            (
                -150.0,
                [10.0, -20.0, 0.0],
                [-3000.0, 4000.0, 0.0],
                [51.0, -6.103284],
            ),
        ];
        for (yaw, eye, at, want) in cases {
            let (s, c) = yaw.to_radians().sin_cos();
            let got = world_to_compass(
                [6.0, 18.0, 102.0, 102.0],
                [c, s],
                glam::Vec3::from(eye),
                glam::Vec3::from(at),
            );
            close(got, want);
        }
    }

    /// No enemy shows without a UAV, and the war round carries no objective (cod4-hud.md 10).
    #[test]
    fn walk_capture_pings_the_teammate_on_the_compass() {
        let (mut frames, mut pinged, mut others) = (0, 0, 0);
        let mut tex = false;
        let (hud, mut s) = replay("play-1.7-walk.txt", |hud, s, now| {
            let (Some(l), Some(scene)) = (&hud.loaded, s.scene()) else {
                return;
            };
            frames += 1;
            let items = &l.layout(h::COMPASS_MENU).unwrap().items;
            let icons: Vec<_> = items
                .iter()
                .flat_map(|it| {
                    hud.compass_icons(s, it.owner_draw, it.rect, scene.eye, scene.angles.y)
                })
                .collect();
            for i in &icons {
                if i.material == "compassping_friendly_mp" {
                    pinged += 1;
                    let [x, y] = i.centre;
                    assert!(
                        (6.0..=108.0).contains(&x) && (18.0..=120.0).contains(&y),
                        "{i:?}"
                    );
                } else {
                    others += 1;
                }
            }
            if !icons.is_empty() && !tex {
                // `compassping_friendly_mp` draws `common_mp`'s image by
                // reference (`,compassping_green_hollow_mp`).
                let q = hud.build(
                    s,
                    (1280.0, 960.0),
                    now,
                    Some((scene.eye, scene.angles.y)),
                    &Shell::cod4(),
                );
                let images = hud.level_images(s, &Shell::cod4());
                assert_eq!(not_prewarmed(&images, &q), [""; 0], "read in play");
                tex |= q
                    .iter()
                    .any(|q| *q.texture == *"$nearest:images/compassping_green_hollow_mp.iwi");
            }
        });
        if hud.loaded.is_none() {
            return;
        }
        println!("{frames} frames, {pinged} pings, {others} others");
        assert!(pinged > frames / 2, "{pinged} of {frames}");
        assert_eq!(others, 0);
        // a carried bomb's mark sits on its carrier, whom his own snapshot does not hold
        let us = (s.client().snapshots.last().unwrap().ps).word(ps_word!("clientNum"));
        let word = |n: &str| {
            let f = vcod_cod4::net::fields::OBJECTIVE.iter();
            f.clone().find(|f| f.name == n).unwrap().word()
        };
        for (k, ent) in [us, ENTITYNUM_NONE].into_iter().enumerate() {
            let mut o = vcod_cod4::net::delta::Objective {
                state: OBJST_ACTIVE,
                ..Default::default()
            };
            o.words[word("entNum")] = ent;
            o.words[word("origin[0]")] = 5000f32.to_bits();
            s.objective_for_test(k, o);
        }
        let snap = s.client().snapshots.last().unwrap().clone();
        let x: Vec<f32> = (hud.objective_marks(&s, &snap).iter())
            .map(|m| m.at.x)
            .collect();
        assert_eq!(x, [snap.ps.get_f32("origin[0]").unwrap(), 5000.0]);
        assert!(tex, "the ping's image draws");
        // owner draw 145: the icon in the item's colour, its distance a glyph and a shadow each
        s.set_configstring_for_test(h::CS_MATERIALS, "stance_prone");
        let tape = |marks: &[ObjectiveMark]| {
            let item = &LayoutItem {
                fore_color: [1.0, 0.5, 1.0, 0.5],
                text_scale: 0.25,
                text_style: 3,
                ..Default::default()
            };
            let view = (glam::Vec3::X * 4000.0, 0.0);
            let (rect, sp) = ([0.0, 0.0, 100.0, 9.0], ScreenPlacement::new(640.0, 480.0));
            let mut q = Vec::new();
            let l = hud.loaded.as_ref().unwrap();
            draw_tape_marks(l, marks, item, rect, view, &sp, &mut q);
            q
        };
        let marks = hud.objective_marks(&s, &snap);
        let q = tape(&marks[1..]);
        assert_eq!(q.len(), 1 + 2 * "25m".len(), "an icon and 25m");
        assert_eq!(
            (q[0].verts[0], q[0].rgba),
            ([40.0, -5.5], [1.0, 0.5, 1.0, 0.5])
        );
        let at = glam::Vec3::ZERO;
        let origin = tape(&[ObjectiveMark {
            at,
            ..marks[1].clone()
        }]);
        assert!(origin.is_empty(), "none at the world's origin");
        // a mod's own items: each owner draw at its place, under its own `visible when`, a plain
        // one beside them that reads a client dvar no server sent
        let client_dvar: vcod_cod4::assets::ui::Statement = {
            use vcod_cod4::assets::ui::ExpEntry::{Op, Str};
            [Op(28), Str("cg_drawBreathHint".into()), Op(1)].into()
        };
        let mut hud = hud;
        let mut images = |own: bool| {
            let menus = &mut hud.loaded.as_mut().unwrap().script_menus;
            for menu in [h::COMPASS_MENU, h::WEAPON_INFO_MENU, "stance"] {
                let menu = menus.get_mut(menu).unwrap().layout.as_mut().unwrap();
                let menu = std::sync::Arc::make_mut(menu);
                for it in menu.items.iter_mut().filter(|_| own) {
                    match it.owner_draw {
                        20 => it.rect = [-2.0, -93.0, 48.0, 48.0],
                        od::TICKER => it.owner_draw = od::TICKER_OBJECTIVES,
                        od::MAP | 117 => it.dynamic_flags = 0,
                        119 => {
                            (it.kind, it.owner_draw, it.style) = (0, 0, 3);
                            it.rect = [0.0, 0.0, 9.0, 9.0];
                            it.background = Some("hint_mantle".into());
                            it.exps.visible = client_dvar.clone();
                        }
                        _ => it.name = "own".into(),
                    }
                }
            }
            let scene = s.scene().unwrap();
            let at = Some((scene.eye, scene.angles.y));
            let mut shell = Shell::cod4();
            if own {
                shell.server_set("hud_fade_stance", "0");
            }
            let q = hud.build(&s, (1280.0, 960.0), 0, at, &shell);
            let has = |n: &str| q.iter().filter(|q| q.texture.contains(n)).count();
            let marks = has("stance_prone");
            let drawn = [
                "compass_map_",
                "ammo_counter_bullet",
                "tickertape_256",
                "tickertape_background",
                "hint_mantle",
                "stance_stand",
            ]
            .map(|n| has(n) > 0);
            (drawn, marks)
        };
        let stock = [true, true, true, true, false, false];
        assert_eq!(
            images(false),
            (stock, 2),
            "the stock menus, marks on the map"
        );
        let own = [false, false, true, true, true, true];
        assert_eq!(
            images(true),
            (own, 4),
            "a mod's: no map, no clip, marks on the tape"
        );
        for (cs, yaw) in [("90", 90.0), ("nan", 0.0)] {
            s.set_configstring_for_test(h::CS_NORTH_YAW, cs);
            assert_eq!(hud.north_yaw(&s), yaw, "a north yaw of {cs}");
        }
    }
}
