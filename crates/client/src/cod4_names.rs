//! CoD4's names over heads (`iw3mp.exe` 0x42f570, docs/research/cod4-hud.md 17.1): the client under
//! the crosshair (`CG_DrawCrosshairNames`, 0x42e2a0) and every teammate in sight
//! (`CG_DrawFriendlyNames`, 0x42e0d0).

use crate::cod4_crosshair::{CrosshairTarget, NameFades};
use crate::cod4_waypoints::Eye;
use crate::console::shell::{Shell, dvar_colour};
use crate::fx::sim::FxSystem;
use crate::hud::HudQuad;
use crate::hud::font::{self, Font};
use crate::play::cod4::{ET_PLAYER, client_team};
use glam::Vec3;
use vcod_cod4::es_word;
use vcod_cod4::net::parse::Snapshot;
use vcod_common::contents::cod4::MASK_CROSSHAIR;

/// A way under this [`FxSystem::visibility`] is hidden (`iw3mp.exe` 0x70b3e8).
pub(crate) const MIN_VISIBILITY: f32 = 0.2;

/// The names' dvars (`iw3mp.exe` 0x43b1d8, 0x43d4e5..
/// 0x43d959; cod4-hud.md 17.1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Dvars {
    /// `cg_drawCrosshairNames`.
    pub crosshair: bool,
    /// `cg_drawFriendlyNames`.
    pub friendly: bool,
    /// `cg_drawThroughWalls`.
    pub through_walls: bool,
    /// `cg_overheadNamesMaxDist`, `NearDist`, `FarDist`, units.
    pub max_dist: f32,
    pub near_dist: f32,
    pub far_dist: f32,
    /// `cg_overheadNamesFarScale`, `Size`, `Font`.
    pub far_scale: f32,
    pub size: f32,
    pub font: i32,
    /// `cg_overheadIconSize`, `cg_overheadRankSize`.
    pub icon_size: f32,
    pub rank_size: f32,
    /// `cg_overheadNamesGlow`.
    pub glow: [f32; 4],
    pub fades: NameFades,
}

impl Dvars {
    pub fn read(shell: &Shell) -> Dvars {
        let num = |n: &str| shell.cvar_f32(n).max(0.0);
        Dvars {
            crosshair: shell.cvar_bool("cg_drawCrosshairNames"),
            friendly: shell.cvar_bool("cg_drawFriendlyNames"),
            through_walls: shell.cvar_bool("cg_drawThroughWalls"),
            max_dist: num("cg_overheadNamesMaxDist"),
            near_dist: num("cg_overheadNamesNearDist"),
            far_dist: num("cg_overheadNamesFarDist"),
            far_scale: num("cg_overheadNamesFarScale"),
            size: num("cg_overheadNamesSize").min(100.0),
            font: shell.cvar_i32("cg_overheadNamesFont").clamp(0, 6),
            icon_size: num("cg_overheadIconSize").min(100.0),
            rank_size: num("cg_overheadRankSize"),
            glow: dvar_colour(shell.cvar("cg_overheadNamesGlow").unwrap_or_default()),
            fades: NameFades::read(shell),
        }
    }
}

#[cfg(test)]
impl Default for Dvars {
    fn default() -> Self {
        Dvars::read(&Shell::cod4())
    }
}

/// `iw3mp.exe` 0x42de60: 0 once `fade_out` has passed since `last` or while the sighting from
/// `start` to `last` is under `fade_in`.
pub(crate) fn alpha(now: i32, start: i32, last: i32, fade_in: i32, fade_out: i32) -> f32 {
    let since = now.wrapping_sub(last);
    if since >= fade_out || last.wrapping_sub(start) < fade_in {
        return 0.0;
    }
    fade_out.wrapping_sub(since) as f32 / fade_out as f32
}

/// `iw3mp.exe` 0x7439d0 + 12 a client: when he was last seen, when this sighting began, and whether
/// he was seen last frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Sighting {
    last: i32,
    start: i32,
    seen: bool,
}

/// The friendly names' sightings, kept from frame to frame.
#[derive(Clone, Debug)]
pub(crate) struct OverheadNames {
    friends: [Sighting; 64],
}

impl Default for OverheadNames {
    fn default() -> Self {
        OverheadNames {
            friends: [Sighting::default(); 64],
        }
    }
}

/// What one frame's names read.
pub(crate) struct Frame<'a> {
    pub snap: &'a Snapshot,
    /// `cg.time`, ms.
    pub now: i32,
    /// The drawn view's origin and forward axis (`cg.refdef`).
    pub eye: Vec3,
    pub forward: Vec3,
    pub third_person: bool,
    /// A flashbang's shock runs (`play::cod4_shock::flashbanged`).
    pub flashed: bool,
    pub crosshair: &'a CrosshairTarget,
    /// A player entity's posed `j_head`, if his body was posed.
    pub head: &'a dyn Fn(u32) -> Option<Vec3>,
    /// A player entity's drawn origin.
    pub origin: &'a dyn Fn(u32) -> Vec3,
    /// The entity the way to a point meets under 0x2803001, passing the drawn playerstate's client:
    /// 1022 for the world, 1023 for none; and the way's end. `None` without a world: nothing is
    /// seen.
    pub trace: Option<&'a dyn Fn(Vec3, Vec3) -> (u32, Vec3)>,
    /// [`FxSystem::visibility`] this frame.
    pub visibility: &'a dyn Fn(Vec3, Vec3) -> f32,
}

/// A name to draw: its client, alpha and where its body stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Name {
    pub client: u32,
    pub alpha: f32,
    /// The posed `j_head`, else `None`.
    pub head: Option<Vec3>,
    pub origin: Vec3,
    /// The crosshair's name rather than a teammate's.
    pub crosshair: bool,
}

impl Name {
    /// Where it draws: 10 over `j_head`, else 82 over the origin
    /// (0x42d801, 0x42d81e).
    pub fn at(&self) -> Vec3 {
        self.head
            .map_or(self.origin + Vec3::Z * 82.0, |h| h + Vec3::Z * 10.0)
    }
}

/// `ENTITYNUM_NONE`, a trace that met nothing.
const NONE: u32 = 1023;

impl OverheadNames {
    /// 0x42f570: the names with an alpha over 0.001 (0x42d779), a spectator's every player's.
    /// Teammates' sightings step whether drawn or not.
    pub fn frame(&mut self, f: &Frame, dv: &Dvars) -> Vec<Name> {
        let snap = f.snap;
        let team = |n: u32| snap.client(n).map(client_team);
        let own = snap.ps.word(vcod_cod4::ps_word!("clientNum"));
        let players = || snap.entities.iter().filter(|e| e.etype() == ET_PLAYER);
        let name = |n: u32, client: u32, alpha: f32, crosshair: bool| Name {
            client,
            alpha,
            head: (f.head)(n),
            origin: (f.origin)(n),
            crosshair,
        };
        let mut out = Vec::new();
        let fades = &dv.fades;
        // Not in third person; both client infos have to be valid.
        let (target, start, last) = f.crosshair.sighting();
        if dv.crosshair
            && !f.third_person
            && target <= 64
            && let (Some(mine), Some(theirs)) = (team(own), team(target))
            && let Some(e) = players().find(|e| e.0[es_word!(ET_PLAYER, "clientNum")] == target)
        {
            let friendly = mine == 3 || (mine != 0 && mine == theirs);
            let (fade_in, fade_out) = match friendly {
                true => (fades.friendly_in, fades.friendly_out),
                false => (fades.enemy_in, fades.enemy_out),
            };
            let a = alpha(f.now, start, last, fade_in, fade_out);
            if a > 0.001 {
                out.push(name(e.number(), target, a, true));
            }
        }
        // `CG_DrawFriendlyNames`: our team's players (team 0 has none, a
        // spectator sees all), less the one we follow in first person.
        let mine = team(own).unwrap_or(0);
        if !dv.friendly || mine == 0 {
            return out;
        }
        let following = snap.ps.word(vcod_cod4::ps_word!("otherFlags")) & 6 != 0;
        for e in players() {
            if following && e.number() == own && !f.third_person {
                continue;
            }
            let client = e.0[es_word!(ET_PLAYER, "clientNum")];
            if mine != 3 && team(client).unwrap_or(0) != mine {
                continue;
            }
            let seen = !f.flashed && self.visible(f, dv, e.number(), client);
            let s = &mut self.friends[client as usize % 64];
            if seen {
                if !s.seen {
                    s.start = f.now;
                }
                s.last = f.now;
            }
            s.seen = seen;
            let a = alpha(
                f.now,
                s.start,
                s.last,
                fades.friendly_in,
                fades.friendly_out,
            );
            if a > 0.001 {
                out.push(name(e.number(), client, a, false));
            }
        }
        out
    }

    /// `iw3mp.exe` 0x42de90.
    fn visible(&self, f: &Frame, dv: &Dvars, number: u32, client: u32) -> bool {
        if dv.through_walls {
            return true;
        }
        let at = (f.head)(number).unwrap_or_else(|| (f.origin)(number));
        let d = at - f.eye;
        if d.dot(f.forward) <= 0.0 || d.length_squared() > dv.max_dist * dv.max_dist {
            return false;
        }
        f.trace.is_some_and(|trace| {
            let (hit, end) = trace(f.eye, at);
            (hit == client || hit == NONE) && (f.visibility)(f.eye, end) >= MIN_VISIBILITY
        })
    }
}

/// The drawn view a session's names read.
#[derive(Clone, Copy)]
pub(crate) struct View<'a> {
    /// `cg.time`, ms.
    pub now: i32,
    pub eye: Vec3,
    pub forward: Vec3,
    pub third_person: bool,
    /// The drawn playerstate's `pm_type`.
    pub pm_type: u32,
    /// The effects and their clock, s.
    pub fx: (&'a FxSystem, f64),
}

/// Off a session's newest snapshot, as `CG_Draw2D` runs it (`iw3mp.exe` 0x42f656, 0x42f6c9): not at
/// the intermission. `head` and `origin` place a player entity.
pub(crate) fn session_frame(
    names: &mut OverheadNames,
    s: &crate::play::cod4::Cod4Session,
    view: View,
    crosshair: &CrosshairTarget,
    head: &dyn Fn(u32) -> Option<Vec3>,
    origin: &dyn Fn(u32) -> Vec3,
    dv: &Dvars,
) -> Vec<Name> {
    let Some(snap) = s.client().snapshots.last() else {
        return Vec::new();
    };
    if view.pm_type == 5 || view.pm_type >= 7 {
        return Vec::new();
    }
    let (parms, start, duration) = crate::play::cod4_shock::of_session(s);
    let pass = snap.ps.word(vcod_cod4::ps_word!("clientNum"));
    let trace = s.world().map(|w| {
        move |a: Vec3, b: Vec3| {
            use vcod_cod4::pmove::PmWorld;
            let world = crate::play::cod4_predict::Solids {
                clip: &w.clip,
                solids: &s.level.shot_solids,
            };
            let t = world.trace(a, b, Vec3::ZERO, Vec3::ZERO, pass, MASK_CROSSHAIR);
            (t.entity_num, a.lerp(b, t.fraction))
        }
    });
    let f = Frame {
        snap,
        now: view.now,
        eye: view.eye,
        forward: view.forward,
        third_person: view.third_person,
        flashed: crate::play::cod4_shock::flashbanged(parms.as_ref(), start, duration, view.now),
        crosshair,
        head,
        origin,
        trace: trace.as_ref().map(|t| t as _),
        visibility: &|a, b| view.fx.0.visibility(a, b, view.fx.1),
    };
    names.frame(&f, dv)
}

/// `CG_RelativeTeamColor` (`iw3mp.exe` 0x431f40): the `g_TeamColor_*` dvar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Relation {
    Spectator,
    MyTeam,
    EnemyTeam,
}

impl Relation {
    /// Ourselves or one sharing our team, team 0 excepted, is `MyTeam`.
    pub fn of(client: u32, theirs: i32, me: u32, mine: i32) -> Relation {
        if theirs == 3 {
            Relation::Spectator
        } else if client == me || (theirs != 0 && theirs == mine) {
            Relation::MyTeam
        } else {
            Relation::EnemyTeam
        }
    }

    pub fn dvar(self) -> &'static str {
        match self {
            Relation::Spectator => "g_TeamColor_Spectator",
            Relation::MyTeam => "g_TeamColor_MyTeam",
            Relation::EnemyTeam => "g_TeamColor_EnemyTeam",
        }
    }
}

/// Its text and colour, and its rank's icon (an image) and level.
pub(crate) struct Look<'a> {
    pub font: &'a Font,
    pub text: &'a str,
    pub rgb: [f32; 3],
    pub rank_icon: Option<String>,
    pub rank_level: Option<String>,
}

/// 0x42d8cb..0x42d952: 1 inside `near`, `far_scale` past `far`, the straight line between.
pub(crate) fn distance_scale(dist_sq: f32, dv: &Dvars) -> f32 {
    let (near, far) = (dv.near_dist, dv.far_dist);
    if dist_sq < near * near {
        1.0
    } else if dist_sq > far * far {
        dv.far_scale
    } else {
        let t = (dist_sq.sqrt() - near) / (far - near);
        1.0 - t + t * dv.far_scale
    }
}

/// `iw3mp.exe` 0x42d770, in real pixels: the baseline is where `n` projects, a line 48 pixels at
/// size 1. Left of the name the rank's icon and level, both white.
pub(crate) fn quads(n: &Name, look: &Look, eye: &Eye, dv: &Dvars, out: &mut Vec<HudQuad>) {
    use crate::cod4_hud::{glow_text, quad, styled};
    if n.alpha <= 0.001 {
        return;
    }
    let at = n.at();
    let Some(p) = eye.project(at) else {
        return;
    };
    let f = look.font;
    let scale = distance_scale((at - eye.origin).length_squared(), dv);
    // A line `48 * size` real pixels tall.
    let size = dv.size * scale;
    let px = size / f.unit_scale();
    let w = font::measure(f, look.text, px);
    let x = (p.x - w * 0.5 + 0.5).floor();
    let base = (p.y + 0.5).floor();
    let top = |px: f32| base - f.ascent(px);
    let [r, g, b] = look.rgb;
    let mut glow = dv.glow;
    glow[3] *= n.alpha;
    glow_text(f, look.text, x, top(px), px, [r, g, b, n.alpha], glow, out);
    let Some(icon) = &look.rank_icon else {
        return;
    };
    let line = 48.0 * size;
    let icon_px = dv.icon_size * line;
    let rank = dv.rank_size * scale;
    let rank_px = rank / f.unit_scale();
    let level = look.rank_level.as_deref().unwrap_or("");
    let icon_x = x - icon_px - font::measure(f, level, rank_px) - 2.0 * scale;
    let icon_y = base - (icon_px + line) * 0.5;
    let white = [1.0, 1.0, 1.0, n.alpha];
    out.push(quad(
        icon_x,
        icon_y,
        icon_px,
        icon_px,
        white,
        icon.clone(),
        false,
    ));
    let rank_at = [icon_x + icon_px, top(rank_px) + 0.25 * 48.0 * rank];
    styled(f, level, rank_at, rank_px, white, out);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 0x42de60: 250 in, 250 out.
    #[test]
    fn a_name_waits_out_its_fade_in_then_fades_out() {
        assert_eq!(alpha(1249, 1000, 1249, 250, 250), 0.0);
        assert_eq!(alpha(1250, 1000, 1250, 250, 250), 1.0);
        assert_eq!(alpha(1350, 1000, 1250, 250, 250), 0.6);
        assert_eq!(alpha(1500, 1000, 1250, 250, 250), 0.0);
        let at = |ms: i32| (i32::MAX - 1300).wrapping_add(ms);
        let faded = alpha(at(1350), at(1000), at(1250), 250, 250);
        assert_eq!(faded, 0.6, "across the wrap");
    }

    /// 0x42d8cb..0x42d952: full size inside 256, 0.6 past 1024.
    #[test]
    fn names_shrink_between_the_near_and_far_distances() {
        let dv = Dvars::default();
        assert_eq!(distance_scale(255.0 * 255.0, &dv), 1.0);
        assert_eq!(distance_scale(640.0 * 640.0, &dv), 0.8);
        assert_eq!(distance_scale(1024.0 * 1024.0, &dv), 0.6);
        assert_eq!(distance_scale(4096.0 * 4096.0, &dv), 0.6);
    }
}
