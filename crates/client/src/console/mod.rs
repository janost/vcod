//! The drop-down console: scrollback, input line, history, completion and
//! the retail look (`Con_DrawSolidConsole`, docs/research/cod11-console.md).
//! [`shell`] runs what is typed into it.

pub mod keys;
pub mod log;
pub mod rcon;
pub mod shell;

use std::collections::VecDeque;

use winit::keyboard::KeyCode;

use crate::hud::HudQuad;
use crate::hud::cod2elem::ScreenPlacement;
use crate::hud::font::{self, Font, TextStyle};
use vcod_common::game::Game;
use vcod_common::pk3::Pk3Fs;

const SCROLLBACK_LINES: usize = 1024;
/// Retail's history ring (`& 0x1f`) and field size.
const HISTORY: usize = 32;
pub const FIELD_MAX: usize = 255;
/// Retail's console cell and row, window px at any resolution; times [`scale`].
const CHAR_W: f32 = 8.0;
const ROW_H: f32 = 16.0;
/// Rows a Page Up / Page Down or a wheel notch moves.
const PAGE_ROWS: usize = 2;
/// The `console` shader is `$whiteimage` at `rgbGen constLighting 0.15`.
const BACKGROUND: [f32; 4] = [0.15, 0.15, 0.15, 1.0];
const SEPARATOR: [f32; 4] = [0.0, 0.0, 0.0, 0.6];
const WHITE: [f32; 4] = [1.0; 4];

pub struct Console {
    pub open: bool,
    /// Drawn height as a fraction of the screen; slides toward the target.
    frac: f32,
    lines: VecDeque<String>,
    /// Wrapped rows scrolled back from the newest.
    scroll: usize,
    /// What the last [`Self::build`] wrapped at.
    cols: usize,
    /// At most [`FIELD_MAX`] chars, one wire byte each.
    field: String,
    /// In chars of `field`.
    cursor: usize,
    history: Vec<String>,
    /// `history.len()` while editing a fresh line.
    history_pos: usize,
    /// `fontImage_18`, retail's `consoleFont`. `None` draws no text.
    font: Option<Font>,
    game: Game,
}

/// Whether a text field takes `c`: what the game's font draws and its server keeps. CoD1's and UO's
/// wire turns a byte over 0x7f into `.`; CoD2 and CoD4 carry it, as Latin-1.
pub fn typed(c: char, game: Game) -> bool {
    match c {
        ' '..='~' => true,
        '\u{a0}'..='\u{ff}' => game != Game::Cod1,
        _ => false,
    }
}

impl Console {
    pub fn new(fs: &Pk3Fs) -> Console {
        let font = match font::load_font(fs, 18) {
            Ok(f) => Some(f),
            Err(e) => {
                ::log::warn!("console: {e}, drawing no text");
                None
            }
        };
        Console::with_font(font, fs.game())
    }

    /// A console drawing in `font`: CoD4's is a zone's `consoleFont`
    /// (`cod4_hud::console_font`), its iwds holding no `.dat` font.
    pub fn with_font(font: Option<Font>, game: Game) -> Console {
        Console {
            open: false,
            frac: 0.0,
            lines: VecDeque::new(),
            scroll: 0,
            cols: columns(0.0, 1.0),
            field: String::new(),
            cursor: 0,
            history: Vec::new(),
            history_pos: 0,
            font,
            game,
        }
    }

    /// `toggleconsole` (CoDMP.exe 0x4083a0) clears the field either way.
    pub fn toggle(&mut self) {
        self.open = !self.open;
        self.field.clear();
        self.cursor = 0;
        self.history_pos = self.history.len();
    }

    pub fn print(&mut self, text: &str) {
        for line in text.lines() {
            if self.lines.len() == SCROLLBACK_LINES {
                self.lines.pop_front();
            }
            // The rows on screen stay while the player reads back.
            if self.scroll > 0 {
                self.scroll += wrap(line, self.cols).len();
            }
            self.lines.push_back(line.to_string());
        }
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.scroll = 0;
    }

    /// Takes what the logger and [`log::print`] collected since last frame.
    pub fn drain_log(&mut self) {
        for line in log::drain() {
            self.print(&line);
        }
    }

    pub fn scroll(&mut self, up: bool) {
        self.scroll = if up {
            self.scroll + PAGE_ROWS
        } else {
            self.scroll.saturating_sub(PAGE_ROWS)
        };
    }

    /// What a line [`Self::key`] submitted runs ([`command_for`]). A line
    /// [`rcon_typed_as_chat`] catches runs nothing and goes back into the
    /// field with its slash.
    pub fn run_line(&mut self, line: &str, in_game: bool) -> Option<String> {
        if let Some(meant) = rcon_typed_as_chat(line, in_game) {
            log::print("Not sent as chat: put / before a command.");
            self.set_field(meant.chars().take(FIELD_MAX).collect());
            return None;
        }
        command_for(line, in_game)
    }

    /// A key while the console is open. Returns the submitted line on Enter,
    /// echoed to the scrollback as retail's `]%s`. `complete` lists the
    /// command and cvar names for a prefix.
    pub fn key(
        &mut self,
        code: KeyCode,
        text: Option<&str>,
        complete: impl FnOnce(&str) -> Vec<String>,
    ) -> Option<String> {
        match code {
            KeyCode::Enter | KeyCode::NumpadEnter => {
                let line = std::mem::take(&mut self.field);
                self.cursor = 0;
                log::print(&format!("]{line}"));
                if !line.trim().is_empty() {
                    if self.history.last() != Some(&line) {
                        if self.history.len() == HISTORY {
                            self.history.remove(0);
                        }
                        self.history.push(line.clone());
                    }
                    self.scroll = 0;
                }
                self.history_pos = self.history.len();
                return Some(line);
            }
            KeyCode::Tab => self.complete(complete),
            KeyCode::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                self.field.remove(self.cursor_byte());
            }
            KeyCode::Delete if self.cursor < self.field_chars() => {
                self.field.remove(self.cursor_byte());
            }
            KeyCode::ArrowLeft => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::ArrowRight => self.cursor = (self.cursor + 1).min(self.field_chars()),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.field_chars(),
            KeyCode::ArrowUp if self.history_pos > 0 => {
                self.history_pos -= 1;
                self.recall();
            }
            KeyCode::ArrowDown if self.history_pos < self.history.len() => {
                self.history_pos += 1;
                self.recall();
            }
            KeyCode::PageUp => self.scroll(true),
            KeyCode::PageDown => self.scroll(false),
            _ => {
                for c in text.unwrap_or("").chars() {
                    if typed(c, self.game) && c != '`' && c != '~' && self.field_chars() < FIELD_MAX
                    {
                        self.field.insert(self.cursor_byte(), c);
                        self.cursor += 1;
                    }
                }
            }
        }
        None
    }

    fn recall(&mut self) {
        let line = self.history.get(self.history_pos).cloned();
        self.set_field(line.unwrap_or_default());
    }

    /// The cursor at the end.
    fn set_field(&mut self, text: String) {
        self.field = text;
        self.cursor = self.field_chars();
    }

    fn field_chars(&self) -> usize {
        self.field.chars().count()
    }

    /// The cursor's byte index into `field`.
    fn cursor_byte(&self) -> usize {
        let at = self.field.char_indices().nth(self.cursor);
        at.map_or(self.field.len(), |(i, _)| i)
    }

    /// Retail's completion: one match replaces the command word and adds a
    /// space, several are listed and the word runs to their common prefix.
    /// Only the first word completes.
    fn complete(&mut self, names: impl FnOnce(&str) -> Vec<String>) {
        let slash = self.field.starts_with(['/', '\\']);
        let word = self.field.trim_start_matches(['/', '\\']);
        if word.is_empty() || word.contains(' ') {
            return;
        }
        // A name a server or a config made with other characters may not fit the wire's bytes.
        let matches: Vec<String> = names(word)
            .into_iter()
            .filter(|n| n.bytes().all(|b| (b' '..=b'~').contains(&b)))
            .collect();
        let prefix = if slash { &self.field[..1] } else { "" };
        match matches.as_slice() {
            [] => {}
            [one] => self.set_field(format!("{prefix}{one} ")),
            many => {
                log::print(&format!("]{}", self.field));
                for m in many {
                    log::print(&format!("    {m}"));
                }
                self.set_field(format!("{prefix}{}", common_prefix(many)));
            }
        }
    }

    /// Slides toward its target: half the screen open, gone closed, the
    /// whole screen at once when `full` (disconnected with no menu up). Retail
    /// moves `scr_conspeed` screens a second.
    pub fn update(&mut self, dt_ms: f32, conspeed: f32, full: bool) {
        if full {
            self.frac = 1.0;
            return;
        }
        let target = if self.open { 0.5 } else { 0.0 };
        let step = dt_ms * conspeed * 0.001;
        self.frac = if self.frac < target {
            (self.frac + step).min(target)
        } else {
            (self.frac - step).max(target)
        };
    }

    /// Whether anything of it is on screen.
    pub fn visible(&self) -> bool {
        self.frac > 0.0
    }

    /// The console as HUD quads for a `w` x `h` window, drawn over
    /// everything else, its text `k` times retail's size. `realtime_ms`
    /// blinks the cursor.
    pub fn build(&mut self, w: f32, h: f32, k: f32, realtime_ms: u64) -> Vec<HudQuad> {
        let mut out = Vec::new();
        let lines = (self.frac * h).min(h).floor();
        if lines <= 0.0 {
            return out;
        }
        // The background and the separator are placed on the 640x480 grid.
        let sy = h / 480.0;
        let mut y = self.frac * 480.0 - 2.0;
        if y < 1.0 {
            y = 0.0;
        } else {
            out.push(rect(0.0, 0.0, w, y * sy, BACKGROUND));
        }
        out.push(rect(0.0, y * sy, w, 2.0 * sy, SEPARATOR));

        if self.font.is_none() {
            return out;
        }
        self.cols = columns(w, k);
        let (char_w, row_h) = (CHAR_W * k, ROW_H * k);
        // The newest first, as far back as the window reaches.
        let reach = self.scroll + (lines / row_h) as usize + 1;
        let mut rows: Vec<String> = Vec::new();
        for l in self.lines.iter().rev() {
            if rows.len() > reach {
                break;
            }
            rows.extend(wrap(l, self.cols).into_iter().rev());
        }
        self.scroll = self.scroll.min(rows.len().saturating_sub(1));
        let text = |out: &mut Vec<HudQuad>, s: &str, x: f32, row_y: f32| {
            self.text(out, s, x, row_y, k);
        };

        let version = concat!("vcod ", env!("VCOD_VERSION"));
        text(
            &mut out,
            version,
            w - version.len() as f32 * char_w,
            lines - 18.0 * k,
        );

        let mut row_y = lines - 48.0 * k;
        if self.scroll > 0 {
            for col in (0..self.cols).step_by(4) {
                text(&mut out, "^", char_w + col as f32 * char_w, row_y);
            }
            row_y -= row_h;
        }
        for row in rows.iter().skip(self.scroll) {
            if row_y < -row_h {
                break;
            }
            text(&mut out, row, char_w, row_y);
            row_y -= row_h;
        }

        let input_y = lines - 32.0 * k;
        text(&mut out, "]", char_w, input_y);
        text(&mut out, &self.field, 2.0 * char_w, input_y);
        if (realtime_ms >> 8) & 1 == 0 {
            let x = 2.0 * char_w + self.cursor as f32 * char_w;
            text(&mut out, "_", x, input_y);
        }
        out
    }

    /// One line of console text at window px (CoDMP.exe 0x416a30): 8 px
    /// cells, glyphs at a third of the font's own scale, the baseline 16 px
    /// below `row_y`, all `k` times.
    fn text(&self, out: &mut Vec<HudQuad>, s: &str, x: f32, row_y: f32, k: f32) {
        self.text_at(out, s, x, row_y + ROW_H * k, CHAR_W * k, k);
    }

    /// Console-font text with its baseline at `baseline`, `cell` px a
    /// character and the glyphs `k` times their window px size.
    fn text_at(&self, out: &mut Vec<HudQuad>, s: &str, x: f32, baseline: f32, cell: f32, k: f32) {
        let Some(font) = &self.font else { return };
        let scale = k / (3.0 * font.unit_scale());
        let glyph_top = k * font.max_height as f32 * font.glyph_scale / 3.0;
        let at = [x, baseline - glyph_top];
        let plain = TextStyle::NORMAL;
        font::layout(font, s, at, scale, Some(cell), WHITE, plain, 1.0, out);
    }

    /// `SCR_DrawDemoRecording`. 1.1 (CoDMP.exe 0x416b10) places it at window px
    /// (5, 470), its baseline 16 px lower; 1.5 and UO (CoDMP15.exe 0x4185a0,
    /// CoDUOMP.exe 0x419a60) at (5, 479) on the 640x480 grid.
    pub fn recording_line(&self, text: &str, v1: bool, w: f32, h: f32) -> Vec<HudQuad> {
        if !v1 {
            return self.screen_text(text, 5.0, 479.0, w, h);
        }
        let mut out = Vec::new();
        self.text(&mut out, text, 5.0, 470.0, 1.0);
        out
    }

    /// 1.7's `SCR_DrawDemoRecording` (iw3mp.exe 0x474c80, cod4-demos.md 9):
    /// `fonts/consoleFont` at 16 grid units, the baseline at grid (5, 479)
    /// placed `LEFT` and `TOP` ([`ScreenPlacement::cod4`]).
    pub fn recording_line_cod4(&self, text: &str, w: f32, h: f32) -> Vec<HudQuad> {
        let Some(font) = &self.font else {
            return Vec::new();
        };
        let sp = ScreenPlacement::cod4(w, h);
        let (x, _) = sp.axis(0, 5.0, 0.0, 1);
        let (baseline, _) = sp.axis(1, 479.0, 0.0, 1);
        // Window px per glyph px; retail scales across by the grid's x.
        let s = 16.0 / font.size as f32 * sp.virtual_to_real[1];
        let mut out = Vec::new();
        let top = baseline - font.max_height as f32 * s;
        let k = s / (font.glyph_scale * font.unit_scale());
        // Style 0 sets no shadow flag (R_AddCmdDrawText 0x5f6bab).
        let plain = TextStyle::NORMAL;
        font::layout(font, text, [x, top], k, None, WHITE, plain, 1.0, &mut out);
        out
    }

    /// `text` with its baseline at (`x`, `y`) on the 640x480 virtual
    /// screen, the console font's cell scaled with it.
    pub fn screen_text(&self, text: &str, x: f32, y: f32, w: f32, h: f32) -> Vec<HudQuad> {
        let (sx, sy) = (w / 640.0, h / 480.0);
        let mut out = Vec::new();
        self.text_at(&mut out, text, x * sx, y * sy, CHAR_W * sx, sy);
        out
    }
}

/// The characters a row holds in a window `w` px wide, the text at `k`.
fn columns(w: f32, k: f32) -> usize {
    ((w.max(640.0) / (CHAR_W * k)) as usize)
        .saturating_sub(2)
        .max(1)
}

/// The size of the console's and the overlay's text in a window `h` px high, 1 for retail's:
/// `con_scale`, or with that at 0 half steps from 1080p on.
pub fn scale(con_scale: f32, h: f32) -> f32 {
    match con_scale > 0.0 {
        true => vcod_common::fguard::clamp(con_scale, 0.5, 8.0),
        false => ((h / 1080.0 * 2.0).round() / 2.0).max(1.0),
    }
}

/// `RECORDING %s: %ik`, the demo's name and its size so far in whole
/// KiB; 1.5 and UO drop the name unless `cg_showdemoname` is 1.
pub fn recording_text(name: &str, bytes: u64, show_name: bool) -> String {
    match show_name {
        true => format!("RECORDING {name}: {}k", bytes / 1024),
        false => format!("RECORDING: {}k", bytes / 1024),
    }
}

fn rect(x: f32, y: f32, w: f32, h: f32, rgba: [f32; 4]) -> HudQuad {
    HudQuad::rect([x, y, w, h], rgba, "white")
}

/// Breaks `line` every `cols` printable characters; a row that starts
/// mid-colour carries the colour code it inherits. The codes are the
/// renderer's ([`crate::hud::font::is_colour_code`]).
fn wrap(line: &str, cols: usize) -> Vec<String> {
    let mut rows = Vec::new();
    let mut row = String::new();
    let mut count = 0;
    let mut color: Option<char> = None;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '^'
            && let Some(&d) = chars.peek()
            && crate::hud::font::is_colour_code(d)
        {
            chars.next();
            row.push('^');
            row.push(d);
            color = Some(d);
            continue;
        }
        if count == cols {
            rows.push(std::mem::take(&mut row));
            count = 0;
            if let Some(d) = color {
                row.push('^');
                row.push(d);
            }
        }
        row.push(c);
        count += 1;
    }
    rows.push(row);
    rows
}

fn common_prefix(names: &[String]) -> String {
    let first = names[0].as_str();
    let mut len = first.len();
    for n in &names[1..] {
        len = first
            .bytes()
            .zip(n.bytes())
            .take(len)
            .take_while(|(a, b)| a.eq_ignore_ascii_case(b))
            .count();
    }
    first[..len].to_string()
}

/// What an entered line runs (CoDMP.exe 0x40d050, CoD2MP_s.exe 0x40ac89, iw3mp.exe 0x467485): a
/// leading `/` or `\` marks a command; in game, anything else is chat (`say`); outside one,
/// everything is a command. An empty line runs nothing.
pub fn command_for(line: &str, in_game: bool) -> Option<String> {
    if let Some(cmd) = line.strip_prefix(['/', '\\']) {
        return Some(cmd.to_string());
    }
    if line.trim().is_empty() {
        None
    } else if in_game {
        Some(format!("say {line}"))
    } else {
        Some(line.to_string())
    }
}

/// An in-game line [`command_for`] would send as chat although it starts with `rcon` and may carry
/// the password, as the command it was meant to be. CoD2 (0x40aa40) and CoD4 (0x4674fe) drop it;
/// CoD1 and UO send it, so there the check is vcod's own.
pub fn rcon_typed_as_chat(line: &str, in_game: bool) -> Option<String> {
    if !in_game || line.starts_with(['/', '\\']) {
        return None;
    }
    let meant = line.trim_start().trim_start_matches(['/', '\\']);
    let word = meant.as_bytes().get(..4)?;
    word.eq_ignore_ascii_case(b"rcon")
        .then(|| format!("/{meant}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn console() -> Console {
        Console {
            open: true,
            frac: 0.0,
            lines: VecDeque::new(),
            scroll: 0,
            cols: columns(0.0, 1.0),
            field: String::new(),
            cursor: 0,
            history: Vec::new(),
            history_pos: 0,
            font: None,
            game: Game::Cod1,
        }
    }

    /// As `cod4_hud::fonts::to_font` builds `consoleFont`, 16 px high.
    fn font() -> Font {
        let g = font::Glyph {
            height: 10,
            width: 6,
            top: 10.0,
            bearing: 1.0,
            advance: 7.0,
            image_width: 6,
            image_height: 12,
            s: 0.0,
            t: 0.0,
            s2: 1.0,
            t2: 1.0,
            page: 0,
        };
        Font {
            size: 16,
            glyphs: vec![g; 256],
            glyph_scale: 3.0,
            line_advance: 48.0,
            max_height: 10,
            page: "images/p.iwi".into(),
            pages: vec!["images/p.iwi".into()],
            codes: &font::COLORS,
        }
    }

    fn type_line(c: &mut Console, s: &str) -> Option<String> {
        c.key(KeyCode::KeyA, Some(s), |_| Vec::new());
        c.key(KeyCode::Enter, None, |_| Vec::new())
    }

    #[test]
    fn tab_completes_no_name_outside_ascii() {
        let mut c = console();
        c.key(KeyCode::KeyA, Some("ab"), |_| Vec::new());
        c.key(KeyCode::Tab, None, |_| vec!["ab\u{e9}".to_string()]);
        c.key(KeyCode::Backspace, None, |_| Vec::new());
        c.key(KeyCode::Backspace, None, |_| Vec::new());
        assert!(c.field.is_ascii());
        let mut c = console();
        c.key(KeyCode::KeyA, Some("a"), |_| Vec::new());
        c.key(KeyCode::Tab, None, |_| {
            vec!["a\u{e9}".to_string(), "a\u{e8}".to_string()]
        });
        assert_eq!(c.field, "a");
    }

    #[test]
    fn enter_submits_and_history_recalls() {
        let mut c = console();
        assert_eq!(type_line(&mut c, "echo one").as_deref(), Some("echo one"));
        type_line(&mut c, "echo two");
        c.key(KeyCode::ArrowUp, None, |_| Vec::new());
        assert_eq!(c.field, "echo two");
        c.key(KeyCode::ArrowUp, None, |_| Vec::new());
        assert_eq!(c.field, "echo one");
        c.key(KeyCode::ArrowDown, None, |_| Vec::new());
        c.key(KeyCode::ArrowDown, None, |_| Vec::new());
        assert_eq!(c.field, "");
    }

    #[test]
    fn editing_at_the_cursor() {
        let mut c = console();
        c.key(KeyCode::KeyA, Some("ac"), |_| Vec::new());
        c.key(KeyCode::ArrowLeft, None, |_| Vec::new());
        c.key(KeyCode::KeyB, Some("b"), |_| Vec::new());
        assert_eq!(c.field, "abc");
        c.key(KeyCode::Home, None, |_| Vec::new());
        c.key(KeyCode::Delete, None, |_| Vec::new());
        assert_eq!(c.field, "bc");
        // A letter of two bytes, behind and under the cursor.
        for (game, typed, left) in [(Game::Cod1, "bc", "b"), (Game::Cod2, "\u{e9}bc", "\u{e9}b")] {
            let mut c = console();
            c.game = game;
            c.key(KeyCode::KeyA, Some("\u{e9}b\u{e9}c"), |_| Vec::new());
            c.key(KeyCode::ArrowLeft, None, |_| Vec::new());
            if game == Game::Cod2 {
                c.key(KeyCode::Backspace, None, |_| Vec::new());
            }
            assert_eq!(c.field, typed, "{game:?}");
            c.key(KeyCode::Delete, None, |_| Vec::new());
            assert_eq!(c.field, left, "{game:?}");
        }
        // The toggle key never types.
        c.key(KeyCode::Backquote, Some("`"), |_| Vec::new());
        assert_eq!(c.field, "bc");
    }

    /// Whatever program copied it.
    #[test]
    fn a_paste_types_one_line_and_submits_nothing() {
        let long = "x".repeat(1_000_000);
        for (copied, field) in [
            ("connect 10.0.0.1:28960\n", "connect 10.0.0.1:28960"),
            ("say a\r\n/quit\r\n", "say a"),
            ("\n\nsay a\n", "say a"),
            ("a\u{1b}[31m\tb\0\u{7f}\u{202e}\u{9b}c", "a[31mbc"),
            ("\n", ""),
            (long.as_str(), &long[..FIELD_MAX]),
        ] {
            for game in [Game::Cod1, Game::Cod2, Game::Cod4] {
                let mut c = console();
                c.game = game;
                let text = crate::clipboard::first_line(copied, game);
                let ran = c.key(KeyCode::KeyV, Some(&text), |_| Vec::new());
                assert_eq!((ran, c.field.as_str()), (None, field), "{game:?}");
            }
        }
    }

    #[test]
    fn tab_completes_one_and_lists_many() {
        let names = |p: &str| {
            ["unbind", "unbindall", "quit"]
                .iter()
                .filter(|n| n.starts_with(p))
                .map(|n| n.to_string())
                .collect()
        };
        let mut c = console();
        c.key(KeyCode::KeyQ, Some("/qu"), |_| Vec::new());
        c.key(KeyCode::Tab, None, names);
        assert_eq!(c.field, "/quit ");
        let mut c = console();
        c.key(KeyCode::KeyU, Some("un"), |_| Vec::new());
        c.key(KeyCode::Tab, None, names);
        assert_eq!(c.field, "unbind");
    }

    #[test]
    fn lines_run_as_commands_or_chat() {
        assert_eq!(command_for("/quit", true).as_deref(), Some("quit"));
        assert_eq!(command_for("\\quit", false).as_deref(), Some("quit"));
        assert_eq!(command_for("hello", true).as_deref(), Some("say hello"));
        assert_eq!(
            command_for("connect x", false).as_deref(),
            Some("connect x")
        );
        assert_eq!(command_for("  ", true), None);
    }

    #[test]
    fn rcon_without_its_slash_is_not_sent_as_chat() {
        let mut c = console();
        for (typed, back) in [
            ("rconPassword x", "/rconPassword x"),
            ("RCON login x", "/RCON login x"),
            ("rcon_password x", "/rcon_password x"),
            ("  /rcon status", "/rcon status"),
            ("rconpasword x\u{e9}", "/rconpasword x\u{e9}"),
        ] {
            c.game = Game::Cod2;
            c.key(KeyCode::KeyA, Some(typed), |_| Vec::new());
            let line = c.key(KeyCode::Enter, None, |_| Vec::new()).unwrap();
            assert_eq!(c.run_line(&line, true), None, "{typed}");
            assert_eq!((c.field.as_str(), c.cursor), (back, back.chars().count()));
            c.field.clear();
            c.cursor = 0;
        }
        for chat in ["hello all", "reconnect", "record that", "\u{e9}\u{e9} rcon"] {
            assert_eq!(c.run_line(chat, true), Some(format!("say {chat}")));
        }
        assert_eq!(
            c.run_line("/rconPassword x", true).as_deref(),
            Some("rconPassword x")
        );
        assert_eq!(
            c.run_line("rconPassword x", false).as_deref(),
            Some("rconPassword x")
        );
        assert!(c.field.is_empty());
    }

    #[test]
    fn wrapping_carries_the_colour() {
        assert_eq!(wrap("abcdef", 4), ["abcd", "ef"]);
        assert_eq!(wrap("^1abcdef", 4), ["^1abcd", "^1ef"]);
        assert_eq!(wrap("", 4), [""]);
    }

    #[test]
    fn slides_at_conspeed_and_snaps_full() {
        let mut c = console();
        c.update(100.0, 3.0, false);
        assert!((c.frac - 0.3).abs() < 1e-6);
        c.update(100.0, 3.0, false);
        assert_eq!(c.frac, 0.5);
        c.open = false;
        c.update(1000.0, 3.0, false);
        assert_eq!(c.frac, 0.0);
        c.update(1.0, 3.0, true);
        assert_eq!(c.frac, 1.0);
    }

    #[test]
    fn draws_background_and_separator_on_the_480_grid() {
        let mut c = console();
        c.frac = 0.5;
        let q = c.build(1280.0, 960.0, 1.0, 0);
        // (0.5 * 480 - 2) * 2 = 476 px of background, a 4 px separator.
        assert_eq!(q[0].verts[2], [1280.0, 476.0]);
        assert_eq!(q[1].verts[0], [0.0, 476.0]);
        assert_eq!(q[1].verts[2], [1280.0, 480.0]);
        assert_eq!(q[1].rgba, SEPARATOR);
    }

    #[test]
    fn the_recording_line_counts_whole_kib() {
        assert_eq!(
            recording_text("demo0003", 1023, true),
            "RECORDING demo0003: 0k"
        );
        assert_eq!(recording_text("x", 5000, true), "RECORDING x: 4k");
        assert_eq!(recording_text("x", 5000, false), "RECORDING: 4k");
    }

    #[test]
    fn the_text_grows_with_the_window() {
        for (con_scale, h, k) in [
            (0.0, 480.0, 1.0),
            (0.0, 1080.0, 1.0),
            (0.0, 1440.0, 1.5),
            (0.0, 2160.0, 2.0),
            (1.0, 2160.0, 1.0),
            (3.0, 1080.0, 3.0),
            (1e9, 1080.0, 8.0),
            (1e-9, 1080.0, 0.5),
        ] {
            assert_eq!(scale(con_scale, h), k, "{con_scale} at {h}");
        }
        // Twice the window at twice the text is the same picture.
        let drawn = |w: f32, h: f32, k: f32| -> Vec<[[f32; 2]; 4]> {
            let mut c = Console::with_font(Some(font()), Game::Cod1);
            c.frac = 0.5;
            c.print(&"x".repeat(300));
            c.print("y");
            c.scroll(true);
            c.key(KeyCode::KeyA, Some("quit"), |_| Vec::new());
            let quads = c.build(w, h, k, 0);
            quads.iter().map(|q| q.verts).collect()
        };
        let half = drawn(3840.0, 2160.0, 2.0)
            .iter()
            .map(|q| q.map(|v| v.map(|p| p / 2.0)))
            .collect::<Vec<_>>();
        assert!(half == drawn(1920.0, 1080.0, 1.0));
        // Too large for its window it still has a column.
        drawn(100.0, 100.0, 8.0);
    }

    #[test]
    fn the_scroll_position_holds() {
        let mut c = Console::with_font(Some(font()), Game::Cod1);
        c.frac = 0.5;
        for n in 1..=10 {
            c.print(&"x".repeat(n));
        }
        let drawn = |c: &mut Console| -> Vec<_> {
            let quads = c.build(1280.0, 960.0, 1.0, 0);
            quads.iter().map(|q| q.verts).collect()
        };
        for _ in 0..100 {
            c.scroll(true);
        }
        let top = drawn(&mut c);
        c.scroll(false);
        assert!(drawn(&mut c) != top, "one step down leaves the top");
        c.scroll(false);
        let read = drawn(&mut c);
        // One line that wraps to two rows, and one that is empty.
        c.print(&"y".repeat(columns(1280.0, 1.0) + 5));
        c.print("\n");
        assert!(drawn(&mut c) == read, "a new line moves nothing");
        for _ in 0..100 {
            c.scroll(false);
        }
        let newest = drawn(&mut c);
        c.print("z");
        assert!(drawn(&mut c) != newest, "the newest rows follow");
    }

    /// The 4:3 grid is 1440 wide, 2.25 px a unit; the text starts from the
    /// window's left edge, not the column's.
    #[test]
    fn the_cod4_recording_line_sits_where_1_7_draws_it() {
        let c = Console::with_font(Some(font()), Game::Cod4);
        let q = c.recording_line_cod4("RE", 1920.0, 1080.0);
        assert_eq!(q.len(), 2);
        let s = 2.25;
        let (x, base) = (5.0 * s, 479.0 * s);
        let near =
            |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3;
        assert!(
            near(q[0].verts[0], [x + 1.0 * s, base - 10.0 * s]),
            "{:?}",
            q[0].verts
        );
        assert!(
            near(q[0].verts[2], [x + 7.0 * s, base + 2.0 * s]),
            "{:?}",
            q[0].verts
        );
        assert!(
            near(q[1].verts[0], [x + 8.0 * s, base - 10.0 * s]),
            "{:?}",
            q[1].verts
        );
        assert!(q.iter().all(|q| q.rgba == WHITE));
    }
}

#[cfg(test)]
mod font_tests {
    /// `fontImage_18` at a third of its `glyphScale`.
    #[test]
    fn console_glyphs_are_8_by_16_px() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let f = crate::hud::font::load_font(&fs, 18).unwrap();
        let s = f.glyph_scale / 3.0;
        for c in b"aW]_" {
            let g = &f.glyphs[*c as usize];
            assert_eq!(
                (g.image_width as f32 * s, g.image_height as f32 * s),
                (8.0, 16.0)
            );
        }
    }
}
