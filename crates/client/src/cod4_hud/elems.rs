//! The playerstate's hudelems: their text, fonts and pulse.

use vcod_cod4::hud::{self as h, HudElem};

use super::assets::Loaded;
use super::text::{glow_text, push_glow};
use super::{Cod4Hud, image_of};
use crate::console::shell::Shell;
use crate::hud::cod2elem::{self, ScreenPlacement};
use crate::hud::hudelem::{format_g, timer_text};
use crate::hud::{HudQuad, font};
use crate::play::cod4::{Cod4Session, client_name};

impl Cod4Hud {
    /// One pass of `CG_Draw2dHudElems`.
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
        let shared: Vec<_> = elems.iter().map(as_cod2).collect();
        let pass = cod2elem::Pass {
            // 0x4388e5, with 2^-30 added: a half goes up
            round: |v| (f64::from(v) + 9.313225746154785e-10).round_ties_even() as f32,
            text_unit: sp.virtual_to_real[1],
            font: &|e| {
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
                let real = scale * sp.virtual_to_real[1];
                (l.fonts.pick(font_enum, real, sp), scale)
            },
            text: &|n| self.elem_text(s, &elems[n], now, shell).unwrap_or_default(),
            image: &|i, suffix| {
                let name = s.configstring(h::CS_MATERIALS + i as u16);
                image_of(l, &(name + suffix))
            },
            // `CG_DrawHudElemText`: the element's `glowColor`, unfaded.
            draw: &|n, f, t, at, scale, rgba, out| {
                let e = &elems[n];
                let glow = e.glow_color.map(|c| f32::from(c) / 255.0);
                if e.fx_birth_time == 0 {
                    glow_text(f, t, at[0], at[1], scale, rgba, glow, false, out);
                    return;
                }
                let from = out.len();
                let cells = image_of(l, "decode_characters");
                pulse_text(f, e, t, now, at, scale, rgba, cells.as_deref(), out);
                push_glow(f, from, scale, glow, out);
            },
        };
        cod2elem::build(&pass, &shared, foreground, sp, now, out);
    }

    /// `None` for a waypoint and for a picture without a label.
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
            let key = s.configstring(h::CS_LOCALIZED_STRINGS + i as u16);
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
                    .and_then(|x| x.client(n))
                    .map(client_name)
                    .unwrap_or_default()
            }
            h::kind::MAPNAME => s.configstring(h::CS_MAP_NAME),
            h::kind::GAMETYPE => s.configstring(h::CS_GAME_TYPE),
            h::kind::TIMER_DOWN..=h::kind::TENTHS_TIMER_UP => timer_text(e.kind - 3, e.time, now),
            h::kind::MATERIAL | h::kind::CLOCK_DOWN | h::kind::CLOCK_UP if e.label != 0 => {
                String::new()
            }
            _ => return None,
        };
        Some(h::consolidate(&loc(e.label), &t))
    }
}

/// The fields [`cod2elem::build`] reads, which CoD4 packs as CoD2 does.
fn as_cod2(e: &HudElem) -> vcod_cod2::hudelem::HudElem {
    vcod_cod2::hudelem::HudElem {
        kind: e.kind,
        x: e.x,
        y: e.y,
        z: e.z,
        font_scale: e.font_scale,
        font: e.font,
        align_org: e.align_org,
        align_screen: e.align_screen,
        color: e.color,
        from_color: e.from_color,
        fade_start_time: e.fade_start_time,
        fade_time: e.fade_time,
        label: e.label,
        width: e.width,
        height: e.height,
        material: e.material,
        from_width: e.from_width,
        from_height: e.from_height,
        scale_start_time: e.scale_start_time,
        scale_time: e.scale_time,
        from_x: e.from_x,
        from_y: e.from_y,
        from_align_org: e.from_align_org,
        from_align_screen: e.from_align_screen,
        move_start_time: e.move_start_time,
        move_time: e.move_time,
        time: e.time,
        duration: e.duration,
        value: e.value,
        text: e.text,
        sort: e.sort,
        foreground: e.flags & h::HE_FLAG_FOREGROUND != 0,
    }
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
            let style = font::TextStyle::cod4(3, rgba[3], false);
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

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::tests::replay;
    use vcod_cod4::map::SamplerState;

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

    /// `setClock`, which no stock script calls: the needle halfway round its `duration`.
    #[test]
    fn a_clock_draws_its_face_and_its_needle() {
        let (mut hud, mut s) = replay("play-1.7-walk.txt", |_, _, _| {});
        let Some(l) = &mut hud.loaded else {
            return;
        };
        for name in ["dial", "dialneedle"] {
            let map = h::ColourMap {
                image: name.into(),
                state: SamplerState(0xe2),
            };
            l.images.insert(name.into(), map);
        }
        s.set_configstring_for_test(h::CS_MATERIALS + 200, "dial");
        let e = HudElem {
            kind: h::kind::CLOCK_DOWN,
            material: 200,
            width: 40,
            height: 20,
            color: [255; 4],
            time: 9000,
            duration: 10_000,
            ..Default::default()
        };
        let sp = ScreenPlacement::cod4(640.0, 480.0);
        let mut out = Vec::new();
        let (Some(l), shell) = (&hud.loaded, Shell::cod4()) else {
            unreachable!()
        };
        hud.draw_elems(l, &s, &[e], false, &sp, 4000, &shell, &mut out);
        let drawn: Vec<_> = out.iter().map(|q| (&*q.texture, q.verts[0])).collect();
        assert_eq!(drawn.len(), 2, "{drawn:?}");
        assert_eq!(drawn[0], ("images/dial.iwi", [0.0, 0.0]));
        assert_eq!(drawn[1].0, "images/dialneedle.iwi");
        super::super::tests::close(drawn[1].1, [40.0, 20.0]);
    }

    /// cod4-hud.md 13: 15 s of "Waiting for teams to be ready...", then 5 s of "Match begins in:",
    /// both gone at 19800 and both `hideWhenInMenu`.
    #[test]
    fn prematch_capture_draws_the_wait_text_and_the_countdown() {
        let shell = Shell::cod4();
        let mut seen = std::collections::BTreeMap::<String, (i32, i32)>::new();
        let mut hidden = None;
        let (mut before, mut after) = (0, 0);
        let (hud, mut s) = replay("play-1.7-prematch.txt", |hud, s, now| {
            let Some(snap) = s.client().snapshots.last() else {
                return;
            };
            for e in h::hud_elems(&snap.ps).iter().filter(|e| e.sort == 1001.0) {
                assert_ne!(e.flags & h::HE_FLAG_HIDE_WHEN_IN_MENU, 0);
                if let Some(t) = hud.elem_text(s, e, now, &shell) {
                    seen.entry(t).or_insert((now, now)).1 = now;
                }
            }
            if hidden.is_none() && now > 10_000 && hud.loaded.is_some() {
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
            if let Some(l) = &hud.loaded {
                let snap = s.client().snapshots.last().unwrap();
                if hud.server_dvar(s, "ui_hud_hardcore").as_deref() == Some("1") {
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
        s.set_configstring_for_test(17, "mp_crash");
        s.set_configstring_for_test(18, "war");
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
