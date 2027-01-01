//! On-screen HUD: chat, game messages and kill lines, Tab scoreboard and status header composed
//! into the quads [`crate::renderer::Renderer::set_hud_quads`] draws.

pub mod centerprint;
pub mod chat;
pub mod cod2elem;
pub mod crosshair_names;
pub mod font;
pub mod friends;
pub mod grenades;
pub mod hudelem;
pub mod hudmenu;
pub mod killfeed;
pub mod level_images;
pub mod messages;
pub mod player;
pub mod scope;
pub mod scoreboard;
pub mod spectator;
pub mod timeout;
pub mod uo;
pub mod vote;
pub mod weapstrip;

use std::collections::BTreeMap;
use std::sync::Arc;
use vcod_common::fguard;

use crate::fx::registry::EV_OBITUARY;
use crate::play::input::{EF_CROUCH, EF_PRONE};
use vcod_common::localize::Localized;
use vcod_common::material::{Blend2d, BlendFactor};
use vcod_common::net::NetEvent;
use vcod_common::net::events::GameEvent;
use vcod_common::net::flags::{
    EF_DEAD, EF_MOUNTED, EF_VOTED, PM_DEAD, PM_INTERMISSION, PM_SPECTATOR, PMF_DUCKED, PMF_FOLLOW,
    PMF_PRONE, PMF_PRONE_BLOCKED, PMF_PRONE_DIVE,
};
use vcod_common::net::msg::{
    ClientState, CsField, EntityState, EsField, HudElem, PlayerState, PsField,
};
use vcod_common::net::protocol::{CS_SERVERINFO, Cod1Wire, CsRange};
use vcod_common::net::snapshot::EntityMap;
use vcod_common::pk3::Pk3Fs;
use vcod_common::pmove::Stance;
use vcod_common::pmove::predict::Predicted;
use vcod_common::pmove::weapon::SpreadStance;
use vcod_common::weapon::WeaponDef;

use chat::Chat;
use font::UiFonts;
use friends::Sighting;
use hudelem::Virtual;
use player::{DamageFeedback, PlayerHud, PlayerView};
use scope::GunPose;
use scoreboard::Scoreboard;

/// One screen-space textured quad, pixel coordinates with the origin at
/// the top-left of the window. The renderer converts to clip space.
#[derive(Clone)]
pub struct HudQuad {
    pub verts: [[f32; 2]; 4], // ring order [0,1,2, 0,2,3]: TL, TR, BR, BL
    pub uvs: [[f32; 2]; 4],
    pub rgba: [f32; 4],
    pub texture: Arc<str>, // pk3 image name, extensionless ok
}

impl HudQuad {
    /// The whole texture, in ring order.
    pub const UNIT_UVS: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];

    /// An upright rect `[x, y, w, h]` over the whole texture.
    pub fn rect(r: [f32; 4], rgba: [f32; 4], texture: impl Into<Arc<str>>) -> HudQuad {
        HudQuad::rect_uv(r, [0.0, 0.0, 1.0, 1.0], rgba, texture)
    }

    /// An upright rect `[x, y, w, h]` with texture corners `[s0, t0, s1, t1]`,
    /// `(s0, t0)` at the top left.
    pub fn rect_uv(
        [x, y, w, h]: [f32; 4],
        [s0, t0, s1, t1]: [f32; 4],
        rgba: [f32; 4],
        texture: impl Into<Arc<str>>,
    ) -> HudQuad {
        HudQuad {
            verts: [[x, y], [x + w, y], [x + w, y + h], [x, y + h]],
            uvs: [[s0, t0], [s1, t0], [s1, t1], [s0, t1]],
            rgba,
            texture: texture.into(),
        }
    }

    /// The whole texture on `size` pixels about `centre`, turned `radians` clockwise.
    pub fn turned(
        centre: [f32; 2],
        [w, h]: [f32; 2],
        radians: f32,
        rgba: [f32; 4],
        texture: impl Into<Arc<str>>,
    ) -> HudQuad {
        let (sin, cos) = radians.sin_cos();
        let corner = |[u, v]: [f32; 2]| {
            let (dx, dy) = (u * 0.5 * w, v * 0.5 * h);
            [
                centre[0] + dx * cos - dy * sin,
                centre[1] + dx * sin + dy * cos,
            ]
        };
        HudQuad {
            verts: [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]].map(corner),
            uvs: HudQuad::UNIT_UVS,
            rgba,
            texture: texture.into(),
        }
    }
}

/// The HUD's angle in 0..360: the float remainder. pmove's
/// `AngleNormalize360` (`pmove::aim`) runs through the short grid instead.
pub fn angle_normalize_360(a: f32) -> f32 {
    a.rem_euclid(360.0)
}

/// The HUD's angle in -180..180, off [`angle_normalize_360`].
pub fn angle_normalize_180(a: f32) -> f32 {
    let a = angle_normalize_360(a);
    if a > 180.0 { a - 360.0 } else { a }
}

/// A texture name's prefix that draws its quad blended `SrcAlpha One`
/// (CoD4's font glow materials, `fonts/*_glow`), the image the rest names.
pub const ADDITIVE: &str = "$add:";

/// The blend prefixes, with what CoD4's 2d materials draw by (cod4-hud.md 27).
pub const BLENDS: [(&str, Blend2d); 5] = [
    (
        ADDITIVE,
        Blend2d::of(BlendFactor::SrcAlpha, BlendFactor::One),
    ),
    ("$opaque:", Blend2d::OPAQUE),
    ("$cutout:", Blend2d::CUTOUT),
    (
        "$screen:",
        Blend2d::of(BlendFactor::OneMinusDstColor, BlendFactor::One),
    ),
    ("$sum:", Blend2d::of(BlendFactor::One, BlendFactor::One)),
];

/// `texture`'s blend and the image it names.
pub fn split_blend(texture: &str) -> (Blend2d, &str) {
    let found = BLENDS
        .iter()
        .find_map(|(p, b)| Some((*b, texture.strip_prefix(p)?)));
    found.unwrap_or((Blend2d::ALPHA, texture))
}

/// The prefix, behind a blend's, of an image a CoD4 material reads with its mipmaps, the
/// nearest one, and of one it reads by the nearest texel.
pub const MIPMAPPED: &str = "$mip:";
pub const NEAREST: &str = "$nearest:";

/// Retail's default shader (`<default>`, CoDMP.exe 0x4fd780) as a HUD
/// texture: the `*default` image drawn opaque and uncoloured.
pub const DEFAULT_SHADER: &str = "$default";

/// `name`, or [`DEFAULT_SHADER`] when it resolves to no image: a 2D
/// registration of a missing image returns handle 0 (`RE_RegisterShaderNoMip`
/// 0x4fcae0), which `RE_StretchPic` draws as the default shader.
pub fn default_if_missing(name: &str) -> String {
    format!("{DEFAULT_SHADER}:{name}")
}

/// The icons `CG_RegisterWeapon` (cgame 0x30034cf0) registers of a weapon.
pub fn weapon_icons(def: &WeaponDef) -> impl Iterator<Item = &String> {
    [
        &def.hud_icon,
        &def.kill_icon,
        &def.mode_icon,
        &def.ammo_icon,
    ]
    .into_iter()
    .flatten()
}

pub struct Hud {
    /// `normal` is the body text (chat), `big` the status header and the
    /// scoreboard's headings.
    fonts: UiFonts,
    pub chat: Chat,
    /// `e`/`f` and kill lines, and `c`/`g` lines.
    game_messages: messages::Window,
    bold_messages: messages::Window,
    /// `CG_Obituary`'s "You killed" line.
    center_print: centerprint::CenterPrint,
    /// The `messagemode` line being typed: `lib.rs` edits it, the HUD
    /// draws it.
    pub chat_field: Option<ChatField>,
    /// `lib.rs`'s Tab handler holds it; `online_frame.rs` sends the `score`
    /// requests.
    pub scoreboard: Scoreboard,
    /// `UI_LoadGameTypes`' list, which names the board's game type.
    game_types: Vec<vcod_common::ui_menu::GameType>,
    player: PlayerHud,
    /// A mod's own `hud.menu` items.
    hud_menu: hudmenu::HudMenu,
    /// 1.5's match timeout banner.
    timeout: timeout::MatchTimeout,
    vote: vote::Vote,
    complaint: vote::Complaint,
    names: crosshair_names::CrosshairNames,
    /// The newest snapshot's `(clientNum, stats[5])` ([`Self::track_spawn`]);
    /// `None` from a gamestate or a restart until the next snapshot.
    spawn: Option<(i32, i32)>,
    /// A vote draw owes `player_talk`; `live_frame.rs` takes it.
    pub vote_sound: bool,
    /// The bob cvars the gun, sight and eye bobs read: the defaults, or a
    /// 1.5 server's through the 140/204 mirror. `live_frame.rs` keeps them.
    pub bob: vcod_common::pmove::BobCvars,
    /// The view last drawn, (pitch, yaw, roll) wire degrees: the refdef
    /// the next hit's kick is split along. `live_frame.rs` sets it each frame.
    pub drawn_view: Option<[f32; 3]>,
}

/// Per-frame inputs the composer's elements read from.
pub struct HudFrame<'a> {
    pub now: f64,
    pub screen_w: f32,
    pub screen_h: f32,
    pub configstrings: &'a [String],
    pub clients: &'a BTreeMap<u32, ClientState>,
    pub protocol: &'a Cod1Wire,
    /// Server-clock ms.
    pub server_time: i32,
    /// The serverTime of the snapshot the render clock interpolates from,
    /// retail's `cg.snap->serverTime`, which the crosshair's stance blend
    /// reads the eye's leg against.
    pub snap_time: i32,
    /// Ours in the newest snapshot, or the followed player's as it is drawn
    /// (`play::view::interpolated_ps`). The native HUD is drawn whoever it
    /// belongs to.
    pub ps: Option<&'a PlayerState>,
    /// `cg.snap`'s, whose hudelems draw (cgame 0x3001f920).
    pub snap_ps: Option<&'a PlayerState>,
    /// The newest snapshot's entities, for teammates on the compass.
    pub entities: &'a EntityMap<EntityState>,
    /// Our replay while predicting; its weapon, ammo, spread and stance stand
    /// in for the snapshot's.
    pub predicted: Option<&'a Predicted>,
    /// Configstring 7's defs, index = weapon number.
    pub weapons: &'a [Option<WeaponDef>],
    pub localized: &'a Localized,
    /// The camera's yaw in degrees, and its eye.
    pub view_yaw: f32,
    pub eye: [f32; 3],
    /// The drawn horizontal fov, degrees.
    pub fov: f32,
    /// An entity's current origin, for objectives placed on one and
    /// teammates on the compass.
    pub entity_origin: &'a dyn Fn(i32) -> Option<[f32; 3]>,
    /// The `weapon` of the gun `ps` rides, the entity `viewlocked_entNum`
    /// names, which picks the mounted reticle.
    pub turret_weapon: Option<usize>,
    /// United Offensive: the world yaw of the ridden vehicle's `tag_turret`.
    pub vehicle_turret_yaw: Option<f32>,
    /// A client cvar: a server `v`, else the 140/204 mirror. Mod `hud.menu`
    /// items read it.
    pub cvar: &'a dyn Fn(&str) -> Option<String>,
    /// The key text a command is bound to, `None` while unbound.
    pub bound_key: &'a dyn Fn(&str) -> Option<String>,
    pub draw: DrawToggles,
    /// The cgame's `cg_weaponSelect` (0x301cbb0c), `PlayInput::drawn_select`:
    /// the weapon name, the mode icon and the ammo count read it.
    pub weapon_select: u8,
    /// The gamestate's client number, the local client's.
    pub own_client: Option<u32>,
    /// Whom the drawn view points at ([`crosshair_names::scan`]).
    pub crosshair_client: Option<u32>,
    /// The server's `ip:port`, which the scoreboard's footer shows.
    pub server_address: Option<&'a str>,
    /// The server runs our cmds no more (`CmdRing::interrupted`).
    pub interrupted: bool,
}

/// `cg_drawCrosshair`, `cg_drawGun`, `cg_drawStatus` and `cg_drawCrosshairNames`, read as the
/// cgame's vmCvar integers, and `cg_hudAlpha` (docs/research/cod11-hud-protocol.md 9.1, 9.17).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawToggles {
    /// The weapon crosshair and the mounted gun's reticle.
    pub crosshair: bool,
    /// Off, the crosshair keeps a second centre up the sight.
    pub gun: bool,
    /// The `hud.menu` HUD (owner draws included) and the hudelems.
    pub status: bool,
    pub names: bool,
    pub alpha: f32,
}

impl DrawToggles {
    pub fn read(shell: &crate::console::shell::Shell) -> DrawToggles {
        DrawToggles {
            crosshair: shell.cvar_bool("cg_drawCrosshair"),
            gun: shell.cvar_bool("cg_drawGun"),
            status: shell.cvar_bool("cg_drawStatus"),
            // 0x30016f70 returns on a negative `cg_drawCrosshair` alone.
            names: shell.cvar_i32("cg_drawCrosshair") >= 0
                && shell.cvar_bool("cg_drawCrosshairNames"),
            alpha: shell.cvar_f32("cg_hudAlpha"),
        }
    }
}

impl Default for DrawToggles {
    fn default() -> Self {
        DrawToggles {
            crosshair: true,
            gun: true,
            status: true,
            names: true,
            alpha: 1.0,
        }
    }
}

impl Hud {
    pub fn new(fs: &Pk3Fs) -> Result<Hud, String> {
        Ok(Hud::with_fonts(UiFonts::load(fs)?, fs))
    }

    /// [`Hud::new`] over fonts already loaded.
    fn with_fonts(fonts: UiFonts, fs: &Pk3Fs) -> Hud {
        Hud {
            fonts,
            chat: Chat::new(),
            game_messages: messages::Window::new(messages::Kind::Game),
            bold_messages: messages::Window::new(messages::Kind::Bold),
            center_print: Default::default(),
            chat_field: None,
            scoreboard: Scoreboard::new(),
            game_types: vcod_common::ui_menu::game_types(fs),
            player: PlayerHud::default(),
            hud_menu: hudmenu::HudMenu::load(fs),
            timeout: timeout::MatchTimeout::default(),
            vote: vote::Vote::default(),
            complaint: vote::Complaint::default(),
            names: Default::default(),
            spawn: None,
            vote_sound: false,
            bob: Default::default(),
            drawn_view: None,
        }
    }

    /// A download reopened the search path. A font the new paks do not parse
    /// keeps the old one.
    pub fn reopen(&mut self, fs: &Pk3Fs) -> Result<(), String> {
        self.fonts = UiFonts::load(fs)?;
        self.hud_menu = hudmenu::HudMenu::load(fs);
        self.game_types = vcod_common::ui_menu::game_types(fs);
        Ok(())
    }

    /// Net does not filter `ServerCommand`; `Scoreboard::on_server_command`
    /// ignores anything but `b`. `CG_ServerCommand` (0x3002e0d0) localizes
    /// a chat line or a message through `loc` before it is kept.
    pub fn on_net_event(
        &mut self,
        ev: &NetEvent,
        now: f64,
        loc: &Localized,
        bound: &dyn Fn(&str) -> Option<String>,
    ) {
        let now_ms = (now * 1000.0) as i32;
        match ev {
            NetEvent::Chat { text, .. } => self.chat.push(&loc.message(text), now_ms),
            NetEvent::ServerCommand(tokens) => {
                self.scoreboard.on_server_command(tokens);
                let text = || {
                    bind_keys(
                        &loc.message(tokens.get(1).map_or("", String::as_str)),
                        bound,
                    )
                };
                match tokens.first().map(String::as_str) {
                    Some("a") => self.weapon_selected(),
                    Some("m") => self
                        .complaint
                        .on_command(tokens.get(1).map_or("", String::as_str), now_ms),
                    // `CG_MapRestart` (events doc 9.8); 1.5 and UO send
                    // `B` for the restart that drops `pers` (votes doc 5).
                    Some("n" | "B") => self.on_map_restart(now),
                    Some("e" | "f") => self.game_messages.push(&text(), now_ms),
                    Some("c" | "g") => self.bold_messages.push(&text(), now_ms),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// A line for the game message window, as the cgame's own prints there
    /// (0x300207b0, which the `e` and `f` commands also reach).
    pub fn game_message(&mut self, text: &str, now_ms: i32) {
        self.game_messages.push(text, now_ms);
    }

    #[cfg(test)]
    pub fn no_game_messages(&self) -> bool {
        self.game_messages.is_empty()
    }

    /// `cg_gameMessageWidth` and `cg_gameBoldMessageWidth`, read as the
    /// cgame's vmCvar integers each frame, for a window `vid_width` px wide
    /// ([`messages::line_width`]).
    pub fn set_message_widths(&mut self, game: i32, bold: i32, vid_width: u32) {
        self.game_messages.width = messages::line_width(game, vid_width);
        self.bold_messages.width = messages::line_width(bold, vid_width);
    }

    /// `cg_chatHeight` and `cg_chatTime` as this frame reads them, and
    /// whether the chat wraps as UO's does ([`chat::Rules`]).
    pub fn set_chat_rules(&mut self, rules: chat::Rules) {
        self.chat.set_rules(rules);
    }

    /// A weapon was selected: its name and the strip show again (0x30037f20).
    pub fn weapon_selected(&mut self) {
        self.player.weapon_name.select();
    }

    /// Whether a weapon-select bind is past `cg_weaponCycleDelay` ms from
    /// the weapon name's stamp, on the HUD's clock (snapshot server time).
    pub fn weapon_cycle_allowed(&self, delay_ms: i32) -> bool {
        self.player.weapon_name.cycle_allowed(delay_ms)
    }

    /// `CG_MapRestart`'s HUD words (0x3002ca60, events doc 9.8), and `cg.mapRestart`, so
    /// the next snapshot runs the respawn reset. The engine's own `n`/`B` case empties
    /// the message windows first (cod11-hud-protocol.md 1.1).
    fn on_map_restart(&mut self, now: f64) {
        self.game_messages.clear();
        self.bold_messages.clear();
        self.center_print.clear();
        self.complaint.clear();
        self.vote.on_map_restart();
        self.scoreboard.release(now);
        self.player.strip.reset();
        self.player.damage.clear();
        self.spawn = None;
    }

    /// The newest snapshot's `(clientNum, stats[5])`: a new pair, or any after
    /// a restart, is the respawn reset (`0x30028a70`, combat doc 17.1).
    pub fn track_spawn(&mut self, spawn: (i32, i32)) {
        if self.spawn.replace(spawn) != Some(spawn) {
            self.player.damage.clear();
            self.player.gun.respawn();
            self.player.weapon_name.select();
        }
    }

    /// A new gamestate, or leaving a server: CS 7 indices and the
    /// scoreboard change. The chat ring goes once the cgame loads
    /// ([`Self::restart_cgame`]).
    pub fn on_gamestate(&mut self) {
        // CL_InitCGame empties the message windows (cod11-hud-protocol.md 1.1).
        self.game_messages.clear();
        self.bold_messages.clear();
        self.center_print.clear();
        self.scoreboard.clear();
        self.player.strip.reset();
        self.timeout.on_gamestate();
        self.vote.on_gamestate();
        self.spawn = None;
    }

    /// A fresh cgame, on a map load, an in-game `vid_restart` or a disconnect:
    /// a gamestate's resets and the statics that go with the freed DLL
    /// (cod11-chat.md 3.2, cod11-front-end.md section 17, "The cgame restart").
    pub fn restart_cgame(&mut self) {
        self.on_gamestate();
        self.chat = Chat::new();
        self.player = PlayerHud::default();
        self.vote = vote::Vote::default();
        self.complaint = vote::Complaint::default();
        self.names = Default::default();
        self.vote_sound = false;
        self.drawn_view = None;
    }

    /// `EV_OBITUARY` to a kill line, and the drawn player's kill to a centre
    /// print (docs/research/cod11-hud-protocol.md 1, 1.1). An unknown victim
    /// drops the row, an unknown attacker leaves the victim alone on it.
    pub fn on_game_event(&mut self, ev: &GameEvent, f: &HudFrame) {
        if ev.event != EV_OBITUARY {
            return;
        }
        let ob = killfeed::decode_obituary(ev);
        if let Some((text, y)) = obituary_center_print(&ob, f) {
            self.center_print.print(&text, y, (f.now * 1000.0) as i32);
        }

        let resolve = |num: u32| -> Option<(String, [f32; 3])> {
            let client = f.clients.get(&num)?;
            let team = client.get(f.protocol, CsField::Team);
            let rgb = team_rgb(team, f.cvar);
            Some((killfeed::line_name(&client.name(f.protocol)), rgb))
        };

        let Some(victim) = resolve(ob.victim) else {
            return;
        };
        let attacker = ob.attacker.and_then(resolve);

        // The weapon's def by its configstring 7 index, as the rest of the
        // frame reads it.
        let def = usize::try_from(ob.weapon)
            .ok()
            .filter(|&w| w > 0)
            .and_then(|w| f.weapons.get(w))
            .and_then(Option::as_ref);
        let kill_icon = def.and_then(|d| d.kill_icon.as_deref());
        let icon_wide = kill_icon.is_some() && def.is_some_and(|d| d.wide_kill_icon);
        let uo = f.protocol.is_uo();
        let icon = killfeed::icon_for(&ob, kill_icon, uo);

        let line = messages::KillLine {
            attacker,
            icon,
            icon_wide,
            icon_flip: false,
            victim,
        };
        self.game_messages.push_kill(line, (f.now * 1000.0) as i32);
    }

    /// The shellshock's time left at this frame's clock, which scales the
    /// view weapon's turn sway ([`crate::play::shock::sway_scale`]), and its kick.
    pub fn set_shock(&mut self, shock: &crate::play::shock::ShockFrame) {
        self.player.gun.shock_left_ms = shock.left_ms;
        self.player.gun.shock_kick = shock.kick;
    }

    /// Steps the gun's aim once a frame, as `0x300371f0` does before the 2D pass (combat
    /// doc 17.4); `gun_kick` is this frame's spring. `None` for a spectator, a dead
    /// player (`0x30033d39`) and on a mounted gun (`0x30037210`..`0x30037274`).
    pub fn step_gun(
        &mut self,
        p: &Cod1Wire,
        ps: &PlayerState,
        predicted: Option<&Predicted>,
        (server_time, held): (i32, bool),
        weapons: &[Option<WeaponDef>],
        gun_kick: [f32; 2],
    ) -> Option<GunPose> {
        self.player.gun_pose = None;
        let (gun_ps, gun_ms) = gun_clock(p, ps, predicted, server_time, self.bob);
        let msec = self.player.gun.frametime(gun_ms, held);
        if !steps_gun(p, ps) {
            return None;
        }
        // A killcam's gun idles as it did for the man himself (cgame 0x3003739e).
        let gun_ms = gun_ms.wrapping_sub(ps.get(p, PsField::DeltaTime));
        let kick = self.player.damage.kick_on(gun_ms.wrapping_sub(server_time));
        let gun = &mut self.player.gun;
        gun.gun_kick = gun_kick;
        let def = weapons
            .get(usize::from(gun_ps.weapon))
            .and_then(Option::as_ref);
        self.player.gun_pose = gun.step(def, &gun_ps, gun_ms, kick, msec);
        self.player.gun_pose
    }

    /// This frame's quads from every element.
    pub fn build(&mut self, f: &HudFrame) -> Vec<HudQuad> {
        font::set_team_colours(f.protocol.team_colour_codes, f.cvar);
        let mut out = Vec::new();
        let screen = (f.screen_w, f.screen_h);
        // vcod's: `vc_widescreen 0` keeps the whole HUD in the 4:3 box.
        let edges = (f.cvar)("vc_widescreen").is_none_or(|c| vcod_common::text::atoi_msvc(&c) != 0);
        let v = hudelem::Virtual::with_edges(screen, edges);
        let view = f.ps.map(|ps| View::of(f.protocol, ps));
        let native = f.ps.filter(|_| view.is_some_and(View::native));
        let friends = native.map_or(Vec::new(), |ps| compass_friends(ps, f));
        let mut player = native.map(|ps| player_view(ps, &friends, f));
        // The order is the 2D pass's (cod11-hud-protocol.md 9.3).
        match &mut player {
            Some(player) => {
                let kick = crate::play::shock::unkicked(self.player.gun.shock_kick);
                player.gun_dir = self.player.gun_pose.map(|g| {
                    let [f, ..] = vcod_common::pmove::aim::angles_to_axis_msvc(g.angles);
                    (kick * glam::Vec3::from(f)).to_array()
                });
                self.player.reticles(player, f, &v, &mut out);
            }
            None => self.player.hidden(),
        }
        if view == Some(View::FreeSpectator) {
            spectator::label(f.protocol, &self.fonts, f.localized, &v, &mut out);
        }
        self.crosshair_name(f, &v, &mut out);
        if let Some(player) = &player {
            self.player.slot_strip(player, f, &self.fonts, &v, &mut out);
        }
        let intermission = view == Some(View::Intermission);
        let now_ms = (f.now * 1000.0) as i32;
        // The viewer's own team colours the chat strip and names.
        let team = f.ps.map_or(0, |ps| {
            let own = ps.get(f.protocol, PsField::ClientNum) as u32;
            f.clients
                .get(&own)
                .map_or(0, |c| c.get(f.protocol, CsField::Team))
        });
        // `CG_Draw2D` returns for intermission after the board: no chat, votes, messages or say
        // field.
        if !intermission {
            let rgb = f.protocol.is_v1().then(|| team_rgb(team, f.cvar));
            self.chat
                .build(&self.fonts, rgb, now_ms, &v.left(), &mut out);
        }
        if let Some(player) = &player {
            self.player
                .owner_draws(player, f, &self.fonts, &self.hud_menu, &v, &mut out);
        }
        // The 2D pass draws only the scoreboard at intermission, no hudelems
        // (cod11-hud-protocol.md 9.1).
        if let Some(ps) = f.snap_ps.filter(|_| f.draw.status && !intermission) {
            let elems: Vec<HudElem> = ps
                .arrays
                .hud_archived
                .iter()
                .chain(&ps.arrays.hud_current)
                .copied()
                .collect();
            hudelem::build(
                &elems,
                f.configstrings,
                &f.protocol.cs,
                f.localized,
                f.bound_key,
                &self.fonts,
                f.server_time,
                &v,
                &mut out,
            );
        }
        self.scoreboard.intermission = intermission;
        // While the board is up the cgame skips the spectator lines (0x300188b8), the
        // centre print, the message windows and the say field (0x300188e4).
        let board_up = self.build_scoreboard(f, &v, &mut out);
        let board_down = !board_up && !intermission;
        if let Some(ps) = f.ps.filter(|_| board_down) {
            let descriptive = (f.cvar)("cg_descriptiveText")
                .is_none_or(|c| vcod_common::text::atoi_msvc(&c) != 0);
            let followed = u32::try_from(ps.get(f.protocol, PsField::ClientNum)).ok();
            let name = followed
                .and_then(|n| f.clients.get(&n))
                .map(|c| c.name(f.protocol));
            let lines = spectator::lines(
                f.protocol,
                ps.get(f.protocol, PsField::PmFlags),
                descriptive,
                name.as_deref(),
                f.localized,
                f.bound_key,
            );
            spectator::build(&lines, &self.fonts, &v, &mut out);
        }
        // 1.1 sends the vote's end as server time, 1.5 and UO the ms left.
        let relative = !f.protocol.is_v1();
        self.vote
            .update(f.configstrings, f.protocol.cs.vote, relative, now_ms);
        self.timeout
            .update(f.configstrings, f.protocol.cs.match_timeout, now_ms);
        if !intermission {
            let voted =
                f.ps.is_some_and(|ps| ps.get(f.protocol, PsField::EFlags) & EF_VOTED != 0);
            let clock = if relative { now_ms } else { f.server_time };
            let name = |n: i32| {
                let c = f.clients.get(&u32::try_from(n).ok()?)?;
                Some(c.name(f.protocol))
            };
            let complaint = self.complaint.build(
                &self.fonts,
                f.localized,
                now_ms,
                &name,
                f.bound_key,
                &v.left(),
                &mut out,
            );
            self.vote_sound |= !complaint
                && self.vote.build(
                    &self.fonts,
                    f.localized,
                    clock,
                    voted,
                    f.bound_key,
                    &v.left(),
                    &mut out,
                );
            self.timeout
                .build(&self.fonts, f.localized, now_ms, &v, &mut out);
            if f.interrupted {
                connection_interrupted(&self.fonts, f, &v, &mut out);
            }
            // The second test's call draws the board over the first's (0x300188e4).
            self.build_scoreboard(f, &v, &mut out);
        }
        if board_down {
            let v = v.faded(f.draw.alpha);
            self.center_print.build(&self.fonts, now_ms, &v, &mut out);
            self.game_messages
                .build(&self.fonts, now_ms, &v.left(), &mut out);
            // UO 0x3001afe2; 1.1 and 1.5 take the window's own place.
            self.bold_messages.origin = f.protocol.is_uo().then_some((320.0, 150.0));
            self.bold_messages.build(&self.fonts, now_ms, &v, &mut out);
        }
        if let Some(field) = self.chat_field.as_ref().filter(|_| board_down) {
            chat::field(field, &self.fonts, f.localized, &v.left(), &mut out);
        }
        out
    }
}

impl Hud {
    /// Neither at the intermission nor for a dead player (0x3001885c, 0x30018887).
    fn crosshair_name(&mut self, f: &HudFrame, v: &Virtual, out: &mut Vec<HudQuad>) {
        const SCALE: f32 = 0.25;
        let p = f.protocol;
        let named =
            |ps: &&PlayerState| matches!(View::of(p, ps), View::Alive | View::FreeSpectator);
        let Some(ps) = f.ps.filter(|ps| f.draw.names && named(ps)) else {
            return;
        };
        self.names.update(f.crosshair_client, f.server_time);
        let client = |n: u32| {
            let c = f.clients.get(&n)?;
            Some((c.get(p, CsField::Team), c.name(p)))
        };
        let own = ps.get(p, PsField::ClientNum) as u32;
        let stats = [3, 4].map(|i| ps.arrays.stats[i]);
        if let Some((name, rgba)) = self.names.shown(f.server_time, own, stats, client) {
            let v = v.faded(f.draw.alpha);
            let style = font::TextStyle::SHADOWED;
            font::Pen::pick(&self.fonts, font::Slot::Default, SCALE, style, &v).text(
                &name,
                (345.0, 217.0),
                rgba,
                out,
            );
        }
    }
}

/// `CG_DrawDisconnect` (cgame 1.1 0x30015450; cod11-hud-protocol.md 9.16).
/// 1.1 spells the key with one R.
fn connection_interrupted(fonts: &UiFonts, f: &HudFrame, v: &Virtual, out: &mut Vec<HudQuad>) {
    let key = match f.protocol.is_v1() {
        true => "CGAME_CONNECTIONINTERUPTED",
        false => "CGAME_CONNECTIONINTERRUPTED",
    };
    let text = f.localized.message(key);
    let style = font::TextStyle::default();
    let pen = font::Pen::pick(fonts, font::Slot::Default, 1.0 / 3.0, style, v);
    let w = pen.width(&text) as i32;
    pen.text(&text, (((640 - w) / 2) as f32, 100.0), [1.0; 4], out);
    if f.server_time & 0x200 == 0 {
        out.push(v.quad(296.0, 416.0, 48.0, 48.0, [1.0; 4], "gfx/2d/net.tga"));
    }
}

impl Hud {
    /// The scoreboard while `+scores` is held, fading or in intermission.
    /// 1.5 and UO draw none while `timescale` is 0, a match timeout
    /// (1.5 cgame 0x3002cae0, UO 0x30037d90). True when drawn.
    fn build_scoreboard(&mut self, f: &HudFrame, v: &Virtual, out: &mut Vec<HudQuad>) -> bool {
        let paused = !f.protocol.is_v1()
            && (f.cvar)("timescale").is_some_and(|t| vcod_common::text::atoi_msvc(&t) == 0);
        if paused {
            return false;
        }
        let info = |key: &str| {
            f.configstrings
                .get(CS_SERVERINFO)
                .and_then(|si| vcod_common::net::info_value_for_key(si, key))
                .unwrap_or("")
        };
        // The game type's own name (its `.txt`), else what `g_gametype` says.
        let gametype = info("g_gametype");
        let gametype = self
            .game_types
            .iter()
            .find(|g| g.script.eq_ignore_ascii_case(gametype))
            .map_or(gametype, |g| g.name.as_str());
        let client = |n: u32| -> Option<(String, i32)> {
            let cs = f.clients.get(&n)?;
            Some((cs.name(f.protocol), cs.get(f.protocol, CsField::Team)))
        };
        let status_icon = |n: i32| {
            let slot = f.protocol.cs.slot(CsRange::StatusIcon, n)?;
            f.configstrings.get(slot).filter(|s| !s.is_empty()).cloned()
        };
        let view = scoreboard::BoardView {
            now: f.now,
            own_client: f.own_client,
            client: &client,
            cvar: f.cvar,
            fill_keys: &|s| bind_keys(s, f.bound_key),
            loc: f.localized,
            gametype,
            map: info("mapname"),
            hostname: info("sv_hostname"),
            address: f.server_address,
            status_icon: &status_icon,
            voice: &|_| None,
        };
        self.scoreboard.build(&view, &self.fonts, v, out)
    }
}

/// `CG_Obituary`'s centre print (0x3001d97f): the localized line and its y
/// when the drawn playerstate's client killed someone else. UO skips it
/// while following (docs/research/cod11-hud-protocol.md, "The centre print").
fn obituary_center_print(ob: &killfeed::Obituary, f: &HudFrame) -> Option<(String, i32)> {
    let ps = f.ps?;
    let attacker = ob.attacker?;
    if attacker == ob.victim || ps.get(f.protocol, PsField::ClientNum) as u32 != attacker {
        return None;
    }
    let uo = f.protocol.is_uo();
    if uo && ps.get(f.protocol, PsField::PmFlags) & PMF_FOLLOW != 0 {
        return None;
    }
    let victim = f.clients.get(&ob.victim)?;
    let team = |c: &ClientState| c.get(f.protocol, CsField::Team);
    let killer_team = team(f.clients.get(&attacker)?);
    let teammate = killer_team != 0 && killer_team == team(victim);
    let msg = centerprint::obituary_message(&victim.name(f.protocol), teammate);
    let y = if uo {
        centerprint::OBITUARY_Y_UO
    } else {
        centerprint::OBITUARY_Y
    };
    Some((bind_keys(&f.localized.message(&msg), f.bound_key), y))
}

/// `0x3002a810`: `g_TeamColor_Axis` (team 1) or `_Allies` (2) read
/// `"%f %f %f"` and clamped to 0..1, the stock colour while unset; white
/// for any other team.
pub(crate) fn team_rgb(team: i32, cvar: &dyn Fn(&str) -> Option<String>) -> [f32; 3] {
    let (name, stock) = match team {
        1 => ("g_TeamColor_Axis", [1.0, 0.5, 0.5]),
        2 => ("g_TeamColor_Allies", [0.5, 0.5, 1.0]),
        _ => return [1.0; 3],
    };
    let Some(s) = cvar(name).filter(|s| !s.trim().is_empty()) else {
        return stock;
    };
    let mut c = [0.0; 3];
    for (slot, f) in c.iter_mut().zip(s.split_whitespace()) {
        *slot = vcod_common::text::cvar_float(f);
    }
    c.map(|v| fguard::clamp(v, 0.0, 1.0))
}

/// The sine of the server's clock, `k` radians a ms. In f64: an f32 of a
/// server up for ten days steps by 64 ms.
pub(crate) fn wave(now_ms: i32, k: f32) -> f32 {
    (f64::from(now_ms) * f64::from(k)).sin() as f32
}

/// A line being typed after `messagemode` (`say`) or `messagemode2`
/// (`say_team`).
#[derive(Default)]
pub struct ChatField {
    pub team: bool,
    pub text: String,
}

impl ChatField {
    /// What the field shows, in every game: the longest end of the text
    /// narrower than the field (`Field_AdjustScroll`, cod11-chat.md 4).
    /// `width` measures in 640 grid units.
    pub fn shown(&self, width: impl Fn(&str) -> f32) -> &str {
        let field = if self.team { 543.0 } else { 588.0 };
        let mut ends = self.text.char_indices().map(|(at, _)| &self.text[at..]);
        ends.find(|end| width(end) < field).unwrap_or("")
    }
}

/// The cgame's `[{command}]` pass (1.1 0x300229b0): only the first is filled,
/// by its key text (`bound`, 0x30046940), the brackets kept. An unbound command
/// or a result past 1023 bytes leaves the text as written.
pub fn bind_keys(text: &str, bound: &dyn Fn(&str) -> Option<String>) -> String {
    let b = text.as_bytes();
    // The scan stops with fewer than five bytes left from the `[`.
    let Some(open) = (0..b.len().saturating_sub(4)).find(|&i| b[i] == b'[' && b[i + 1] == b'{')
    else {
        return text.to_string();
    };
    let Some(close) = (open..b.len() - 1).find(|&j| b[j] == b'}' && b[j + 1] == b']') else {
        return text.to_string();
    };
    let Some(keys) = text.get(open + 2..close).and_then(bound) else {
        return text.to_string();
    };
    let out = format!("{}{keys}{}", &text[..=open], &text[close + 1..]);
    if out.len() > 1023 {
        log::info!("String too long to add key binding: {text}");
        return text.to_string();
    }
    out
}

/// The cgame's bind table (1.1 0x3006f150, 1.5 0x30071150, UO 0x3008adb8, 24-byte rows): the only
/// commands its key lookup (0x30046860) names. 1.5 has `messagesquad` for `messagemode4`.
pub fn bind_commands(p: &Cod1Wire) -> impl Iterator<Item = &'static str> {
    const UO_ONLY: [&str; 5] = [
        "mp_quickmap",
        "mp_purchase",
        "weaponslot satchel",
        "weaponslot binocular",
        "+sprint",
    ];
    let (v1, uo) = (p.is_v1(), p.is_uo());
    (BIND_COMMANDS_UO.iter().copied())
        .filter(move |c| uo || !UO_ONLY.contains(c))
        .map(move |c| match c {
            "messagemode4" if !v1 && !uo => "messagesquad",
            c => c,
        })
}

#[rustfmt::skip]
pub const BIND_COMMANDS_UO: &[&str] = &[
    "+scores", "+speed", "+forward", "+back", "+moveleft", "+moveright", "+moveup",
    "+movedown", "+left", "+right", "+strafe", "+lookup", "+lookdown", "+mlook",
    "centerview", "+attack", "weapprev", "weapnext", "weapalt", "scoresUp", "scoresDown",
    "messagemode", "messagemode2", "messagemode3", "messagemode4", "+activate", "+reload",
    "help", "+leanleft", "+leanright", "vote yes", "vote no", "mp_QuickMessage",
    "mp_quickmap", "mp_purchase", "weaponslot primary", "weaponslot primaryb",
    "weaponslot pistol", "weaponslot grenade", "weaponslot smokegrenade", "weaponslot satchel",
    "weaponslot binocular", "+melee", "+prone", "lowerstance", "raisestance", "togglecrouch",
    "toggleprone", "goprone", "gocrouch", "+gostand", "toggle cl_run", "+sprint", "screenshot",
    "screenshotJPEG",
];

/// What the drawn playerstate's `pm_type` makes of the view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    /// Below 4, a follower's copy of its target included.
    Alive,
    FreeSpectator,
    Intermission,
    Dead,
}

impl View {
    fn of(p: &Cod1Wire, ps: &PlayerState) -> View {
        match ps.get(p, PsField::PmType) {
            PM_SPECTATOR => View::FreeSpectator,
            PM_INTERMISSION => View::Intermission,
            t if t < PM_DEAD => View::Alive,
            _ => View::Dead,
        }
    }

    /// Whether the menu HUD draws.
    fn native(self) -> bool {
        matches!(self, View::Alive | View::Dead)
    }
}

/// `0x300371f0`'s gates on the drawn playerstate: spectator or intermission,
/// dead (or `cg_thirdPerson`, which CoD1 lacks here), or a mounted gun (combat
/// doc 17.4).
fn steps_gun(p: &Cod1Wire, ps: &PlayerState) -> bool {
    View::of(p, ps) == View::Alive && ps.get(p, PsField::EFlags) & EF_MOUNTED == 0
}

/// The playerstate the gun's aim and the damage kick run on, and its clock: the
/// replay at its own, or `ps` at the render clock
/// (`play::view::interpolated_ps`). Retail runs both on whichever it draws.
fn gun_clock(
    p: &Cod1Wire,
    ps: &PlayerState,
    predicted: Option<&Predicted>,
    server_time: i32,
    bob: vcod_common::pmove::BobCvars,
) -> (vcod_common::pmove::PlayerState, i32) {
    let (mut gun_ps, ms) = match predicted {
        Some(pred) => (pred.ps, pred.command_time),
        None => (
            vcod_common::pmove::predict::from_wire(p, ps, None).ps,
            server_time,
        ),
    };
    gun_ps.bob = bob;
    (gun_ps, ms)
}

impl Hud {
    /// `CG_TransitionPlayerState`'s damage half (`0x30028d2c`, `0x3002fc5e`), drawn or not, along
    /// last frame's [`Self::drawn_view`]; nothing from a spawn before [`Self::track_spawn`]'s.
    /// `server_time` is `cg.time`, `snap_time` stamps the kick (`0x30028a58`).
    pub fn feed_damage(
        &mut self,
        p: &Cod1Wire,
        ps: &PlayerState,
        server_time: i32,
        snap_time: i32,
    ) {
        if self.spawn != Some((ps.get(p, PsField::ClientNum), ps.arrays.stats[5])) {
            return;
        }
        let view = self.drawn_view.unwrap_or_else(|| ps.viewangles(p));
        let fb = DamageFeedback::from_ps(p, ps);
        let _ = self.player.damage.feed(fb, view, server_time, snap_time);
    }

    /// The damage kick and the sight's walk bob on the drawn view, wire
    /// degrees: `CG_OffsetFirstPersonView`'s first adds (cgame `0x30032b58`,
    /// combat doc 15.5). `predicted` is the replay when `ps` is ours.
    pub fn view_kick(
        &mut self,
        p: &Cod1Wire,
        ps: &PlayerState,
        predicted: Option<&Predicted>,
        server_time: i32,
        weapons: &[Option<WeaponDef>],
    ) -> [f32; 3] {
        if !View::of(p, ps).native() {
            return [0.0; 3];
        }
        let (gun_ps, gun_ms) = gun_clock(p, ps, predicted, server_time, self.bob);
        let kick = self.player.damage.kick_on(gun_ms.wrapping_sub(server_time));
        let def = weapons
            .get(usize::from(gun_ps.weapon))
            .and_then(Option::as_ref);
        let aim = vcod_common::pmove::aim::view_angles;
        let mut out = aim(&gun_ps, def, &kick, gun_ms);
        // 1.5's sight bob (0x30013cd0) skips a mounted gun; 1.1's does not.
        if !p.is_v1() && !p.is_uo() && ps.get(p, PsField::EFlags) & EF_MOUNTED != 0 {
            let bob = aim(&gun_ps, def, &Default::default(), gun_ms);
            for (o, b) in out.iter_mut().zip(bob) {
                *o -= b;
            }
        }
        out
    }

    /// The walk bob on the eye, after the kick (`aim::eye_bob`); none on a
    /// mounted gun (cgame 0x30032bb4). `view` is the kicked view, wire degrees.
    /// The caller skips intermission.
    pub fn eye_bob(
        &self,
        p: &Cod1Wire,
        ps: &PlayerState,
        predicted: Option<&Predicted>,
        server_time: i32,
        view: [f32; 3],
    ) -> glam::Vec3 {
        if ps.get(p, PsField::EFlags) & EF_MOUNTED != 0 {
            return glam::Vec3::ZERO;
        }
        let (gun_ps, _) = gun_clock(p, ps, predicted, server_time, self.bob);
        vcod_common::pmove::aim::eye_bob(&gun_ps, view)
    }
}

/// The teammates of `ps`'s client the snapshot shows, live `ET_PLAYER`
/// entities on its team, and the one `iCompassFriendInfo` names. None while
/// that client is a spectator or on no team.
fn compass_friends(ps: &PlayerState, f: &HudFrame) -> Vec<Sighting> {
    let p = f.protocol;
    let team = |num: u32| f.clients.get(&num).map(|c| c.get(p, CsField::Team));
    let own = ps.get(p, PsField::ClientNum) as u32;
    let Some(our_team) = team(own).filter(|t| !matches!(t, 0 | 3)) else {
        return Vec::new();
    };
    let mut out: Vec<Sighting> = f
        .entities
        .iter()
        .filter(|&(&num, ent)| {
            num < 64
                && ent.get(p, EsField::EType) == crate::entities::ET_PLAYER
                && ent.get(p, EsField::EFlags) & EF_DEAD == 0
                && team(num) == Some(our_team)
        })
        .map(|(&num, ent)| {
            let origin = (f.entity_origin)(num as i32).unwrap_or_else(|| ent.origin(p));
            Sighting {
                client: num,
                at: friends::Mark::At([origin[0], origin[1]]),
                yaw: ent.angles(p)[1],
                pinged: ent.get(p, EsField::EFlags) & friends::EF_PING != 0,
            }
        })
        .collect();
    let pinged = ps.get(p, PsField::EFlags) & friends::PS_EF_FRIEND_PING != 0;
    let info = ps.get(p, PsField::ICompassFriendInfo);
    out.extend(friends::decode_friend_info(info, ps.origin(p), pinged));
    out
}

/// The native HUD's inputs off `ps`, with the replay's fields in place of
/// the snapshot's where `f.predicted` has them.
fn player_view<'a>(
    ps: &'a PlayerState,
    friends: &'a [Sighting],
    f: &HudFrame<'a>,
) -> PlayerView<'a> {
    let int = |name: PsField| ps.get(f.protocol, name);
    let mut eflags = int(PsField::EFlags);
    let (weapon, ammo, ammoclip, aim_spread_scale, spread_stance, ads_frac) = match f.predicted {
        Some(pred) => {
            let s = &pred.ps;
            eflags &= !(EF_CROUCH | EF_PRONE);
            eflags |= match s.stance {
                Stance::Stand => 0,
                Stance::Crouch => EF_CROUCH,
                Stance::Prone => EF_PRONE,
            };
            (
                usize::from(s.weapon),
                &s.ammo[..],
                &s.ammoclip[..],
                s.aim_spread_scale,
                SpreadStance::of(s, pred.command_time, f.snap_time),
                s.weapon_pos_frac,
            )
        }
        None => {
            let pm_flags = int(PsField::PmFlags);
            let lerp_time = int(PsField::ViewHeightLerpTime);
            let stance = SpreadStance {
                prone: pm_flags & PMF_PRONE != 0,
                ducked: pm_flags & PMF_DUCKED != 0,
                view_height: ps.get_f32(f.protocol, PsField::ViewHeightCurrent),
                // A signed byte on the wire, which reads back unsigned.
                lerp_target: f32::from(int(PsField::ViewHeightLerpTarget) as u8 as i8),
                lerp_down: int(PsField::ViewHeightLerpDown) != 0,
                dive: pm_flags & PMF_PRONE_DIVE != 0,
                into_leg_ms: (lerp_time != 0).then(|| f.snap_time.wrapping_sub(lerp_time)),
            };
            (
                int(PsField::Weapon) as usize,
                &ps.arrays.ammo[..],
                &ps.arrays.ammoclip[..],
                ps.get_f32(f.protocol, PsField::AimSpreadScale),
                stance,
                ps.get_f32(f.protocol, PsField::FWeaponPosFrac),
            )
        }
    };
    let held = match f.predicted {
        Some(pred) => pred.ps.weapons_held,
        None => ps.weapon_bits(f.protocol, PsField::WEAPONS),
    };
    // The name and icon read a carried selection (0x30023c30), the count any
    // (0x30025ab0). `count` is the highest number, so the last never qualifies.
    let select = usize::from(f.weapon_select);
    let count = f.weapons.len().saturating_sub(1);
    let name_weapon = if select < count.min(64) && held & 1 << select != 0 {
        select
    } else {
        weapon
    };
    let own_view = int(PsField::PmFlags) & vcod_common::net::flags::PMF_OWN_VIEW != 0;
    let ammo_weapon = if own_view && select < count {
        select
    } else {
        weapon
    };
    PlayerView {
        client_num: int(PsField::ClientNum),
        health: ps.health(),
        max_health: ps.max_health(),
        eflags,
        weapon: f.weapons.get(weapon).and_then(Option::as_ref),
        weapon_index: weapon,
        name_weapon: f.weapons.get(name_weapon).and_then(Option::as_ref),
        ammo_weapon: f.weapons.get(ammo_weapon).and_then(Option::as_ref),
        turret: f.turret_weapon.and_then(|w| f.weapons.get(w)?.as_ref()),
        ammo,
        ammoclip,
        weapon_state: match f.predicted {
            Some(pred) => pred.ps.weaponstate,
            None => int(PsField::Weaponstate) as u8,
        },
        grenade_ms: match f.predicted {
            Some(pred) => pred.ps.grenade_time_left_ms,
            None => i32::from(int(PsField::GrenadeTimeLeft) as u16 as i16),
        },
        aim_spread_scale,
        spread_stance,
        ads_frac,
        view_yaw: f.view_yaw,
        eye: f.eye,
        fov: (
            f.fov,
            crate::camera::fov_y(f.fov, f.screen_w / f.screen_h.max(1.0)),
        ),
        gun_dir: None,
        objectives: &ps.arrays.objectives,
        friends,
        alive: View::of(f.protocol, ps) == View::Alive,
        cursor_hint: int(PsField::ServerCursorHint),
        // Playerstate fields arrive unsigned; retail's -1 is 255.
        cursor_hint_string: i32::from(int(PsField::ServerCursorHintString) as u8 as i8),
        // The cgame reads it off the playerstate it predicts.
        prone_blocked: f
            .predicted
            .map_or(int(PsField::PmFlags) & PMF_PRONE_BLOCKED != 0, |pred| {
                pred.ps.prone_blocked
            }),
        selected: f.weapon_select,
        slots: match f.predicted {
            Some(pred) => pred.ps.weapon_slots,
            None => {
                let mut slots = [0u8; 8];
                slots[..4].copy_from_slice(&int(PsField::Weaponslots0).to_le_bytes());
                slots[4..].copy_from_slice(&int(PsField::Weaponslots4).to_le_bytes());
                slots
            }
        },
        held,
        uo: f.protocol.is_uo().then(|| uo_view(ps, eflags, f)),
    }
}

/// United Offensive's playerstate and vehicle reads for the native HUD
/// (docs/research/coduo-diff.md section 15).
fn uo_view(ps: &PlayerState, eflags: i32, f: &HudFrame) -> uo::UoView {
    use vcod_common::net::flags::{
        EF_IN_VEHICLE_V22, EF_POPPED_OUT_V22, ET_VEHICLE_V22, PMF_SPRINT_V22,
    };
    let p = f.protocol;
    let int = |name: PsField| ps.get(p, name);
    let seat = (eflags & EF_IN_VEHICLE_V22 != 0 && eflags & EF_POPPED_OUT_V22 == 0)
        .then(|| {
            let num = u32::try_from(int(PsField::ViewlockedEntNum)).ok()?;
            let ent = f
                .entities
                .get(&num)
                .filter(|e| e.get(p, EsField::EType) == ET_VEHICLE_V22)?;
            Some(uo::Seat {
                pos: int(PsField::VehPos),
                kind: int(PsField::VehType),
                vehicle_kind: ent.get(p, EsField::SurfType),
                body_yaw: ent.angles(p)[1],
                turret_yaw: f.vehicle_turret_yaw,
                seats_taken: ent.get(p, EsField::AnimMovetype),
            })
        })
        .flatten();
    uo::UoView {
        sprinting: int(PsField::PmFlags) & PMF_SPRINT_V22 != 0,
        fatigue: ps.get_f32(p, PsField::FatigueScale),
        seat,
        vehicles: compass_vehicles(ps, f),
        objective_from: (eflags & EF_IN_VEHICLE_V22 != 0)
            .then(|| (f.entity_origin)(int(PsField::ViewlockedEntNum)))
            .flatten(),
    }
}

/// `CG_PLAYER_COMPASS_TANKS`' feed (uo cgame 0x30016c00): every vehicle a
/// teammate drives, by its slot in the vehicle pool (`attackerEntityNum`), and
/// the one `iCompassTankInfo` packs. Nothing off a team.
fn compass_vehicles(ps: &PlayerState, f: &HudFrame) -> Vec<uo::VehicleSighting> {
    use vcod_common::net::flags::ET_VEHICLE_V22;
    let p = f.protocol;
    let team = |num: i32| {
        f.clients
            .get(&u32::try_from(num).ok()?)
            .map(|c| c.get(p, CsField::Team))
    };
    let own = ps.get(p, PsField::ClientNum);
    let Some(our_team) = team(own).filter(|t| !matches!(t, 0 | 3)) else {
        return Vec::new();
    };
    let mut out: Vec<_> = f
        .entities
        .iter()
        .filter_map(|(&num, ent)| {
            let int = |name: EsField| ent.get(p, name);
            let driver = int(EsField::OtherEntityNum);
            let slot = u32::try_from(int(EsField::AttackerEntityNum)).ok()?;
            (int(EsField::EType) == ET_VEHICLE_V22
                && driver != 0x3ff
                && driver != own
                && team(driver) == Some(our_team))
            .then_some(())?;
            let origin = (f.entity_origin)(num as i32).unwrap_or_else(|| ent.origin(p));
            let kind = int(EsField::SurfType);
            // A flak gun (type 5) points its turret.
            let yaw = match kind {
                5 => ent.get_f32(p, EsField::Angles2_1),
                _ => ent.angles(p)[1],
            };
            Some(uo::VehicleSighting {
                slot,
                at: friends::Mark::At([origin[0], origin[1]]),
                yaw,
                kind: Some(kind),
            })
        })
        .collect();
    out.extend(uo::decode_tank_info(
        ps.get(p, PsField::ICompassTankInfo),
        ps.origin(p),
    ));
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::hud::killfeed::tests::ev;
    use vcod_common::net::flags::TEAM_SPECTATOR;
    use vcod_common::net::protocol::{CS_LAYOUT_V1, PROTOCOL_V6, PROTOCOL_V22};

    /// 0x300229b0.
    #[test]
    fn bind_keys_fills_the_first_bound_command() {
        let bound = |c: &str| match c {
            "+activate" => Some("F".to_string()),
            "vote yes" => Some("F1 or Y".to_string()),
            _ => None,
        };
        assert_eq!(
            bind_keys("Press [{+activate}] to plant", &bound),
            "Press [F] to plant"
        );
        assert_eq!(bind_keys("[{vote yes}] Yes", &bound), "[F1 or Y] Yes");
        assert_eq!(
            bind_keys("[{+activate}] and [{+activate}]", &bound),
            "[F] and [{+activate}]",
            "only the first"
        );
        assert_eq!(
            bind_keys("[{+melee}] then [{+activate}]", &bound),
            "[{+melee}] then [{+activate}]",
            "an unbound first one ends the pass"
        );
        assert_eq!(bind_keys("[{+activate", &bound), "[{+activate");
        assert_eq!(bind_keys("x[{}]", &bound), "x[{}]");
    }

    /// 1.1 0x3006f150, 1.5 0x30071150, UO 0x3008adb8.
    #[test]
    fn each_game_names_the_keys_of_its_own_commands() {
        let names = |p| {
            ["messagemode4", "messagesquad", "+sprint"]
                .map(|cmd| bind_commands(p).any(|c| c == cmd))
        };
        assert_eq!(names(&PROTOCOL_V1), [true, false, false]);
        assert_eq!(names(&PROTOCOL_V6), [false, true, false]);
        assert_eq!(names(&PROTOCOL_V22), [true, false, true]);
    }

    #[test]
    fn a_pulse_stays_smooth_on_a_server_up_for_ten_days() {
        for k in [0.006_666_667, 0.006_283_185 * 1.7] {
            let largest = (864_000_000..864_001_000)
                .map(|now| (wave(now + 1, k) - wave(now, k)).abs())
                .fold(0.0, f32::max);
            assert!((0.005..0.02).contains(&largest), "{largest}");
        }
    }

    #[test]
    fn team_colour_reads_the_cvar_and_clamps() {
        let cvar = |n: &str| match n {
            "g_TeamColor_Axis" => Some("1 0.5 2".to_string()),
            _ => None,
        };
        assert_eq!(team_rgb(1, &cvar), [1.0, 0.5, 1.0]);
        assert_eq!(team_rgb(2, &cvar), [0.5, 0.5, 1.0], "the stock colour");
        assert_eq!(team_rgb(3, &cvar), [1.0; 3]);
    }
    use vcod_common::net::msg::hud_field as msg_field;
    use vcod_common::net::protocol::PROTOCOL_V1;

    static NO_ENTITIES: EntityMap<EntityState> = EntityMap::new();

    #[test]
    fn the_gun_holds_still_dead_spectating_or_mounted() {
        let p = &PROTOCOL_V1;
        let steps = |pm_type, e_flags| {
            let mut ps = PlayerState::null(p);
            ps.set(p, PsField::PmType, pm_type);
            ps.set(p, PsField::EFlags, e_flags);
            steps_gun(p, &ps)
        };
        assert!(steps(0, 0) && steps(1, 0));
        for pm_type in [4, 5, 6, 7] {
            assert!(!steps(pm_type, 0), "pm_type {pm_type}");
        }
        assert!(!steps(0, 0x4000) && !steps(0, 0x8000));
    }

    /// A HUD over in-memory fonts and no paks: no `hud.menu`, no game
    /// types. The state a HUD keeps across frames needs nothing more.
    pub(crate) fn bare_hud() -> Hud {
        Hud {
            hud_menu: hudmenu::tests::stock_menu(false),
            ..Hud::with_fonts(hudelem::tests::test_fonts(), &Pk3Fs::empty())
        }
    }

    pub(super) fn frame<'a>(
        ps: &'a PlayerState,
        predicted: Option<&'a Predicted>,
        loc: &'a Localized,
        clients: &'a BTreeMap<u32, ClientState>,
    ) -> HudFrame<'a> {
        HudFrame {
            now: 0.0,
            screen_w: 640.0,
            screen_h: 480.0,
            configstrings: &[],
            clients,
            protocol: &PROTOCOL_V1,
            server_time: 0,
            snap_time: 0,
            ps: Some(ps),
            snap_ps: Some(ps),
            entities: &NO_ENTITIES,
            predicted,
            weapons: &[],
            localized: loc,
            view_yaw: 0.0,
            eye: [0.0; 3],
            fov: 80.0,
            entity_origin: &|_| None,
            turret_weapon: None,
            vehicle_turret_yaw: None,
            cvar: &|_| None,
            bound_key: &|_| None,
            draw: DrawToggles::default(),
            weapon_select: 0,
            own_client: None,
            crosshair_client: None,
            server_address: None,
            interrupted: false,
        }
    }

    /// 0x30023c30.
    #[test]
    fn the_weapon_name_shows_the_held_selection() {
        let p = &PROTOCOL_V1;
        let mut ps = PlayerState::null(p);
        let mut set = |name: &str, v: i32| {
            ps.fields[PlayerState::field_index(p, name).expect(name)] = v;
        };
        set("weapon", 1);
        set("weapons[0]", 0b10110);
        let def = |name: &str| {
            Some(WeaponDef {
                display_name: name.into(),
                ..Default::default()
            })
        };
        let weapons = [None, def("rifle"), def("pistol"), def("grenade"), def("mg")];
        let (loc, clients) = (Localized::default(), BTreeMap::new());
        let named = |select: u8| {
            let f = HudFrame {
                weapons: &weapons,
                weapon_select: select,
                ..frame(&ps, None, &loc, &clients)
            };
            let v = player_view(&ps, &[], &f);
            assert_eq!(v.weapon.map(|d| d.display_name.as_str()), Some("rifle"));
            v.name_weapon.map(|d| d.display_name.clone())
        };
        assert_eq!(named(0).as_deref(), Some("rifle"));
        assert_eq!(named(2).as_deref(), Some("pistol"));
        assert_eq!(named(3).as_deref(), Some("rifle"), "not held");
        assert_eq!(named(4).as_deref(), Some("rifle"), "the last weapon");
    }

    /// 0x30025ab0.
    #[test]
    fn the_ammo_count_reads_the_selection_from_our_own_view() {
        let p = &PROTOCOL_V1;
        let mut ps = PlayerState::null(p);
        let mut set = |name: &str, v: i32| {
            ps.fields[PlayerState::field_index(p, name).expect(name)] = v;
        };
        set("weapon", 1);
        set("weapons[0]", 0b10);
        let def = |name: &str| {
            Some(WeaponDef {
                display_name: name.into(),
                ..Default::default()
            })
        };
        let weapons = [None, def("rifle"), def("pistol"), def("grenade")];
        let (loc, clients) = (Localized::default(), BTreeMap::new());
        let counted = |ps: &PlayerState, select: u8| {
            let f = HudFrame {
                weapons: &weapons,
                weapon_select: select,
                ..frame(ps, None, &loc, &clients)
            };
            let v = player_view(ps, &[], &f);
            v.ammo_weapon.map(|d| d.display_name.clone())
        };
        assert_eq!(counted(&ps, 2).as_deref(), Some("rifle"), "a follower");
        let mut own = ps.clone();
        own.fields[PlayerState::field_index(p, "pm_flags").unwrap()] =
            vcod_common::net::flags::PMF_OWN_VIEW;
        assert_eq!(counted(&own, 2).as_deref(), Some("pistol"), "not carried");
        assert_eq!(
            counted(&own, 3).as_deref(),
            Some("rifle"),
            "the last weapon"
        );
        assert_eq!(counted(&own, 0), None);
    }

    #[test]
    fn the_replay_stands_in_for_the_snapshot_weapon_fields() {
        let p = &PROTOCOL_V1;
        let mut ps = PlayerState::null(p);
        let mut set = |name: &str, v: i32| {
            ps.fields[PlayerState::field_index(p, name).expect(name)] = v;
        };
        set("eFlags", 0x10);
        set("aimSpreadScale", 200f32.to_bits() as i32);
        set("serverCursorHintString", 255);
        set("pm_flags", 0x5);
        set("viewHeightCurrent", 30f32.to_bits() as i32);
        set("viewHeightLerpTarget", 11);
        set("viewHeightLerpDown", 1);
        set("viewHeightLerpTime", 1000);
        set("weaponstate", 5);
        set("grenadeTimeLeft", 0xffff);
        ps.arrays.ammoclip[10] = 5;
        let mut pred = Predicted {
            ps: vcod_common::pmove::PlayerState::spawn(glam::Vec3::ZERO, 0.0),
            pm_type: 0,
            delta_angles: [0; 3],
            command_time: 0,
            view_lerp_start: 0,
            ring: Default::default(),
            respawned: false,
        };
        pred.ps.ammoclip[10] = 4;
        pred.ps.aim_spread_scale = 50.0;
        pred.ps.stance = Stance::Crouch;
        pred.ps.weaponstate = 10;
        pred.ps.grenade_time_left_ms = 3500;
        let (loc, clients) = (Localized::default(), BTreeMap::new());

        let snap = player_view(
            &ps,
            &[],
            &HudFrame {
                snap_time: 1100,
                ..frame(&ps, None, &loc, &clients)
            },
        );
        assert_eq!(
            snap.spread_stance,
            SpreadStance {
                prone: true,
                ducked: false,
                view_height: 30.0,
                lerp_target: 11.0,
                lerp_down: true,
                dive: true,
                into_leg_ms: Some(100),
            }
        );
        assert_eq!(
            (snap.ammoclip[10], snap.aim_spread_scale, snap.eflags),
            (5, 200.0, 0x10)
        );
        assert_eq!((snap.weapon_state, snap.grenade_ms), (5, -1));
        assert_eq!(snap.cursor_hint_string, -1, "retail's -1 arrives as 255");
        assert_eq!(snap.fov, (80.0, crate::camera::fov_y(80.0, 640.0 / 480.0)));

        let own = player_view(&ps, &[], &frame(&ps, Some(&pred), &loc, &clients));
        assert_eq!(
            (own.ammoclip[10], own.aim_spread_scale, own.eflags),
            (4, 50.0, 0x10 | EF_CROUCH)
        );
        assert_eq!((own.weapon_state, own.grenade_ms), (10, 3500));

        // A hostile lerp time wraps as retail's int does.
        ps.fields[PlayerState::field_index(p, "viewHeightLerpTime").unwrap()] = i32::MIN;
        let wrapped = player_view(
            &ps,
            &[],
            &HudFrame {
                snap_time: i32::MAX,
                ..frame(&ps, None, &loc, &clients)
            },
        );
        assert_eq!(wrapped.spread_stance.into_leg_ms, Some(-1));
    }

    #[test]
    fn the_native_hud_draws_for_any_player_view_and_hudelems_but_at_intermission() {
        // At 600 lines only the free flight's label draws in it.
        let label = "label font".to_string();
        let mut hud = bare_hud();
        hud.fonts.bold = font::tests::named(&label);
        let mut ps = PlayerState::null(&PROTOCOL_V1);
        let mut bar = HudElem::default();
        bar.set(msg_field::TYPE, 3);
        bar.set(msg_field::SHADER, 1);
        bar.set(msg_field::WIDTH, 10);
        bar.set(msg_field::HEIGHT, 10);
        bar.set(msg_field::COLOR, -1);
        ps.arrays.hud_current.push(bar);
        let mut cs = vec![String::new(); CS_LAYOUT_V1.shaders() + 2];
        // A name nothing else draws: the scoreboard draws `white`.
        cs[CS_LAYOUT_V1.shaders() + 1] = "hudelem_bar".into();
        let loc = Localized::default();
        let field = |n: &str| PlayerState::field_index(&PROTOCOL_V1, n).expect(n);
        let clients = BTreeMap::new();
        let mut drawn = |pm: i32, pm_flags: i32| -> Vec<String> {
            ps.fields[field("pm_type")] = pm;
            ps.fields[field("pm_flags")] = pm_flags;
            let f = HudFrame {
                configstrings: &cs,
                screen_w: 800.0,
                screen_h: 600.0,
                ..frame(&ps, None, &loc, &clients)
            };
            let drawn: Vec<String> = hud
                .build(&f)
                .into_iter()
                .map(|q| q.texture.to_string())
                .collect();
            let images = hud.level_images(&PROTOCOL_V1, &cs, &[], &|_| None);
            for t in &drawn {
                assert!(images.contains(t), "{t} is read in play");
            }
            drawn
        };
        let native = |t: &[String]| t.iter().any(|t| t.contains("health_back"));

        // A free-flying spectator: his label and hudelems. The intermission: neither.
        let bar = |t: &[String]| t.iter().any(|t| t == "hudelem_bar");
        let t = drawn(4, 0);
        assert!(bar(&t) && !native(&t) && t.contains(&label));
        let t = drawn(5, 0);
        assert!(!bar(&t) && !native(&t) && !t.contains(&label));
        // Alive, dead and following, whose playerstate is the target's.
        for (pm, pm_flags) in [(0, 0), (6, 0), (0, PMF_FOLLOW)] {
            let t = drawn(pm, pm_flags);
            assert!(native(&t) && !t.contains(&label), "pm_type {pm}");
        }
        // Elements that came with `cg.nextSnap` wait for its time.
        ps.fields[field("pm_type")] = 0;
        let before = PlayerState::null(&PROTOCOL_V1);
        let ahead = HudFrame {
            configstrings: &cs,
            snap_ps: Some(&before),
            ..frame(&ps, None, &loc, &clients)
        };
        let ahead = hud.build(&ahead);
        assert!(ahead.iter().all(|q| *q.texture != *"hudelem_bar"));
        // Loading: no snapshot yet.
        let loading = HudFrame {
            ps: None,
            snap_ps: None,
            screen_w: 800.0,
            screen_h: 600.0,
            ..frame(&ps, None, &loc, &clients)
        };
        assert!(hud.build(&loading).iter().all(|q| *q.texture != *label));
    }

    /// The snapshot still carries both.
    #[test]
    fn the_intermission_capture_draws_no_hudelems() {
        let fixture = include_str!("../../tests/fixtures/retail-client-intermission.txt");
        let mut boxes = Vec::new();
        let mut snap = None;
        let mut shots = Vec::new();
        for line in fixture.lines().filter(|l| !l.starts_with('#')) {
            let words: Vec<&str> = line.split_whitespace().collect();
            let field = |key: &str| {
                let at = words
                    .iter()
                    .find_map(|w| w.strip_prefix(key)?.strip_prefix('='));
                at.unwrap_or_else(|| panic!("{key} in {line}"))
            };
            match words[0] {
                "hud" => {
                    let n: Vec<i32> = words[2..].iter().map(|w| w.parse().unwrap()).collect();
                    let [x, y, w, h, r, g, b] = n[..] else {
                        panic!("{line}")
                    };
                    let mut e = HudElem::default();
                    e.set(msg_field::TYPE, 3);
                    e.set(msg_field::SHADER, 1);
                    e.set(msg_field::X, x);
                    e.set(msg_field::Y, y);
                    e.set(msg_field::WIDTH, w);
                    e.set(msg_field::HEIGHT, h);
                    e.set(
                        msg_field::COLOR,
                        i32::from_le_bytes([r, g, b, 1].map(|c| c as u8 * 255)),
                    );
                    boxes.push((words[1], x as f32, e));
                }
                "snap" => {
                    let (archived, current) = field("hud").split_once(',').unwrap();
                    let counts: (usize, usize) =
                        (archived.parse().unwrap(), current.parse().unwrap());
                    snap = Some((field("pm_type").parse::<i32>().unwrap(), counts));
                }
                "shot" => {
                    let (pm_type, counts) = snap.take().expect("a snap before its shot");
                    let drawn = |name: &str| field(name) == "1";
                    shots.push((words[1], pm_type, counts, drawn("level"), drawn("client")));
                }
                _ => panic!("{line}"),
            }
        }
        assert_eq!(shots.len(), 2);

        let mut hud = bare_hud();
        let mut cs = vec![String::new(); CS_LAYOUT_V1.shaders() + 2];
        cs[CS_LAYOUT_V1.shaders() + 1] = "white".into();
        let (loc, clients) = (Localized::default(), BTreeMap::new());
        let pm_index = PlayerState::field_index(&PROTOCOL_V1, "pm_type").expect("pm_type");
        for (phase, pm_type, (archived, current), level, client) in shots {
            // The snapshot carried the probe's two boxes among its archived elements.
            assert!(archived >= boxes.len() && current == 0, "{phase}");
            let mut ps = PlayerState::null(&PROTOCOL_V1);
            ps.fields[pm_index] = pm_type;
            ps.arrays.hud_archived = boxes.iter().map(|b| b.2).collect();
            let f = HudFrame {
                configstrings: &cs,
                ..frame(&ps, None, &loc, &clients)
            };
            let quads = hud.build(&f);
            let seen = |name: &str| {
                let x = boxes.iter().find(|b| b.0 == name).expect(name).1;
                quads
                    .iter()
                    .any(|q| *q.texture == *"white" && (q.verts[0][0] - x).abs() < 0.5)
            };
            assert_eq!((seen("level"), seen("client")), (level, client), "{phase}");
        }
    }

    /// 0x3001885c, 0x300188e4.
    #[test]
    fn intermission_draws_no_chat_messages_or_say_field() {
        let (loc, clients) = (Localized::default(), BTreeMap::new());
        let pm_index = PlayerState::field_index(&PROTOCOL_V1, "pm_type").expect("pm_type");
        let quads = |pm_type: i32, held: bool, talk: bool| {
            let mut hud = bare_hud();
            if talk {
                hud.chat.push("chat line", 1000);
                for cmd in ["e", "c"] {
                    let ev = NetEvent::ServerCommand(vec![cmd.into(), "message".into()]);
                    hud.on_net_event(&ev, 1.0, &loc, &|_| None);
                }
                hud.chat_field = Some(ChatField {
                    team: false,
                    text: "typing".into(),
                });
            }
            if held {
                hud.scoreboard.press(1.0);
            }
            let mut ps = PlayerState::null(&PROTOCOL_V1);
            ps.fields[pm_index] = pm_type;
            let f = HudFrame {
                now: 2.0,
                ..frame(&ps, None, &loc, &clients)
            };
            hud.build(&f).len()
        };
        assert!(quads(0, false, true) > quads(0, false, false));
        assert_eq!(quads(5, false, true), quads(5, false, false));
        // Under the held board only the chat lines are left.
        let mut chat_only = bare_hud();
        chat_only.chat.push("chat line", 1000);
        let mut ps = PlayerState::null(&PROTOCOL_V1);
        ps.fields[pm_index] = 0;
        chat_only.scoreboard.press(1.0);
        let f = HudFrame {
            now: 2.0,
            ..frame(&ps, None, &loc, &clients)
        };
        assert_eq!(quads(0, true, true), chat_only.build(&f).len());
        // A silent server's line, its key's own letters with no strings.
        let silent = |protocol, pm_type: i32, server_time| {
            let mut ps = PlayerState::null(protocol);
            ps.fields[PlayerState::field_index(protocol, "pm_type").unwrap()] = pm_type;
            let draw = |interrupted| {
                let f = HudFrame {
                    protocol,
                    server_time,
                    interrupted,
                    ..frame(&ps, None, &loc, &clients)
                };
                bare_hud().build(&f)
            };
            let (off, on) = (draw(false).len(), draw(true));
            let icon = on.iter().any(|q| *q.texture == *"gfx/2d/net.tga");
            (on.len() - off - usize::from(icon), icon)
        };
        let (v1, icon) = silent(&PROTOCOL_V1, 0, 0);
        assert!(v1 > 0 && icon, "1.1's line and icon");
        assert_eq!(silent(&PROTOCOL_V1, 0, 0x200), (v1, false), "blinked off");
        assert_eq!(silent(&PROTOCOL_V22, 0, 0), (v1 + 2, true), "UO's second R");
        assert_eq!(silent(&PROTOCOL_V1, 5, 0), (0, false), "at intermission");
    }

    /// 0x300188b8 and 0x300188e4; 0x30018530 at intermission.
    #[test]
    fn the_board_draws_twice_in_play_and_once_at_intermission() {
        let (loc, clients) = (Localized::default(), BTreeMap::new());
        let order = |p: &'static Cod1Wire, pm_type: i32| {
            let mut hud = bare_hud();
            hud.scoreboard.press(0.0);
            let mut ps = PlayerState::null(p);
            ps.fields[PlayerState::field_index(p, "pm_type").unwrap()] = pm_type;
            let quads = hud.build(&HudFrame {
                protocol: p,
                interrupted: true,
                ..frame(&ps, None, &loc, &clients)
            });
            // The panel, and the icon of a silent server, which retail draws between the two.
            let seen = quads.iter().filter_map(|q| match &*q.texture {
                "black" if q.rgba[3] == 0.55 => Some("panel"),
                "gfx/2d/net.tga" => Some("icon"),
                _ => None,
            });
            seen.collect::<Vec<_>>()
        };
        for p in [&PROTOCOL_V1, &PROTOCOL_V6, &PROTOCOL_V22] {
            let v = p.transport.version;
            assert_eq!(order(p, 0), ["panel", "icon", "panel"], "protocol {v}");
            assert_eq!(order(p, 5), ["panel"], "protocol {v} at intermission");
        }
    }

    /// cod11-chat.md 4.
    #[test]
    fn a_long_typed_line_stays_inside_the_field() {
        let fonts = hudelem::tests::test_fonts();
        let loc = Localized::default();
        for (team, width) in [(false, 588.0), (true, 543.0)] {
            let right = |text: &str, cod2: bool| {
                let text = text.to_string();
                let field = ChatField { team, text };
                let mut out = Vec::new();
                if cod2 {
                    let sp = cod2elem::ScreenPlacement::new(640.0, 480.0);
                    chat::field_cod2(&field, &fonts, &loc, &sp, [5.0, 126.0], &mut out);
                } else {
                    chat::field(
                        &field,
                        &fonts,
                        &loc,
                        &Virtual::new((640.0, 480.0)),
                        &mut out,
                    );
                }
                (out.last().unwrap().verts[1][0], out.len())
            };
            for cod2 in [false, true] {
                let empty = right("", cod2);
                let long = right(&"abcde".repeat(51), cod2);
                assert!(long.0 > empty.0 + width - 30.0, "{long:?}");
                assert!(long.0 < empty.0 + width, "{long:?} after {empty:?}");
            }
        }
        let field = ChatField {
            team: false,
            text: "x".repeat(100),
        };
        assert_eq!(field.shown(|t| t.len() as f32 * 10.0).len(), 58);
        assert_eq!(field.shown(|t| t.len() as f32).len(), 100);
    }

    /// 0x300188bf, 0x30018553.
    #[test]
    fn the_spectator_key_lines_draw_under_no_board() {
        let (loc, clients) = (Localized::default(), BTreeMap::new());
        let p = &PROTOCOL_V1;
        let mut ps = PlayerState::null(p);
        ps.fields[PlayerState::field_index(p, "pm_type").unwrap()] = 4;
        let key_lines = |held: bool, descriptive: &str, pm_flags: i32| {
            let mut ps = ps.clone();
            ps.fields[PlayerState::field_index(p, "pm_flags").unwrap()] = pm_flags;
            let mut hud = bare_hud();
            if held {
                hud.scoreboard.press(0.0);
            }
            let cvar = |c: &str| (c == "cg_descriptiveText").then(|| descriptive.to_string());
            let f = HudFrame {
                cvar: &cvar,
                bound_key: &|c| (c == "toggle cl_run").then(|| "SHIFT".into()),
                ..frame(&ps, None, &loc, &clients)
            };
            let quads = hud.build(&f);
            quads.iter().filter(|q| q.verts[0][0] == 240.0).count()
        };
        assert_eq!(key_lines(false, "1", 0), 2);
        assert_eq!(key_lines(false, "1", PMF_FOLLOW), 3);
        assert_eq!(key_lines(true, "1", PMF_FOLLOW), 0);
        assert_eq!(key_lines(false, "0", PMF_FOLLOW), 0);
    }

    #[test]
    fn a_crosshair_name_draws_for_a_mate_and_a_spectator() {
        let p = &PROTOCOL_V1;
        let loc = Localized::default();
        // The name's quads: their left edge and brightest colour.
        let name = |pm_type: i32, mine: i32, now: i32, draw: DrawToggles| {
            let mut ps = PlayerState::null(p);
            ps.fields[PlayerState::field_index(p, "pm_type").unwrap()] = pm_type;
            (ps.arrays.stats[3], ps.arrays.stats[4]) = (7, 100);
            let clients = [(0, mine), (7, 2)].map(|(n, team)| {
                let mut c = ClientState::null(p);
                c.fields[ClientState::field_index(p, "team").unwrap()] = team;
                c.fields[ClientState::field_index(p, "name[0]").unwrap()] =
                    i32::from_le_bytes(*b"mate");
                (n, c)
            });
            let clients = BTreeMap::from(clients);
            let f = |crosshair_client, server_time| HudFrame {
                crosshair_client,
                server_time,
                draw,
                ..frame(&ps, None, &loc, &clients)
            };
            let mut hud = bare_hud();
            hud.build(&f(Some(7), 0));
            let quads = hud.build(&f(None, now));
            let at = |q: &&HudQuad| q.verts[0][0] >= 345.0 && q.rgba[1] == 1.0 && q.rgba[0] == 0.0;
            quads.iter().find(at).map(|q| (q.verts[0][0], q.rgba[3]))
        };
        let on = DrawToggles {
            status: false,
            crosshair: false,
            ..DrawToggles::default()
        };
        let off = DrawToggles { names: false, ..on };
        let (x, alpha) = name(4, TEAM_SPECTATOR, 0, on).expect("a spectator's");
        assert!((345.0..347.0).contains(&x) && alpha == 0.6, "{x} {alpha}");
        assert!(name(0, 2, 0, on).is_some(), "a mate's");
        let fading = name(0, 2, 100, on).expect("fading").1;
        assert!((fading - 0.3).abs() < 1e-6, "{fading}");
        for (shown, case) in [
            (name(0, 2, 150, on), "150 ms on"),
            (name(0, 1, 0, on), "an enemy's"),
            (name(0, 0, 0, on), "a viewer on no team"),
            (name(5, 2, 0, on), "the intermission"),
            (name(6, 2, 0, on), "a dead viewer"),
            (name(0, 2, 0, off), "cg_drawCrosshairNames 0"),
        ] {
            assert_eq!(shown, None, "{case}");
        }
        let mut seen = crate::hud::crosshair_names::CrosshairNames::default();
        let edge = i32::MAX - 50;
        seen.update(Some(7), edge);
        let at = edge.wrapping_add(100);
        let shown = seen.shown(at, 0, [7, 100], |_| Some((2, "mate".into())));
        let alpha = shown.expect("across the wrap").1[3];
        assert!((alpha - 0.3).abs() < 1e-6, "{alpha}");
    }

    /// cod11-hud-protocol.md 9.17.
    #[test]
    fn the_hud_alpha_dims_the_pieces_retail_dims() {
        let p = &PROTOCOL_V1;
        let mut ps = PlayerState::null(p);
        for (name, v) in [
            ("pm_flags", vcod_common::net::flags::PMF_OWN_VIEW),
            ("weapon", 1),
            ("weapons[0]", 0b10),
            ("weaponslots[0]", 1 << 8),
            ("serverCursorHint", 2),
            ("serverCursorHintString", 255),
        ] {
            ps.fields[PlayerState::field_index(p, name).expect(name)] = v;
        }
        // Health 60 of 100.
        (ps.arrays.stats[0], ps.arrays.stats[2]) = (60, 100);
        ps.arrays.objectives[0] = vcod_common::net::msg::Objective {
            state: 4,
            icon: 1,
            ent_num: 0x3ff,
            ..Default::default()
        };
        let mut bar = HudElem::default();
        for (f, v) in [
            (msg_field::TYPE, 3),
            (msg_field::SHADER, 2),
            (msg_field::WIDTH, 10),
            (msg_field::HEIGHT, 10),
            (msg_field::COLOR, -1),
        ] {
            bar.set(f, v);
        }
        ps.arrays.hud_current.push(bar);
        let mut cs = vec![String::new(); CS_LAYOUT_V1.shaders() + 3];
        cs[CS_LAYOUT_V1.shaders() + 1] = "objective".into();
        cs[CS_LAYOUT_V1.shaders() + 2] = "elem".into();
        let gun = WeaponDef {
            display_name: "rifle".into(),
            hud_icon: Some("icon".into()),
            mode_icon: Some("mode".into()),
            reticle_side: Some("reticle".into()),
            reticle_side_size: 8.0,
            ..Default::default()
        };
        let weapons = [None, Some(gun)];
        let (loc, clients) = (Localized::default(), BTreeMap::new());
        let drawn = |alpha: f32, ps: Option<&PlayerState>, say: &dyn Fn(&mut Hud)| {
            let null = PlayerState::null(p);
            let f = HudFrame {
                now: 1.0,
                server_time: 1000,
                ps,
                snap_ps: ps,
                configstrings: &cs,
                weapons: &weapons,
                draw: DrawToggles {
                    alpha,
                    ..Default::default()
                },
                ..frame(&null, None, &loc, &clients)
            };
            let mut hud = bare_hud();
            hud.track_spawn((0, 1));
            say(&mut hud);
            hud.build(&f)
        };
        // Each piece's texture and the share of its alpha that is left at 0.5.
        let shares = |ps: Option<&PlayerState>, say: &dyn Fn(&mut Hud)| {
            let (full, half) = (drawn(1.0, ps, say), drawn(0.5, ps, say));
            assert_eq!(full.len(), half.len());
            let left = |(a, b): (HudQuad, HudQuad)| {
                assert!(a.rgba[3] > 0.0, "{}", a.texture);
                (a.texture.to_string(), b.rgba[3] / a.rgba[3])
            };
            full.into_iter()
                .zip(half)
                .map(left)
                .collect::<Vec<(String, f32)>>()
        };
        let hud = shares(Some(&ps), &|_| {});
        let kept = ["hudStanceFlash", "objective", "elem", "reticle"];
        for name in kept {
            assert!(hud.iter().any(|(t, _)| t == name), "no {name}");
        }
        for name in ["compassback", "health_bar", "ammocounter", "icon", "mode"] {
            assert!(hud.iter().any(|(t, _)| t.contains(name)), "no {name}");
        }
        for (texture, left) in &hud {
            let want = if kept.contains(&texture.as_str()) {
                1.0
            } else {
                0.5
            };
            assert_eq!(*left, want, "{texture}");
        }
        for (what, say, want) in [
            (
                "a game message",
                (&|h: &mut Hud| h.game_message("a", 0)) as &dyn Fn(&mut Hud),
                0.5,
            ),
            ("a bold message", &|h| h.bold_messages.push("a", 0), 0.5),
            (
                "the centre print",
                &|h| h.center_print.print("a", 400, 0),
                0.5,
            ),
            ("the chat", &|h| h.chat.push("a", 0), 1.0),
        ] {
            let quads = shares(None, say);
            assert!(!quads.is_empty(), "{what}");
            assert!(quads.iter().all(|q| q.1 == want), "{what}: {quads:?}");
        }

        // The same pieces in the order of retail's 2D pass (0x30018810).
        let hit = |h: &mut Hud| {
            for event in 1..=2 {
                let fb = DamageFeedback {
                    event,
                    count: 10,
                    ..Default::default()
                };
                h.player.damage.hit(fb, [0.0; 3], 900);
            }
        };
        let quiet = drawn(1.0, Some(&ps), &hit);
        let quads = drawn(1.0, Some(&ps), &|h| {
            hit(h);
            h.chat.push("a", 0);
        });
        let first = |name: &str| quads.iter().position(|q| q.texture.contains(name)).unwrap();
        let mut both = quads.iter().zip(&quiet);
        let chat = both.position(|(a, b)| a.verts != b.verts).unwrap();
        assert_eq!(quads[0].rgba[..3], [0.2, 0.0, 0.0], "the red flash");
        let order = [
            first("hudHitDirection"),
            first("reticle"),
            first("icon"),
            chat,
            first("compassback"),
            first("elem"),
        ];
        assert!(order.is_sorted() && order[0] == 1, "{order:?}");
    }

    #[test]
    fn draw_status_off_hides_the_menu_hud_and_hudelems() {
        let mut hud = bare_hud();
        let mut ps = PlayerState::null(&PROTOCOL_V1);
        let mut bar = HudElem::default();
        bar.set(msg_field::TYPE, 3);
        bar.set(msg_field::SHADER, 1);
        bar.set(msg_field::WIDTH, 10);
        bar.set(msg_field::HEIGHT, 10);
        bar.set(msg_field::COLOR, -1);
        ps.arrays.hud_current.push(bar);
        let mut cs = vec![String::new(); CS_LAYOUT_V1.shaders() + 2];
        cs[CS_LAYOUT_V1.shaders() + 1] = "white".into();
        let (loc, clients) = (Localized::default(), BTreeMap::new());
        let mut drawn = |status: bool| -> Vec<String> {
            let f = HudFrame {
                configstrings: &cs,
                draw: DrawToggles {
                    status,
                    ..Default::default()
                },
                ..frame(&ps, None, &loc, &clients)
            };
            hud.build(&f)
                .into_iter()
                .map(|q| q.texture.to_string())
                .collect()
        };
        let on = drawn(true);
        assert!(on.iter().any(|t| t.contains("health_back")) && on.contains(&"white".into()));
        let off = drawn(false);
        assert!(
            !off.iter()
                .any(|t| t.contains("health_back") || t == "white")
        );
    }

    #[test]
    fn compass_friends_are_live_teammates_and_the_packed_one() {
        let p = &PROTOCOL_V1;
        let mut ps = PlayerState::null(p);
        let mut set = |name: &str, v: i32| {
            ps.fields[PlayerState::field_index(p, name).expect(name)] = v;
        };
        set("clientNum", 0);
        // Slot 9, 64 units east of the origin, pinged.
        set("iCompassFriendInfo", 9 | (16 + 255) << 6 | 255 << 15);
        set("eFlags", friends::PS_EF_FRIEND_PING);
        let client = |team: i32| {
            let mut c = ClientState::null(p);
            c.fields[ClientState::field_index(p, "team").expect("team")] = team;
            c
        };
        let mut clients = BTreeMap::new();
        for (num, team) in [(0, 2), (1, 2), (2, 1), (3, 2), (4, 2)] {
            clients.insert(num, client(team));
        }
        let player = |etype: i32, eflags: i32| {
            let mut e = EntityState::null(p);
            e.fields[EntityState::field_index(p, "eType").expect("eType")] = etype;
            e.fields[EntityState::field_index(p, "eFlags").expect("eFlags")] = eflags;
            e
        };
        let mut entities = EntityMap::new();
        entities.insert(1, player(1, friends::EF_PING)); // teammate, pinging
        entities.insert(2, player(1, 0)); // enemy
        entities.insert(3, player(1, 1)); // dead teammate
        entities.insert(4, player(2, 0)); // a teammate's corpse
        let loc = Localized::default();
        let f = HudFrame {
            entities: &entities,
            ..frame(&ps, None, &loc, &clients)
        };
        let seen = compass_friends(&ps, &f);
        let who: Vec<(u32, bool)> = seen.iter().map(|s| (s.client, s.pinged)).collect();
        assert_eq!(who, [(1, true), (9, true)]);
        assert_eq!(seen[1].at, friends::Mark::At([64.0, 0.0]));

        // A spectator, or a player on no team, sees nobody.
        for team in [0, 3] {
            clients.insert(0, client(team));
            let f = HudFrame {
                entities: &entities,
                ..frame(&ps, None, &loc, &clients)
            };
            assert!(compass_friends(&ps, &f).is_empty(), "team {team}");
        }
    }

    /// A respawn alone clears the hit icons but not the centre print.
    #[test]
    fn a_restart_clears_the_hud_words_and_rearms_the_respawn_reset() {
        let mut hud = bare_hud();
        let hit = |event| DamageFeedback {
            event,
            yaw: 0,
            pitch: 0,
            count: 50,
        };
        let spawn = (0, 3);
        hud.track_spawn(spawn);
        let icons = |hud: &Hud| hud.player.damage.live_count(1_100);
        // The baseline, then the hit.
        let struck = |hud: &mut Hud| {
            hud.player.damage.hit(hit(1), [0.0; 3], 1_000);
            hud.player.damage.hit(hit(2), [0.0; 3], 1_000);
            assert_eq!(icons(hud), 1);
        };
        struck(&mut hud);
        hud.center_print.print("killed", 200, 1_000);
        let mut cs = vec![String::new(); 20];
        cs[15] = "90000".into();
        hud.vote.update(&cs, 15, false, 1_000);

        hud.track_spawn(spawn);
        assert_eq!(icons(&hud), 1, "same spawn, nothing reset");
        hud.track_spawn((0, 4));
        assert_eq!(icons(&hud), 0, "a respawn clears the icons");
        assert!(hud.center_print.alpha(1_100).is_some());

        struck(&mut hud);
        let restart = NetEvent::ServerCommand(vec!["n".into()]);
        hud.on_net_event(&restart, 1.1, &Localized::default(), &|_| None);
        assert_eq!(icons(&hud), 0);
        assert_eq!(hud.player.damage.flash_alpha(1_100), None);
        assert_eq!(hud.center_print.alpha(1_100), None);
        let none = |_: &str| None;
        let lines = hud.vote.lines(&Localized::default(), 1_100, false, &none);
        assert!(lines.is_none(), "the vote lines go");

        struck(&mut hud);
        hud.track_spawn((0, 4));
        assert_eq!(icons(&hud), 0, "cg.mapRestart takes the same spawn through");

        // Without a weapon the name is not stepped.
        let mut name = |now: i32, spawn: (i32, i32), armed: bool| {
            hud.track_spawn(spawn);
            armed.then(|| hud.player.weapon_name.step(now)).flatten()
        };
        for (now, spawn, armed, shows, case) in [
            (5_000, (0, 4), true, true, "a restart"),
            (7_000, (0, 4), true, false, "1.8 s later"),
            (8_000, (0, 5), true, true, "a respawn"),
            (10_000, (3, 5), true, true, "a followed player"),
            (12_000, (3, 5), true, false, "still him"),
            (12_050, (0, 5), false, false, "free flight"),
            (14_000, (3, 5), true, true, "followed again"),
        ] {
            assert_eq!(name(now, spawn, armed).is_some(), shows, "{case}");
        }
    }

    /// `cg.frametime` (0x300339dc) and `cg.time - ps.deltaTime` (0x3003739e).
    #[test]
    fn the_guns_idle_runs_on_the_drawn_mans_clock() {
        let p = &PROTOCOL_V1;
        let weapons = [None, Some(WeaponDef::default())];
        let ps = |pm_type: i32, back: i32| {
            let mut ps = PlayerState::null(p);
            ps.set(p, PsField::PmType, pm_type);
            ps.set(p, PsField::Weapon, 1);
            ps.set(p, PsField::DeltaTime, back);
            ps
        };
        let step = |hud: &mut Hud, ps: &PlayerState, time: i32| {
            let pose = hud.step_gun(p, ps, None, (time, false), &weapons, [0.0; 2]);
            pose.map_or(0.0, |g| g.angles[0])
        };
        let mut hud = bare_hud();
        hud.track_spawn((0, 1));
        let opened = step(&mut hud, &ps(0, 0), 101_000);
        // 80 degrees by default, at one 100th.
        let full = 0.8 * 101.0f32.sin();
        assert!((opened - full).abs() < 1e-3, "a demo opens: {opened}");
        let time = (101_000, true);
        let held = bare_hud().step_gun(p, &ps(0, 0), None, time, &weapons, [0.0; 2]);
        assert_eq!(
            held.map(|g| g.angles[0]),
            Some(0.0),
            "held on its first frame"
        );

        hud.track_spawn((1, 1));
        for time in (101_050..=103_050).step_by(50) {
            step(&mut hud, &ps(0, 0), time);
        }
        let replayed = step(&mut hud, &ps(0, 9_000), 110_000);
        assert!((replayed - full).abs() < 1e-3, "in a killcam: {replayed}");

        // Free flight does not draw the gun, and its time is no part of the next one's.
        for time in [115_950, 116_000] {
            step(&mut hud, &ps(PM_SPECTATOR, 0), time);
            hud.player.hidden();
        }
        hud.track_spawn((2, 1));
        let followed = step(&mut hud, &ps(0, 15_050), 116_050);
        assert!((followed - 0.025 * full).abs() < 1e-3, "{followed}");
    }

    /// The kick splits along the drawn view, not the playerstate's.
    #[test]
    fn a_hit_feeds_the_kick_and_the_flash_on_a_mounted_gun() {
        let p = &PROTOCOL_V1;
        let mut hud = bare_hud();
        let ps = |event: i32| {
            let mut ps = PlayerState::null(p);
            let mut set = |name: &str, v: i32| {
                ps.fields[PlayerState::field_index(p, name).expect(name)] = v;
            };
            set("eFlags", crate::turret::EF_MOUNTED);
            set("damageEvent", event);
            // Travelling along +x, square into a view down +x.
            set("damageCount", 100);
            ps
        };
        hud.track_spawn((0, 0));
        hud.feed_damage(p, &ps(1), 1_000, 1_000);
        assert_eq!(hud.player.damage.kick(), Default::default(), "baseline");
        hud.player.hidden();
        // Stamped with `cg.snap`'s time, not the render clock's.
        hud.feed_damage(p, &ps(2), 1_050, 1_000);
        assert_eq!(hud.player.damage.kick().time_ms, 1_000);
        // A gun clock 8 ms past the render clock reads the kick 8 ms later.
        assert_eq!(hud.player.damage.kick_on(8).time_ms, 1_008);
        assert!((hud.player.damage.kick().pitch - 20.0).abs() < 1e-4);
        assert!(hud.player.damage.flash_alpha(1_100).is_some());

        // The drawn view looks down +y: the same hit comes from the side.
        hud.drawn_view = Some([0.0, 90.0, 0.0]);
        hud.feed_damage(p, &ps(3), 2_000, 2_000);
        let k = hud.player.damage.kick();
        assert!(
            k.pitch.abs() < 1e-4 && (k.side.abs() - 20.0).abs() < 1e-4,
            "{k:?}"
        );
        let edge = i32::MAX - 2;
        hud.feed_damage(p, &ps(4), edge, edge);
        let moved = hud.player.damage.kick_on(8).time_ms;
        assert_eq!(moved, edge.wrapping_add(8), "across the wrap");
    }

    /// `CG_SetNextSnap` copies another player's state over `cg.snap`'s ahead of the compare (hud
    /// doc 9.13).
    #[test]
    fn a_switch_of_the_followed_player_shows_no_old_hit() {
        type Follow = Box<dyn FnMut([(u32, u32); 2], i32) -> [bool; 3]>;
        let cod1 = |p: &'static Cod1Wire| -> Follow {
            let mut hud = bare_hud();
            Box::new(move |pair, now| {
                let of = |(client, event): (u32, u32)| {
                    let mut ps = PlayerState::null(p);
                    ps.set(p, PsField::ClientNum, client as i32);
                    ps.set(p, PsField::DamageEvent, event as i32);
                    ps.set(p, PsField::DamageCount, 100);
                    ps
                };
                hud.track_spawn((pair[1].0 as i32, 0));
                hud.feed_damage(p, &of(pair[0]), now, now);
                let damage = &hud.player.damage;
                let flash = damage.flash_alpha(now).is_some_and(|a| a > 0.0);
                [
                    damage.live_count(now) > 0,
                    flash,
                    damage.kick().time_ms != 0,
                ]
            })
        };
        let (mut cod2, mut cod4) = Default::default();
        let games: [(&str, Follow); 5] = [
            ("1.1", cod1(&PROTOCOL_V1)),
            ("1.5", cod1(&PROTOCOL_V6)),
            ("UO", cod1(&PROTOCOL_V22)),
            (
                "CoD2",
                Box::new(move |pair, now| {
                    crate::cod2_player_hud::tests::follow(&mut cod2, pair, now)
                }),
            ),
            (
                "CoD4",
                Box::new(move |pair, now| crate::cod4_damage::tests::follow(&mut cod4, pair, now)),
            ),
        ];
        let (none, hit) = ([false; 3], [true; 3]);
        for (game, mut follow) in games {
            for (now, pair, shown, case) in [
                (1_000, [(1, 5); 2], none, "the first snapshot"),
                (1_100, [(1, 6); 2], hit, "he is hit"),
                (1_200, [(2, 9); 2], none, "a switch"),
                (1_300, [(2, 10); 2], hit, "the new one is hit"),
                (
                    1_400,
                    [(2, 11), (3, 4)],
                    none,
                    "the last one's hit still drawn",
                ),
                (1_500, [(3, 4); 2], none, "the third one drawn"),
            ] {
                assert_eq!(follow(pair, now), shown, "{game}: {case}");
            }
        }
    }

    /// The last session's clock ran past the next one's, as on a reconnect.
    #[test]
    fn a_fresh_cgame_forgets_the_last_sessions_statics() {
        let p = &PROTOCOL_V1;
        let mut hud = bare_hud();
        let ps = |event: i32| {
            let mut ps = PlayerState::null(p);
            let mut set = |name: &str, v: i32| {
                ps.fields[PlayerState::field_index(p, name).expect(name)] = v;
            };
            set("damageEvent", event);
            set("damageCount", 100);
            ps
        };
        hud.track_spawn((0, 0));
        hud.feed_damage(p, &ps(1), 1_000_000, 1_000_000);
        hud.feed_damage(p, &ps(2), 1_000_000, 1_000_000);
        assert!(hud.player.damage.flash_alpha(1_000_100).is_some());
        hud.player.weapon_name.step(1_000_000);

        hud.restart_cgame();

        assert_eq!(hud.player.damage.flash_alpha(1_000), None);
        hud.track_spawn((0, 0));
        hud.feed_damage(p, &ps(3), 1_000, 1_000);
        assert_eq!(hud.player.damage.kick(), Default::default(), "baseline");
        // The same spawn pair stamps the name on the new clock.
        assert_eq!(hud.player.weapon_name.step(1_000), Some(1.0));
        assert_eq!(hud.player.weapon_name.step(3_000), None);
        assert!(hud.player.weapon_name.cycle_allowed(200));
    }

    #[test]
    fn on_gamestate_forgets_the_map_but_keeps_chat() {
        let mut hud = bare_hud();
        hud.game_messages.push_kill(
            messages::KillLine {
                attacker: None,
                icon: "gfx/hud/icon".into(),
                icon_wide: false,
                icon_flip: false,
                victim: ("victim".into(), [1.0; 3]),
            },
            0,
        );
        hud.scoreboard.on_server_command(&[
            "b".into(),
            "1".into(),
            "0".into(),
            "0".into(),
            "2".into(),
            "10".into(),
            "50".into(),
            "3".into(),
            "0".into(),
        ]);
        let rows = |hud: &mut Hud| {
            let mut ps = PlayerState::null(&PROTOCOL_V1);
            ps.fields[PlayerState::field_index(&PROTOCOL_V1, "pm_type").unwrap()] = 5;
            let two = ClientState::named(&PROTOCOL_V1, 2, 1, "two");
            let clients = BTreeMap::from([(2, two)]);
            hud.build(&frame(&ps, None, &Localized::default(), &clients));
            hud.scoreboard.rows_drawn()
        };
        assert_eq!(rows(&mut hud), 1);
        hud.chat.push("hello", 0);

        hud.on_gamestate();

        assert!(hud.game_messages.is_empty());
        assert_eq!(rows(&mut hud), 0);
        assert!(!hud.chat.is_empty());
    }

    /// 1.1 0x30017940, 1.5 0x300189d0, UO 0x3001afd0.
    #[test]
    fn uos_bold_messages_stand_higher_than_1_1s_and_1_5s() {
        let (loc, clients) = (Localized::default(), BTreeMap::new());
        let baseline = |p: &'static Cod1Wire| {
            let mut hud = bare_hud();
            hud.fonts.normal = font::tests::named("bold window");
            hud.bold_messages.push("a", 0);
            let quads = hud.build(&HudFrame {
                now: 1.0,
                protocol: p,
                ..frame(&PlayerState::null(p), None, &loc, &clients)
            });
            let letter = quads.iter().rfind(|q| *q.texture == *"bold window");
            letter.unwrap().verts[2][1].round()
        };
        let ys = [&PROTOCOL_V1, &PROTOCOL_V6, &PROTOCOL_V22].map(baseline);
        assert_eq!(ys, [176.0, 176.0, 146.0]);
    }

    #[test]
    fn a_restart_empties_the_message_windows() {
        let mut hud = bare_hud();
        let loc = Localized::default();
        for restart in ["n", "B"] {
            let cmd =
                |t: &[&str]| NetEvent::ServerCommand(t.iter().map(|s| s.to_string()).collect());
            hud.on_net_event(&cmd(&["e", "hello"]), 1.0, &loc, &|_| None);
            hud.on_net_event(&cmd(&["c", "round"]), 1.0, &loc, &|_| None);
            assert!(!hud.game_messages.is_empty() && !hud.bold_messages.is_empty());
            hud.on_net_event(&cmd(&[restart]), 1.1, &loc, &|_| None);
            assert!(hud.game_messages.is_empty(), "{restart}");
            assert!(hud.bold_messages.is_empty(), "{restart}");
        }
    }

    #[test]
    fn an_obituary_goes_to_the_game_message_window() {
        let mut hud = bare_hud();
        let p = &vcod_common::net::protocol::PROTOCOL_V1;
        let mut ps = PlayerState::null(p);
        ps.fields[PlayerState::field_index(p, "clientNum").unwrap()] = 3;
        let clients: BTreeMap<u32, ClientState> = [(2, 1, "^1Me"), (3, 2, "Bob")]
            .into_iter()
            .map(|(n, team, name)| (n, ClientState::named(p, n, team, name)))
            .collect();
        let loc = Localized::default();
        // Stock `_teams.gsc` on a map with green allies.
        let cvar = |n: &str| match n {
            "g_TeamColor_Axis" => Some(".6 .6 .6".to_string()),
            "g_TeamColor_Allies" => Some(".25 .75 .25".to_string()),
            _ => None,
        };
        let f = HudFrame {
            cvar: &cvar,
            ..frame(&ps, None, &loc, &clients)
        };
        let ev = ev(0x80 | 7, 3, 2); // MOD_MELEE
        hud.on_game_event(&ev, &f);
        let lines = hud.game_messages.kill_lines();
        assert_eq!(
            lines,
            [&messages::KillLine {
                attacker: Some(("Me".into(), [0.6; 3])),
                icon: "killIconMelee".into(),
                icon_wide: false,
                icon_flip: false,
                victim: ("Bob".into(), [0.25, 0.75, 0.25]),
            }]
        );
        hud.chat.push("Bob^7: hi", 0);
        let quads = hud.build(&f);
        let strip = quads.iter().find(|q| *q.texture == *"hudColorBar").unwrap();
        let team = [0.0625, 0.1875, 0.0625];
        assert_eq!(strip.rgba[..3], team, "the chat strip in the viewer's");
    }

    #[test]
    fn a_weapon_kill_draws_the_frames_kill_icon() {
        let mut hud = bare_hud();
        let p = &vcod_common::net::protocol::PROTOCOL_V1;
        let ps = PlayerState::null(p);
        let clients: BTreeMap<u32, ClientState> = [(2, 1, "Me"), (3, 2, "Bob")]
            .into_iter()
            .map(|(n, team, name)| (n, ClientState::named(p, n, team, name)))
            .collect();
        let loc = Localized::default();
        let weapons = [
            None,
            Some(WeaponDef {
                kill_icon: Some("gfx/hud/death_kar98".into()),
                wide_kill_icon: true,
                ..Default::default()
            }),
        ];
        let f = HudFrame {
            weapons: &weapons,
            ..frame(&ps, None, &loc, &clients)
        };
        let ev = ev(1, 3, 2);
        hud.on_game_event(&ev, &f);
        let line = hud.game_messages.kill_lines()[0];
        assert_eq!(
            (line.icon.as_str(), line.icon_wide),
            ("gfx/hud/death_kar98", true)
        );
    }

    /// UO skips a follower's.
    #[test]
    fn a_kill_by_the_drawn_player_centre_prints() {
        let mut loc = Localized::default();
        loc.parse_into(
            "cgame",
            "REFERENCE YOUKILLED\nLANG_ENGLISH \"You killed %s\"\n\
             REFERENCE TEAMMATE\nLANG_ENGLISH \"TEAMMATE\"\n",
            "english",
        );
        let printed = |p: &Cod1Wire, ev: &GameEvent, pm_flags: i32| {
            let mut ps = PlayerState::null(p);
            ps.fields[PlayerState::field_index(p, "clientNum").unwrap()] = 2;
            ps.fields[PlayerState::field_index(p, "pm_flags").unwrap()] = pm_flags;
            let clients: BTreeMap<u32, ClientState> = [(2, 1, "Me"), (3, 2, "Bob"), (4, 1, "Pal")]
                .into_iter()
                .map(|(n, team, name)| (n, ClientState::named(p, n, team, name)))
                .collect();
            let f = HudFrame {
                protocol: p,
                ..frame(&ps, None, &loc, &clients)
            };
            obituary_center_print(&killfeed::decode_obituary(ev), &f)
        };
        let v1 = &vcod_common::net::protocol::PROTOCOL_V1;
        assert_eq!(
            printed(v1, &ev(1, 3, 2), 0),
            Some(("You killed Bob^7".to_string(), 400))
        );
        assert_eq!(
            printed(v1, &ev(1, 4, 2), 0),
            Some(("You killed ^1TEAMMATE^7 Pal^7".to_string(), 400))
        );
        assert_eq!(printed(v1, &ev(1, 2, 3), 0), None, "killed, not the killer");
        assert_eq!(printed(v1, &ev(1, 2, 2), 0), None, "suicide");
        assert_eq!(printed(v1, &ev(1, 3, 1022), 0), None, "the world");
        assert!(
            printed(v1, &ev(1, 3, 2), PMF_FOLLOW).is_some(),
            "1.1 follower"
        );
        assert_eq!(
            printed(&PROTOCOL_V22, &ev(1, 3, 2), 0),
            Some(("You killed Bob^7".to_string(), 390))
        );
        assert_eq!(printed(&PROTOCOL_V22, &ev(1, 3, 2), PMF_FOLLOW), None);
    }
}
