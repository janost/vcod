//! CoD2's sprites in the world (cod2-hud.md 19): the waypoint hudelems (`CG_Draw3dHudElems`, Mac
//! 0x1e1ade) and the icons over players' heads (`CG_DrawPlayerSprites`, Mac 0x1cef3e). One whose
//! material tests no depth is projected onto the screen under the 2D HUD, the others and CoD4's
//! draw in the scene ([`WorldView::scene_sprite`]).

use std::collections::HashMap;

use glam::{Mat4, Vec3, Vec4};
use vcod_cod2::hudelem::HudElem;
use vcod_cod2::material::MaterialFile;
use vcod_cod2::net::{ConfigStrings, Frame};
use vcod_cod2::{cs, es};
use vcod_common::asset_source::AssetSource;

use crate::fx::sim::FxQuad;
use crate::hud::HudQuad;
use crate::hud::hudelem::{lerp, tween};

use vcod_cod2::net::events::ET_PLAYER;
use vcod_cod2::net::flags::TEAM_SPECTATOR;

/// `he_type_t` 13, what `HECmd_SetWaypoint` (lnxded 0x81044c0) writes.
const HE_TYPE_WAYPOINT: i32 = 13;
/// The head icon block: an entity's `iHeadIcon` n is configstring
/// `0x1e + n` (`CG_PlayerSprites`, Mac 0x1e662c).
const CS_HEAD_ICONS: usize = 0x1e;
/// `eFlags` 0x80: the client's connection is interrupted.
const EF_DISCONNECTED: i32 = 0x80;
/// `eFlags` 0x200000: the client is typing.
const EF_TALK: i32 = 0x200000;
/// Over `j_head`, or over the origin for a body with no head
/// (Mac 0x326658 21, 0x326654 82).
const ABOVE_HEAD: f32 = 21.0;
const ABOVE_ORIGIN: f32 = 82.0;
/// Every icon's radius is its size dvar (default 0) plus 10 (Mac 0x32626c); the second sprite
/// stacks 16 over a head icon (0x326260), the talk balloon 5 lower (0x32628c).
const ICON_RADIUS: f32 = 10.0;
const STACK: f32 = 16.0;
const TALK_DROP: f32 = 5.0;
/// `cg_headIconMinScreenRadius`'s default, a fraction of the screen's height.
const MIN_SCREEN_RADIUS: f32 = 0.02;
/// A constant-size sprite's radius is its size times this, a fraction of
/// the screen's height (Mac 0x326648).
pub(crate) const CONSTANT_SCALE: f32 = 0.0043;
/// `cg_youInKillCamSize`'s default (`CG_RegisterDvars`).
const YOU_IN_KILLCAM_SIZE: f32 = 6.0;
const YOU: &str = "headiconyouinkillcam";
const DISCONNECTED: &str = "headicondisconnected";
const TALKING: &str = "headicontalkballoon";
/// The signs' own materials.
pub(crate) const SIGNS: [&str; 3] = [YOU, DISCONNECTED, TALKING];

/// The view CoD2's or CoD4's scene is drawn with, on their pixels.
pub struct WorldView {
    pub view_proj: Mat4,
    /// The camera's right and up, which a sprite faces along.
    pub right: Vec3,
    pub up: Vec3,
    /// Real pixels.
    pub size: (f32, f32),
}

/// How a sprite's radius reads (`R_AddCmdDrawSprite`'s flags,
/// `RB_TessEntity` case 4, Mac 0xfe7xx).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Size {
    /// World units, at least `min` of the screen's height on screen.
    World { radius: f32, min: f32 },
    /// A fraction of the screen's height whatever the distance (flags 0x3000).
    Constant(f32),
}

impl WorldView {
    pub fn of(view_proj: Mat4, (yaw, pitch, roll): (f32, f32, f32), size: (f32, f32)) -> WorldView {
        let (_, right, up) = crate::camera::rolled_basis(yaw, pitch, roll);
        WorldView {
            view_proj: crate::camera::d3d9_pixels(view_proj, size),
            right,
            up,
            size,
        }
    }

    fn clip(&self, p: Vec3) -> Vec4 {
        self.view_proj * p.extend(1.0)
    }

    /// A sprite's corners in the world, from the top left clockwise; `None` behind the eye.
    fn corners(&self, at: Vec3, size: Size) -> Option<[Vec3; 4]> {
        let c = self.clip(at);
        if c.w <= 0.0 {
            return None;
        }
        // NDC height of one world unit along the view's up at this depth.
        let k = ((self.clip(at + self.up).y / c.w) - c.y / c.w).abs();
        if k <= 0.0 || !k.is_finite() {
            return None;
        }
        let (r, at) = match size {
            Size::World { radius, min } => {
                let frac = radius * k * 0.5;
                (if frac < min { min / (k * 0.5) } else { radius }, at)
            }
            Size::Constant(frac) => {
                let r = 2.0 * frac / k;
                (r, at + Vec3::new(0.0, 0.0, r))
            }
        };
        let (rx, uy) = (self.right * r, self.up * r);
        Some([at - rx + uy, at + rx + uy, at + rx - uy, at - rx - uy])
    }

    /// The quad a sprite draws on the 2D layer, `m` its texture.
    fn sprite(&self, at: Vec3, size: Size, rgba: [f32; 4], m: &str) -> Option<HudQuad> {
        let (w, h) = self.size;
        let screen = |p: Vec3| {
            let c = self.clip(p);
            [(c.x / c.w * 0.5 + 0.5) * w, (0.5 - c.y / c.w * 0.5) * h]
        };
        Some(HudQuad {
            verts: self.corners(at, size)?.map(screen),
            uvs: HudQuad::UNIT_UVS,
            rgba,
            texture: m.into(),
        })
    }

    /// The quad a CoD4 sprite draws in the scene (cod4-hud.md 17.3).
    pub(crate) fn scene_sprite(
        &self,
        at: Vec3,
        size: Size,
        rgba: [f32; 4],
        material: &str,
    ) -> Option<FxQuad> {
        Some(FxQuad {
            blast: 0,
            verts: self.corners(at, size)?.map(|p| p.to_array()),
            uvs: HudQuad::UNIT_UVS,
            rgba,
            shader: material.into(),
            depth_hack: false,
        })
    }
}

/// Reads whether each icon a head can carry tests depth (`mtlDepthTest` LessEqual,
/// cod2-materials.md 3) into `known`.
pub fn read_depth_tests(
    known: &mut HashMap<String, bool>,
    cs: &ConfigStrings,
    fs: &dyn AssetSource,
) {
    let icons = (CS_HEAD_ICONS + 1..=CS_HEAD_ICONS + 15).map(|i| cs.get(i));
    for m in icons.chain(SIGNS).filter(|m| !m.is_empty()) {
        if !known.contains_key(m) {
            let file = fs.read(&format!("materials/{m}"));
            let file = file.and_then(|b| MaterialFile::parse(&b).ok());
            known.insert(m.into(), file.is_some_and(|f| f.state_bits[1] & 0xe == 4));
        }
    }
}

/// The sprites on the 2D layer. `heads` is the drawn bodies' `j_head` by entity, `depth` what
/// [`read_depth_tests`] read, `hidden` [`crate::frontend::Ui::hides_hud`].
pub fn build(
    frame: &Frame,
    heads: &HashMap<u32, Vec3>,
    view: &WorldView,
    now: i32,
    depth: &HashMap<String, bool>,
    hidden: bool,
) -> Vec<HudQuad> {
    let mut out = Vec::new();
    if !hidden {
        waypoints(frame, view, now, &mut out);
    }
    head_icons(frame, heads, &mut |at, size, m| {
        if depth.get(m) != Some(&true) {
            out.extend(view.sprite(at, size, [1.0; 4], m));
        }
    });
    out
}

/// The head icons that test depth, over every effect: retail issues its sprites after the scene
/// (cod2-hud.md 19.1).
pub fn scene(
    frame: &Frame,
    heads: &HashMap<u32, Vec3>,
    view: &WorldView,
    depth: &HashMap<String, bool>,
) -> Vec<FxQuad> {
    let mut out = Vec::new();
    head_icons(frame, heads, &mut |at, size, m| {
        if depth.get(m) == Some(&true) {
            let quad = view.scene_sprite(at, size, [1.0; 4], m);
            out.extend(quad.map(|q| FxQuad {
                blast: u32::MAX,
                ..q
            }));
        }
    });
    out
}

/// `CG_Draw3dHudElems`: the archived then the current elements, sorted as the 2D ones are. A sprite
/// is its height across; a `value` above 0 (`setWaypoint(true)`) keeps it one size on screen.
fn waypoints(frame: &Frame, view: &WorldView, now: i32, out: &mut Vec<HudQuad>) {
    let ps = &frame.snap.ps.raw;
    let mut elems: Vec<HudElem> = ps
        .hud_archival
        .iter()
        .chain(ps.hud_current.iter())
        .map(HudElem::from_wire)
        .filter(|e| e.kind == HE_TYPE_WAYPOINT && e.color[3] != 0)
        .collect();
    elems.sort_by(|a, b| a.sort.total_cmp(&b.sort));
    for e in &elems {
        let Some(m) = frame.configstrings.material(e.material) else {
            continue;
        };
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
        let a = e.color[3] as f32 / 255.0;
        let at = Vec3::new(e.x, e.y, e.z);
        out.extend(view.sprite(at, size, [1.0, 1.0, 1.0, a], m));
    }
}

/// What `CG_PlayerSprites` (Mac 0x1e662c, `iw3mp.exe` 0x444a90) reads for one player entity.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Signs {
    /// The drawn body's `j_head`.
    pub head: Option<Vec3>,
    pub origin: Vec3,
    /// `iHeadIcon` and `iHeadIconTeam`.
    pub icon: i32,
    pub icon_team: i32,
    pub eflags: i32,
    pub team: i32,
    /// The viewed client's team.
    pub viewer: i32,
    /// The local client's own body in the killcam.
    pub you: bool,
}

impl Signs {
    /// `icon` names a head icon's material, `put` draws a sprite in one.
    pub(crate) fn draw(&self, icon: &dyn Fn(i32) -> String, put: &mut dyn FnMut(Vec3, Size, &str)) {
        let place = |offset: f32| match self.head {
            Some(h) => h + Vec3::Z * (offset + ABOVE_HEAD),
            None => self.origin + Vec3::Z * (offset + ABOVE_ORIGIN),
        };
        let world = Size::World {
            radius: ICON_RADIUS,
            min: MIN_SCREEN_RADIUS,
        };
        let mut offset = 0.0;
        let shown =
            self.icon_team == 0 || self.viewer == TEAM_SPECTATOR || self.viewer == self.icon_team;
        let icon = (self.icon != 0 && shown).then(|| icon(self.icon));
        if let Some(m) = icon.filter(|m| !m.is_empty()) {
            put(place(0.0), world, &m);
            offset = STACK;
        }
        let ours = self.team == self.viewer || self.viewer == TEAM_SPECTATOR;
        let (offset, size, material) = if self.you {
            let size = Size::Constant((YOU_IN_KILLCAM_SIZE + ICON_RADIUS) * CONSTANT_SCALE);
            (offset, size, YOU)
        } else if self.eflags & EF_DISCONNECTED != 0 {
            (offset, world, DISCONNECTED)
        } else if ours && self.eflags & EF_TALK != 0 {
            (offset - TALK_DROP, world, TALKING)
        } else {
            return;
        };
        put(place(offset), size, material);
    }
}

/// `CG_PlayerSprites` for every player entity. The voice chat icon is left out: nothing in the
/// cgame sets its timer (cod2-hud.md 19.2).
fn head_icons(frame: &Frame, heads: &HashMap<u32, Vec3>, put: &mut dyn FnMut(Vec3, Size, &str)) {
    let ps = &frame.snap.ps;
    let team_of = |client: i32| {
        frame
            .snap
            .clients
            .iter()
            .find(|c| c.number as i32 == client)
            .map(|c| c.f[cs!("team")] as i32)
    };
    let Some(viewer) = team_of(ps.client_num) else {
        return;
    };
    let icon = |n: i32| {
        let m = frame.configstrings.get(CS_HEAD_ICONS + n as usize);
        m.to_string()
    };
    for e in frame.snap.entities.iter().filter(|e| e.etype == ET_PLAYER) {
        // The viewed body, seen from inside: `CG_PlayerFloatSprite` skips
        // it in the first person (`ps.pm_flags` 0xc00000 while following).
        if e.client_num == ps.client_num {
            continue;
        }
        let Some(team) = team_of(e.client_num) else {
            continue;
        };
        let signs = Signs {
            head: heads.get(&e.number).copied(),
            origin: frame.entity_origin(e),
            icon: e.raw.i32_at(es!("iHeadIcon")),
            icon_team: e.raw.i32_at(es!("iHeadIconTeam")),
            eflags: e.eflags,
            team,
            viewer,
            // cod2-hud.md 19.3.
            you: ps.in_killcam() && e.number as i32 == ps.own_client_num,
        };
        signs.draw(&icon, put);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_cod2::net::delta::field_index;
    use vcod_cod2::net::fields::CLIENT_STATE_FIELDS;
    use vcod_common::net::Msec;

    fn view() -> WorldView {
        let (w, h) = (640.0, 480.0);
        let camera = crate::camera::view_proj_from(Vec3::ZERO, 0.0, 0.0, 0.0, 80.0, w / h);
        WorldView::of(camera, (0.0, 0.0, 0.0), (w, h))
    }

    fn height(q: &HudQuad) -> f32 {
        q.verts[3][1] - q.verts[0][1]
    }

    #[test]
    fn a_constant_sprite_keeps_its_size_and_sits_on_its_point() {
        let v = view();
        let near = v
            .sprite(
                Vec3::new(200.0, 0.0, 0.0),
                Size::Constant(0.0301),
                [1.0; 4],
                "m",
            )
            .unwrap();
        let far = v
            .sprite(
                Vec3::new(2000.0, 0.0, 0.0),
                Size::Constant(0.0301),
                [1.0; 4],
                "m",
            )
            .unwrap();
        // 2 x 0.0301 of 480 rows.
        assert!((height(&near) - 28.9).abs() < 0.1, "{}", height(&near));
        assert!((height(&far) - height(&near)).abs() < 0.01);
        // Raised by its radius: the bottom edge on the point's row, half a pixel down.
        assert!((near.verts[3][1] - 240.5).abs() < 0.01, "{:?}", near.verts);
    }

    #[test]
    fn a_far_head_icon_holds_its_minimum_screen_radius() {
        let v = view();
        let world = Size::World {
            radius: ICON_RADIUS,
            min: MIN_SCREEN_RADIUS,
        };
        let far = v
            .sprite(Vec3::new(5000.0, 0.0, 0.0), world, [1.0; 4], "m")
            .unwrap();
        assert!((height(&far) - 2.0 * 0.02 * 480.0).abs() < 0.01);
        let near = v
            .sprite(Vec3::new(100.0, 0.0, 0.0), world, [1.0; 4], "m")
            .unwrap();
        assert!(height(&near) > 19.2);
        assert!(
            v.sprite(Vec3::new(-100.0, 0.0, 0.0), world, [1.0; 4], "m")
                .is_none()
        );
    }

    /// Constant size, over whatever head icon.
    #[test]
    fn the_killcam_marks_the_local_clients_body() {
        use vcod_cod2::net::fields::{ENTITY_STATE_FIELDS, HUDELEM_FIELDS, PLAYER_STATE_FIELDS};
        use vcod_cod2::net::protocol::CS_LAYOUT_118;
        use vcod_cod2::net::{ClientState2, EntityState2, PlayerState2, Snapshot2};
        use vcod_common::net::protocol::CsRange;
        let team = field_index(&CLIENT_STATE_FIELDS, "team");
        let client = |n: u32, t: u32| {
            let mut c = ClientState2::null(n);
            c.f[team] = t;
            c
        };
        let mut ps = PlayerState2::default();
        // The killer's archived view, the local client 0 his victim.
        ps.f[field_index(&PLAYER_STATE_FIELDS, "clientNum")] = 1;
        let mut body = EntityState2::null(0);
        body.f[field_index(&ENTITY_STATE_FIELDS, "eType")] = 1;
        body.f[field_index(&ENTITY_STATE_FIELDS, "pos.trBase[0]")] = 300f32.to_bits();
        let snapshot = |delta_time: u32| {
            let mut ps = ps.clone();
            ps.f[field_index(&PLAYER_STATE_FIELDS, "deltaTime")] = delta_time;
            vcod_cod2::net::SnapshotView::new(
                &Snapshot2 {
                    message_num: 1,
                    server_time: Msec::from_raw(1000),
                    delta_num: -1,
                    snap_flags: 0,
                    valid: true,
                    ps_lc: 0,
                    ps,
                    entities: vec![body],
                    clients: vec![client(0, 1), client(1, 2)],
                },
                0,
            )
        };
        let cs = vcod_cod2::net::ConfigStrings::default();
        let v = view();
        let quads = |snap: &vcod_cod2::net::SnapshotView| {
            let f = Frame {
                snap,
                prev: None,
                time_ms: 1000,
                frac: 1.0,
                configstrings: &cs,
            };
            build(&f, &HashMap::new(), &v, 1000, &HashMap::new(), false)
        };
        let live = snapshot(0);
        assert!(quads(&live).is_empty());
        let killcam = snapshot(-3000i32 as u32);
        let q = quads(&killcam);
        assert_eq!(q.len(), 1);
        assert_eq!(&*q[0].texture, "headiconyouinkillcam");
        // (6 + 10) x 0.0043 of the height a side of the centre.
        assert!((height(&q[0]) - 2.0 * 16.0 * 0.0043 * 480.0).abs() < 0.1);

        // A teammate's icon tests depth, the sign over it does not.
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let shader = CS_LAYOUT_118.slot(CsRange::Shader, 1).unwrap();
        let cs = ConfigStrings::from_gamestate(&vcod_cod2::net::Gamestate2 {
            server_command_sequence: 0,
            configstrings: [
                (31, "headicon_american".into()),
                (shader as u16, "objective".into()),
            ]
            .into(),
            baselines: Default::default(),
            client_num: 0,
            checksum_feed: 0,
        });
        let mut mate = live.clone();
        mate.clients[1] = client(1, 1);
        mate.entities[0].raw.f[es!("iHeadIcon")] = 1;
        mate.entities[0].eflags = EF_DISCONNECTED;
        for (name, v) in [
            ("type", HE_TYPE_WAYPOINT as u32),
            ("materialIndex", 1),
            ("height", 8),
            ("color.rgba", u32::MAX),
            ("x", 300f32.to_bits()),
        ] {
            mate.ps.raw.hud_current[0][field_index(&HUDELEM_FIELDS, name)] = v;
        }
        let f = Frame {
            snap: &mate,
            prev: None,
            time_ms: 1000,
            frac: 1.0,
            configstrings: &cs,
        };
        let mut depth = HashMap::new();
        read_depth_tests(&mut depth, &cs, &fs);
        let textures = |hidden| -> Vec<_> {
            let quads = build(&f, &HashMap::new(), &v, 1000, &depth, hidden);
            quads.iter().map(|q| q.texture.to_string()).collect()
        };
        let walled = scene(&f, &HashMap::new(), &v, &depth);
        assert_eq!(walled.len(), 1);
        assert_eq!(textures(false), ["objective", DISCONNECTED]);
        assert_eq!(textures(true), [DISCONNECTED], "a menu hides the waypoints");
        assert_eq!(&*walled[0].shader, "headicon_american");
    }
}
