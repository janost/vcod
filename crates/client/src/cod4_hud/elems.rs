//! The playerstate's hudelems: their text, tweens, colours, pulse and
//! material sizes.

use vcod_cod4::hud::{self as h, HudElem};

use super::assets::Loaded;
use super::text::{glow_text, push_glow};
use super::text_height;
use super::{Cod4Hud, image_of, quad};
use crate::console::shell::Shell;
use crate::hud::cod2elem::{self, ScreenPlacement};
use crate::hud::hudelem::format_g;
use crate::hud::{HudQuad, font};
use crate::play::cod4::{Cod4Session, client_name};

impl Cod4Hud {
    /// One pass of `CG_Draw2dHudElems`, by `sort`. Waypoints (in the world) are left out.
    pub(super) fn draw_elems(
        &self,
        l: &Loaded,
        s: &Cod4Session,
        elems: &[HudElem],
        foreground: bool,
        sp: &ScreenPlacement,
        now: i32,
        shell: &Shell,
        out: &mut Vec<HudQuad>,
    ) {
        let mut order: Vec<&HudElem> = elems
            .iter()
            .filter(|e| (e.flags & h::HE_FLAG_FOREGROUND != 0) == foreground)
            .filter(|e| e.kind != h::kind::WAYPOINT)
            .collect();
        order.sort_by(|a, b| a.sort.total_cmp(&b.sort));
        let k = sp.virtual_to_real[1];
        for e in order {
            let rgba = colour(e.color, e.from_color, e.fade_start_time, e.fade_time, now);
            if rgba[3] <= 0.0 {
                continue;
            }
            let at = as_cod2(e);
            if e.kind == h::kind::MATERIAL {
                let name = self.configstring(s, h::CS_MATERIALS + e.material as u16);
                let Some(tex) = image_of(l, &name) else {
                    continue;
                };
                let (w, h) = material_size(e, now);
                let [x, y] = cod2elem::position(sp, &at, (w, h), now);
                let rw = sp.axis(0, 0.0, w, e.align_screen >> 3 & 7).1;
                let rh = sp.axis(1, 0.0, h, e.align_screen & 7).1;
                out.push(quad(x, y, rw, rh, rgba, tex, false));
                continue;
            }
            let Some(t) = self.elem_text(s, e, now, shell) else {
                continue;
            };
            let (font_enum, base) = match e.font {
                1 => (4, 0.5),
                2 => (5, 1.0 / 3.0),
                3 => (6, 0.25),
                4 => (2, 0.25),
                5 => (3, 0.25),
                _ => (0, 0.25),
            };
            let scale = base * e.font_scale;
            // `GetHudElemInfo` hands `UI_GetFontHandle` the real scale,
            // which scales it again.
            let f = l.fonts.pick(font_enum, scale * k, sp);
            let px = scale / f.unit_scale();
            let w = font::measure(f, &t, px);
            let h = text_height(scale);
            let [x, y] = cod2elem::position(sp, &at, (w, h), now);
            // `CG_DrawHudElemText`: the element's `glowColor`, unfaded.
            let glow = e.glow_color.map(|c| f32::from(c) / 255.0);
            if e.fx_birth_time == 0 {
                glow_text(f, &t, x, y, px * k, rgba, glow, out);
                continue;
            }
            let from = out.len();
            let cells = image_of(l, "decode_characters");
            pulse_text(f, e, &t, now, [x, y], px * k, rgba, cells.as_deref(), out);
            push_glow(f, from, px * k, glow, out);
        }
    }

    /// `None` for a kind drawn otherwise.
    pub(crate) fn elem_text(
        &self,
        s: &Cod4Session,
        e: &HudElem,
        now: i32,
        shell: &Shell,
    ) -> Option<String> {
        // `CG_TranslateHudElemMessage`: localized, then each `[{+cmd}]`
        // as its keys (the directive parse, iw3mp.exe 0x438040).
        let loc = |i: i32| -> String {
            if i == 0 {
                return String::new();
            }
            let key = self.configstring(s, h::CS_LOCALIZED_STRINGS + i as u16);
            vcod_common::localize::replace_directives(&self.message(&key), &|d| {
                self.key_binding(shell, d)
            })
        };
        let t = match e.kind {
            h::kind::TEXT => loc(e.text),
            h::kind::VALUE => format_g(e.value),
            h::kind::PLAYERNAME => {
                let n = e.value.round() as u32;
                s.client()
                    .snapshots
                    .last()
                    .and_then(|x| x.clients.iter().find(|c| c.0[0] == n))
                    .map(client_name)
                    .unwrap_or_default()
            }
            h::kind::MAPNAME => self.configstring(s, h::CS_MAP_NAME),
            h::kind::GAMETYPE => self.configstring(s, h::CS_GAME_TYPE),
            h::kind::TIMER_DOWN | h::kind::TIMER_UP => {
                let ms = elem_time(e, now) / 1000;
                let (hh, mm, ss) = (ms / 3600, ms % 3600 / 60, ms % 60);
                if hh != 0 {
                    format!("{hh}:{mm:02}:{ss:02}")
                } else {
                    format!("{mm}:{ss:02}")
                }
            }
            h::kind::TENTHS_TIMER_DOWN | h::kind::TENTHS_TIMER_UP => {
                let t = elem_time(e, now) / 100;
                let (hh, mm, ss, tt) = (t / 36000, t % 36000 / 600, t % 600 / 10, t % 10);
                if hh != 0 {
                    format!("{hh}:{mm:02}:{ss:02}.{tt}")
                } else {
                    format!("{mm}:{ss:02}.{tt}")
                }
            }
            _ => return None,
        };
        Some(h::consolidate(&loc(e.label), &t))
    }
}

/// How far into a tween `now` is, 0..=1; `None` when there is none or it is over, and the element
/// shows its end value. `start` and `length` are ms (cod4-hud.md 5).
fn tween(start: i32, length: i32, now: i32) -> Option<f32> {
    let into = now - start;
    (length > 0 && into < length).then(|| (into.max(0) as f32 / length as f32).min(1.0))
}

/// `from` toward `to` by `frac`, `to` once the tween is over.
fn tweened<const N: usize>(from: [f32; N], to: [f32; N], frac: Option<f32>) -> [f32; N] {
    match frac {
        Some(f) => std::array::from_fn(|i| from[i] + (to[i] - from[i]) * f),
        None => to,
    }
}

/// `fromColor` to `color` over `fadeTime` (cod4-hud.md 5), each byte over 255.
pub(super) fn colour(to: [u8; 4], from: [u8; 4], start: i32, time: i32, now: i32) -> [f32; 4] {
    let unit = |c: [u8; 4]| c.map(|b| f32::from(b) / 255.0);
    tweened(unit(from), unit(to), tween(start, time, now))
}

/// `fromWidth`, `fromHeight` to `width`, `height` over `scaleTime` (cod4-hud.md 5), in virtual
/// units.
pub(super) fn material_size(e: &HudElem, now: i32) -> (f32, f32) {
    let size = |w: i32, h: i32| [w as f32, h as f32];
    let [w, h] = tweened(
        size(e.from_width, e.from_height),
        size(e.width, e.height),
        tween(e.scale_start_time, e.scale_time, now),
    );
    (w, h)
}

/// An up timer's ms since `time`, a down timer's left until it, rounded up to the unit it shows (a
/// second, a tenth); never below 0.
fn elem_time(e: &HudElem, now: i32) -> i32 {
    let unit = match e.kind {
        h::kind::TIMER_DOWN => 1000,
        h::kind::TENTHS_TIMER_DOWN => 100,
        _ => return now.wrapping_sub(e.time).max(0),
    };
    e.time.wrapping_sub(now).wrapping_add(unit - 1).max(0)
}

/// A letter of a text under `setPulseFX`: what it draws and how strongly.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Letter {
    glyph: char,
    alpha: f32,
    /// The cell of `decode_characters` over the glyph's place instead.
    cell: Option<u8>,
}

/// The letters a scrambled one is drawn from (`iw3mp.exe` 0x6feb4c).
const RANDOM_LETTERS: &[u8; 62] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz1234567890";
/// How long a letter is scrambled before it goes, ms (0x613cba).
const SCRAMBLE_MS: i32 = 60;

/// The renderer's `rand` on its own seed.
fn roll(seed: &mut i32) -> i32 {
    *seed = seed.wrapping_mul(0x41c6_4e6d).wrapping_add(0x3039);
    (*seed / 0x1_0000) & 0x7fff
}

/// A cell off `cell_seed` for an odd `pick`, else the one `letter` picks.
fn scrambled(pick: i32, letter: i32, mut cell_seed: i32, alpha: f32) -> Letter {
    let odd = pick & 1 != 0;
    Letter {
        glyph: match odd {
            true => 'O',
            false => char::from(RANDOM_LETTERS[(letter % 62) as usize]),
        },
        alpha,
        cell: odd.then_some((roll(&mut cell_seed) % 16) as u8),
    }
}

/// `setPulseFX` (`iw3mp.exe` 0x613b30 and 0x613c40, cod4-hud.md 5.2): `None` for a letter that is
/// gone.
fn pulse(e: &HudElem, text: &[char], now: i32, alpha: f32) -> Vec<Option<Letter>> {
    let birth = e.fx_birth_time.min(now);
    let t = now.saturating_sub(birth);
    let (decay, length) = (e.fx_decay_start_time, e.fx_decay_duration);
    if t > decay.wrapping_add(length) {
        return Vec::new();
    }
    let count = text.len() as i32;
    let seed_of = |n: i32| 0xd3dc_167eu32.wrapping_sub((n as u32).wrapping_mul(0x3d5d_6597)) as i32;
    let whole = |&glyph: &char| {
        Some(Letter {
            glyph,
            alpha: 1.0,
            cell: None,
        })
    };
    let every = e.fx_letter_time;
    if every > 0 && t < count.wrapping_mul(every) {
        let typed = t / every;
        let quarter = (every / 4).max(1);
        let step = (t - typed * every) / quarter;
        let sum = step.wrapping_add(count).wrapping_add(typed);
        let mut seed = seed_of(sum.wrapping_add(birth));
        let r = roll(&mut seed);
        let mut out: Vec<_> = text[..typed as usize].iter().map(whole).collect();
        out.push(Some(scrambled(r, r, seed, 192.0 / 255.0)));
        return out;
    }
    if t <= decay {
        return text.iter().map(whole).collect();
    }
    let t = t.saturating_sub(decay);
    let mut seed = seed_of(count.wrapping_add(birth));
    let steps = (f64::from((f64::from(length) / 1000.0) as f32) * 30.0) as i32;
    text.iter()
        .map(|c| {
            let r = roll(&mut seed);
            let goes = r.checked_rem(steps)? * (length / steps);
            if t >= goes {
                return None;
            }
            if t.saturating_add(SCRAMBLE_MS) < goes {
                return whole(c);
            }
            let sum = t.wrapping_add(*c as i32).wrapping_add(birth);
            let mut own = sum;
            let r = roll(&mut own);
            let letter = roll(&mut own);
            let left = (goes - t) as f32 / SCRAMBLE_MS as f32;
            let faded = (alpha * 255.0 * left).round_ties_even() / 255.0;
            Some(scrambled(r, letter, seed, faded))
        })
        .collect()
}

/// A scrambled letter is centred on the place of the one it stands for; `cells` is the decode
/// material's image.
fn pulse_text(
    f: &font::Font,
    e: &HudElem,
    text: &str,
    now: i32,
    [x, y]: [f32; 2],
    scale: f32,
    rgba: [f32; 4],
    cells: Option<&str>,
    out: &mut Vec<HudQuad>,
) {
    let px = f.glyph_scale * f.unit_scale() * scale;
    let (letters, colours): (Vec<char>, Vec<[f32; 4]>) = font::coloured(text, rgba).unzip();
    let glyph = |c: char| &f.glyphs[font::glyph_index(c)];
    let mut pen = [x, y];
    let drawn = pulse(e, &letters, now, rgba[3]);
    for ((letter, mut colour), d) in letters.into_iter().zip(colours).zip(drawn) {
        if font::line_end(f, letter, scale, x, &mut pen) {
            continue;
        }
        let [cursor, y] = pen;
        let place = glyph(letter);
        if let Some(d) = d {
            let wider = place.image_width - glyph(d.glyph).image_width;
            let at = cursor + wider as f32 * 0.5 * px;
            colour[3] *= d.alpha;
            let from = out.len();
            let style = font::TextStyle::Shadow(0.8 * rgba[3]);
            let glyph = d.glyph.to_string();
            font::layout(f, &glyph, [at, y], scale, None, colour, style, 1.0, out);
            if let (Some(cell), Some(cells)) = (d.cell, cells) {
                let [u0, u1] = [cell, cell + 1].map(|c| f32::from(c) / 16.0);
                for q in &mut out[from..] {
                    q.uvs = [[u0, 0.0], [u1, 0.0], [u1, 1.0], [u0, 1.0]];
                    q.texture = cells.into();
                }
            }
        }
        pen[0] += place.advance * px;
    }
}

/// The fields `cod2elem::position` places by, which CoD4 packs as CoD2.
fn as_cod2(e: &HudElem) -> vcod_cod2::hudelem::HudElem {
    vcod_cod2::hudelem::HudElem {
        kind: e.kind,
        x: e.x,
        y: e.y,
        align_org: e.align_org,
        align_screen: e.align_screen,
        from_x: e.from_x,
        from_y: e.from_y,
        from_align_org: e.from_align_org,
        from_align_screen: e.from_align_screen,
        move_start_time: e.move_start_time,
        move_time: e.move_time,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::tests::replay;

    /// 0x613b30, 0x613c40.
    #[test]
    fn pulse_fx_types_the_letters_in_then_takes_them_apart() {
        let e = HudElem {
            fx_birth_time: 1000,
            fx_letter_time: 100,
            fx_decay_start_time: 2000,
            fx_decay_duration: 1000,
            ..Default::default()
        };
        let text: Vec<char> = "HELLO".chars().collect();
        let at = |now, alpha| -> Vec<Option<(char, u8, bool)>> {
            let drawn = pulse(&e, &text, now, alpha);
            let what = |l: Letter| (l.glyph, (l.alpha * 255.0).round() as u8, l.cell.is_some());
            drawn.into_iter().map(|l| l.map(what)).collect()
        };
        let whole = |c| Some((c, 255, false));
        let typed = at(1250, 1.0);
        assert_eq!(typed[..2], [whole('H'), whole('E')]);
        assert_eq!((typed.len(), typed[2].unwrap().1), (3, 192), "{typed:?}");
        assert_eq!(at(3000, 1.0), ['H', 'E', 'L', 'L', 'O'].map(whole));
        let [e_, l] = ['E', 'L'].map(whole);
        let decay = [
            (3050, 1.0, [None, e_, l, l, whole('O')]),
            (3150, 1.0, [None, e_, l, l, Some(('O', 64, true))]),
            (3200, 1.0, [None, e_, Some(('m', 132, false)), l, None]),
            (3250, 1.0, [None, e_, None, Some(('O', 60, true)), None]),
            (
                3250,
                128.0 / 255.0,
                [None, e_, None, Some(('O', 30, true)), None],
            ),
            (3400, 1.0, [None, Some(('R', 123, false)), None, None, None]),
            (3450, 1.0, [None; 5]),
        ];
        for (now, alpha, want) in decay {
            assert_eq!(at(now, alpha), want, "at {now}, text alpha {alpha}");
        }
        assert_eq!(at(4001, 1.0), []);
        let none = HudElem {
            fx_decay_duration: 0,
            ..e
        };
        assert_eq!(pulse(&none, &text, 3000, 1.0).len(), 5, "no decay time");
        let hostile = [(i32::MIN, 1, 0), (0, i32::MIN, i32::MIN), (1, i32::MAX, 33)];
        for (fx_birth_time, fx_decay_start_time, fx_decay_duration) in hostile {
            let e = HudElem {
                fx_birth_time,
                fx_decay_start_time,
                fx_decay_duration,
                ..e
            };
            pulse(&e, &text, 5000, 1.0);
        }
    }

    /// `fadeOverTime`, `scaleOverTime` and the timers.
    #[test]
    fn hudelem_tweens_over_time() {
        let e = HudElem {
            width: 100,
            height: 20,
            from_width: 10,
            from_height: 4,
            scale_start_time: 1000,
            scale_time: 400,
            time: 5000,
            ..Default::default()
        };
        let sizes: Vec<_> = [900, 1000, 1100, 1300, 1400, 2000]
            .map(|t| (material_size(&e, t), material_size(&e, t).1))
            .into();
        assert_eq!(
            sizes,
            [
                ((10.0, 4.0), 4.0),
                ((10.0, 4.0), 4.0),
                ((32.5, 8.0), 8.0),
                ((77.5, 16.0), 16.0),
                ((100.0, 20.0), 20.0),
                ((100.0, 20.0), 20.0),
            ]
        );
        let still = HudElem { scale_time: 0, ..e };
        assert_eq!(material_size(&still, 1100), (100.0, 20.0));
        assert_eq!(material_size(&still, 1100).1, 20.0);
        let (to, from) = ([255, 0, 102, 255], [0, 255, 0, 0]);
        assert_eq!(colour(to, from, 1000, 500, 900), [0.0, 1.0, 0.0, 0.0]);
        assert_eq!(colour(to, from, 1000, 500, 1250), [0.5, 0.5, 0.2, 0.5]);
        assert_eq!(colour(to, from, 1000, 500, 1500), [1.0, 0.0, 0.4, 1.0]);
        assert_eq!(colour(to, from, 1000, 0, 900), [1.0, 0.0, 0.4, 1.0]);
        let timer = |kind| HudElem { kind, ..e };
        let ms = |kind, now| elem_time(&timer(kind), now);
        assert_eq!(ms(h::kind::TIMER_DOWN, 3000), 2999);
        assert_eq!(ms(h::kind::TIMER_DOWN, 4001), 1998);
        assert_eq!(ms(h::kind::TIMER_DOWN, 6000), 0);
        assert_eq!(ms(h::kind::TENTHS_TIMER_DOWN, 4950), 149);
        assert_eq!(ms(h::kind::TENTHS_TIMER_DOWN, 5200), 0);
        assert_eq!(ms(h::kind::TIMER_UP, 5300), 300);
        assert_eq!(ms(h::kind::TENTHS_TIMER_UP, 4000), 0);
        assert_eq!(ms(h::kind::CLOCK_DOWN, 5300), 300);
    }

    /// cod4-hud.md 13: 15 s of "Waiting for teams to be ready...", then 5 s of "Match begins in:",
    /// both gone at 19800 and both `hideWhenInMenu`.
    #[test]
    fn prematch_capture_draws_the_wait_text_and_the_countdown() {
        let shell = Shell::cod4();
        let mut seen = std::collections::BTreeMap::<String, (i32, i32)>::new();
        let mut hidden = None;
        let (mut before, mut after) = (0, 0);
        let (mut hud, s) = replay("play-1.7-prematch.txt", |hud, s, now| {
            let Some(snap) = s.client().snapshots.last() else {
                return;
            };
            for e in h::hud_elems(&snap.ps).iter().filter(|e| e.sort == 1001.0) {
                assert_ne!(e.flags & h::HE_FLAG_HIDE_WHEN_IN_MENU, 0);
                if let Some(t) = hud.elem_text(s, e, now, &shell) {
                    seen.entry(t).or_insert((now, now)).1 = now;
                }
            }
            if hidden.is_none() && now > 10_000 && hud.loaded.as_ref().is_some_and(Option::is_some)
            {
                let size = (640.0, 480.0);
                let shown = hud.build(s, size, now, None, &shell).len();
                let gs = s.gamestate().unwrap().clone();
                let (defs, tables) = hud.script_menus().unwrap();
                s.menus.set_defs(defs.clone(), tables.clone());
                s.menus.command(b"t 8", &gs);
                assert!(s.menus.open().is_some());
                let menu = hud.build(s, size, now, None, &shell).len();
                s.menus.command(b"u", &gs);
                hidden = Some(shown - menu);
            }
            // `ui_hud_hardcore` reads 1 until the prematch's end clears it
            // (`d 247 0`, level time 19850): no ammo counter till then.
            if let Some(Some(l)) = &hud.loaded {
                let snap = s.client().snapshots.last().unwrap();
                if hud.hardcore(s) {
                    before = now;
                    let n = hud.weapon_info(l, s, snap, &hud.env(s, 0, &shell), 0).len();
                    assert!(now < 9300 || n > 0, "the weapon info is there to hide");
                } else if after == 0 && now > 9200 {
                    after = now;
                }
            }
        });
        if hud.loaded.is_none() {
            return;
        }
        hud.cs.insert(17, "mp_crash".into());
        hud.cs.insert(18, "war".into());
        for (kind, name) in [(4, "mp_crash"), (5, "war")] {
            let e = HudElem {
                kind,
                ..Default::default()
            };
            assert_eq!(hud.elem_text(&s, &e, 0, &shell).as_deref(), Some(name));
        }
        let span = |t: &str| {
            *seen
                .get(t)
                .unwrap_or_else(|| panic!("no {t:?} in {seen:?}"))
        };
        let wait = span("Waiting for teams to be ready...");
        let begins = span("Match begins in: ");
        assert!(
            wait.0 < 7000 && (14_700..14_800).contains(&wait.1),
            "{wait:?}"
        );
        assert!((14_700..14_800).contains(&begins.0), "{begins:?}");
        assert!((19_700..19_800).contains(&begins.1), "{begins:?}");
        // The 15 s wait counts from 0:09 at the join; the 5 s one from 0:05.
        assert_eq!(span("0:09").0, wait.0);
        assert!(span("0:05").1 > begins.0 && span("0:01").1 == begins.1);
        assert_eq!(seen.len(), 11, "{seen:?}");
        // The wait line's glyphs and its timer's (31 + 4 letters, a shadow each), and the spawn's
        // other `hideWhenInMenu` elements.
        assert!(hidden.is_some_and(|n| n >= 2 * (31 + 4)), "{hidden:?}");
        assert!(
            (19_700..20_000).contains(&before) && after > before,
            "{before} {after}"
        );
    }
}
