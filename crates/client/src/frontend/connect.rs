//! What CoD1 and UO show from a join to the map: the connect screen, a download's lines, the map's
//! picture with the load bar and the wait for a server that changes its map
//! (docs/research/cod11-front-end.md 22).

use vcod_common::asset_source::AssetSource;
use vcod_common::assets::resolve_bundle_image;
use vcod_common::localize::Localized;

use super::Ui;
use super::paint::{Painter, menu_window};
use crate::cod4_hud::connect::{TimeLeft, message_lines, print_time, rates, readable};
use crate::cod4_loading::Download;
use crate::hud::HudQuad;
use crate::hud::hudelem::Virtual;

const SCALE: f32 = 0.5;
const WHITE: [f32; 4] = [1.0; 4];
/// The download's text, and the waiting screen's text and tint.
const GREY: [f32; 4] = [0.75, 0.75, 0.75, 1.0];

/// `text` centred on the baseline `y`, in `style`.
fn centred(p: &Painter, text: &str, y: f32, color: [f32; 4], style: i32, out: &mut Vec<HudQuad>) {
    let x = 320.0 - (p.width(text, SCALE) / 2.0).trunc();
    p.text(text, x, y, SCALE, color, style, out);
}

impl Ui {
    fn painter(&self, size: (f32, f32)) -> Painter<'_> {
        Painter {
            v: Virtual::new(size),
            fonts: self.fonts.as_ref(),
            exact: false,
        }
    }

    /// `UI_DrawConnectScreen` (1.1 0x4000e4e0): the `Connect` menu, `head` and `stage` centred
    /// under each other and the server's `message` in yellow over the picture.
    pub(crate) fn connect_screen(
        &self,
        size: (f32, f32),
        head: &str,
        stage: &str,
        message: &str,
    ) -> Vec<HudQuad> {
        let mut out = Vec::new();
        let p = self.painter(size);
        if let Some(m) = self.find("connect") {
            menu_window(&p, &self.menus[m], &mut out);
        }
        centred(&p, head, 55.0, WHITE, 6, &mut out);
        centred(&p, stage, 85.0, WHITE, 6, &mut out);
        for (i, text) in message_lines(message).iter().enumerate() {
            let y = 265.0 + 22.0 * i as f32;
            centred(&p, text, y, [1.0, 1.0, 0.0, 1.0], 6, &mut out);
        }
        out
    }

    /// The connect screen's download half (1.1 0x4000dea0): three bands, the share done in red,
    /// the pak, the time left, the rate and the bytes.
    pub(crate) fn download_lines(
        &self,
        size: (f32, f32),
        d: &Download,
        left: &mut TimeLeft,
        loc: &Localized,
    ) -> Vec<HudQuad> {
        let mut out = Vec::new();
        let p = self.painter(size);
        let bands = [(239.0, 85.0), (240.0, 83.0), (241.0, 81.0)];
        for (y, h) in bands {
            p.fill([0.0, y, 640.0, h], [0.0, 0.0, 0.0, 0.2], &mut out);
        }
        let mut name = d.name.clone();
        if d.size > 0 {
            let done = (d.got as f32 / d.size as f32 * 640.0).trunc();
            for ((y, h), more) in bands.into_iter().zip([2.0, 1.0, 0.0]) {
                p.fill([0.0, y, done + more, h], [1.0, 0.0, 0.0, 0.15], &mut out);
            }
            name = format!("{name} ({}%)", d.got * 100 / d.size);
        }
        let word = |k: &str| loc.get(k).unwrap_or(k).to_string();
        let mut at = |text: &str, x: f32, y: f32| p.text(text, x, y, SCALE, GREY, 3, &mut out);
        at(&word("EXE_DOWNLOADING"), 24.0, 265.0);
        at(&word("EXE_EST_TIME_LEFT"), 24.0, 290.0);
        at(&word("EXE_TRANS_RATE"), 24.0, 315.0);
        at(&name, 192.0, 265.0);
        let speed = rates(d.got, d.size, d.started.elapsed().as_millis(), left);
        if let Some((_, Some(secs))) = speed {
            at(&print_time(secs, &word), 264.0, 290.0);
        }
        if let Some((rate @ 1.., _)) = speed {
            let rate = readable(rate as u64, &word);
            at(&format!("{rate}/{}", word("EXE_SECONDS")), 200.0, 315.0);
        }
        if !matches!(speed, Some((_, Some(_)))) {
            centred(&p, &word("EXE_ESTIMATING"), 290.0, GREY, 3, &mut out);
        }
        let (got, copied) = (readable(d.got, &word), word("EXE_COPIED"));
        let bytes = match (speed, d.size) {
            (Some(_), 0) => format!("({got} {copied})"),
            (_, n) => format!("({got} {} {} {copied})", word("EXE_OF"), readable(n, &word)),
        };
        let y = if speed.is_some() { 375.0 } else { 395.0 };
        centred(&p, &bytes, y, GREY, 3, &mut out);
        out
    }

    /// `g_gametype`'s name in the player's language, the bare word when no script has it.
    fn gametype_name(&self, gametype: &str, loc: &Localized) -> String {
        let known = (self.game_types.iter()).find(|g| g.script.eq_ignore_ascii_case(gametype));
        let key = known.map_or(gametype, |g| &g.name);
        loc.get(key).unwrap_or(key).to_string()
    }

    /// `CG_DrawInformation` (cgame 1.1 0x3001fa10) before the first snapshot: the map's picture, the
    /// connect screen's band over its top with the game type and the map. [`load_bar`] goes over it.
    pub(crate) fn loading_screen(
        &self,
        size: (f32, f32),
        [picture, gametype, map]: [&str; 3],
        loc: &Localized,
    ) -> Vec<HudQuad> {
        let mut out = Vec::new();
        let p = self.painter(size);
        p.quad([0.0, 0.0, 640.0, 480.0], WHITE, picture, &mut out);
        p.fill([0.0, 0.0, 640.0, 100.0], [0.0, 0.0, 0.0, 1.0], &mut out);
        let gametype = self.gametype_name(gametype, loc);
        centred(&p, &gametype, 55.0, WHITE, 6, &mut out);
        centred(&p, map, 85.0, WHITE, 6, &mut out);
        out
    }

    /// The same function in a game whose server is silent after `loadingnewmap`: the new map's
    /// picture, dimmed, at `ms` of the client's clock.
    pub(crate) fn server_loads_screen(
        &self,
        size: (f32, f32),
        [picture, gametype, map]: [&str; 3],
        ms: i32,
        loc: &Localized,
    ) -> Vec<HudQuad> {
        let mut out = Vec::new();
        let p = self.painter(size);
        p.quad([0.0, 0.0, 640.0, 480.0], GREY, picture, &mut out);
        let gametype = self.gametype_name(gametype, loc);
        centred(&p, &gametype, 55.0, GREY, 3, &mut out);
        centred(&p, map, 85.0, GREY, 3, &mut out);
        let wait = loc.translate("@CGAME_WAITINGFORSERVERLOAD");
        let dots = &"..."[..((ms / 750) & 3) as usize];
        let x = 320.0 - (p.width(&wait, SCALE) / 2.0).trunc();
        p.text(&format!("{wait}{dots}"), x, 435.0, SCALE, GREY, 3, &mut out);
        out
    }
}

/// `levelshots/<map>`, or the picture of a map that has none.
pub(crate) fn map_picture(fs: &dyn AssetSource, map: &str) -> String {
    let own = format!("levelshots/{map}");
    match resolve_bundle_image(fs, &own) {
        Some(_) => own,
        None => "menu/art/unknownmap".into(),
    }
}

/// The load bar (cgame 1.1 0x30019090) with `done` of 1 filled.
pub(crate) fn load_bar(size: (f32, f32), done: f32) -> [HudQuad; 2] {
    let v = Virtual::new(size);
    [([0.5, 0.5, 0.5, 0.3], 1.0), ([1.0, 1.0, 1.0, 0.3], done)].map(|(rgba, w)| {
        // one unit inside its rect (200, 468, 240, 10)
        v.quad_fill(201.0, 469.0, 238.0 * w, 8.0, rgba, "white")
    })
}
