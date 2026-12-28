//! `Item_TextField_HandleKey`'s edits, which the two menu runtimes share: [`super::Ui`]
//! (CoD1 and CoD2) and CoD4's `play::cod4_menus::ScriptMenus`. A [`Field`] says what the
//! item allows; the runtime keeps the text in its cvar and the [`EditPos`].

use winit::keyboard::KeyCode;

/// Whose `Item_TextField_HandleKey` an edit follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditRule {
    /// ui_mp_x86.dll 0x40012690 (cod11-front-end.md 20.5).
    Cod1,
    /// CoD2MP_s.exe 0x53d590 (cod2-fonts-menus.md 4.2.1): the cursor steps over a `^N` code
    /// whole and the paint offset keeps to its window.
    Cod2,
    /// iw3mp.exe 0x54faf0 (cod4-hud.md 12.4.1): CoD2's, and `@` types nothing.
    Cod4,
}

/// The characters a field takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Takes {
    Text,
    /// Any other character ends the edit, as in [`Takes::Decimal`].
    Digits,
    /// Digits and the decimal point.
    Decimal,
    /// `I_isforfilename` (CoD2MP_s.exe 0x44a610, iw3mp.exe 0x571a60).
    FileName,
    Upper,
}

/// An edit field's cursor and the first character it paints.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct EditPos {
    pub(crate) cursor: usize,
    pub(crate) offset: usize,
}

impl EditPos {
    /// The cursor `Item_TextField_Paint` (0x4001473c, iw3mp.exe 0x55230d) draws: its index in
    /// the painted text and `_` in overstrike, `|` else.
    pub(crate) fn drawn(self, overstrike: bool) -> Option<(usize, char)> {
        let at = self.cursor.checked_sub(self.offset)?;
        Some((at, if overstrike { '_' } else { '|' }))
    }
}

/// A key an edit field takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditKey {
    Accept,
    Cancel,
    Next,
    Prev,
    Edit(Edit),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Edit {
    Backspace,
    Delete,
    Left,
    Right,
    Home,
    End,
    Insert,
}

impl EditKey {
    /// `None` for a key that only types. The keypad's keys count with Num Lock off, when they
    /// type no `text`.
    pub(crate) fn of(code: KeyCode, text: Option<&str>) -> Option<EditKey> {
        use Edit::*;
        let pad = text.is_none_or(str::is_empty);
        Some(match code {
            KeyCode::Enter | KeyCode::NumpadEnter => EditKey::Accept,
            KeyCode::Escape => EditKey::Cancel,
            KeyCode::Tab | KeyCode::ArrowDown => EditKey::Next,
            KeyCode::Numpad2 if pad => EditKey::Next,
            KeyCode::ArrowUp => EditKey::Prev,
            KeyCode::Numpad8 if pad => EditKey::Prev,
            KeyCode::Backspace => EditKey::Edit(Backspace),
            KeyCode::Delete => EditKey::Edit(Delete),
            KeyCode::NumpadDecimal if pad => EditKey::Edit(Delete),
            KeyCode::ArrowLeft => EditKey::Edit(Left),
            KeyCode::Numpad4 if pad => EditKey::Edit(Left),
            KeyCode::ArrowRight => EditKey::Edit(Right),
            KeyCode::Numpad6 if pad => EditKey::Edit(Right),
            KeyCode::Home => EditKey::Edit(Home),
            KeyCode::Numpad7 if pad => EditKey::Edit(Home),
            KeyCode::End => EditKey::Edit(End),
            KeyCode::Numpad1 if pad => EditKey::Edit(End),
            KeyCode::Insert => EditKey::Edit(Insert),
            KeyCode::Numpad0 if pad => EditKey::Edit(Insert),
            _ => return None,
        })
    }
}

/// What [`Field::type_char`] did with a character.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Typed {
    /// The text to set, `None` for a character it dropped. `next`: the cursor stands at
    /// `maxChars` and `maxCharsGotoNext` steps on, as Tab does.
    Stays {
        text: Option<String>,
        next: bool,
    },
    Ended,
}

/// What an item says of its edits.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Field {
    pub(crate) rule: EditRule,
    pub(crate) takes: Takes,
    /// `maxChars` and `maxPaintChars`; 0 is no limit.
    pub(crate) max_chars: usize,
    pub(crate) max_paint: usize,
    /// `maxCharsGotoNext`.
    pub(crate) goto_next: bool,
}

/// `MAX_EDITFIELD` less one: an insert stops at 255 characters (0x400127ca, iw3mp.exe 0x54fd57).
const EDIT_MAX: usize = 255;

impl Field {
    /// `edit` on `value` at `pos`; the text to set, `None` when it only moved the cursor.
    pub(crate) fn edit(
        &self,
        value: &str,
        pos: &mut EditPos,
        overstrike: &mut bool,
        edit: Edit,
    ) -> Option<String> {
        let mut buf = Buf::read(value, self, pos);
        match edit {
            Edit::Backspace => {
                buf.erase_before(pos.cursor);
                let text = buf.text();
                match self.rule {
                    EditRule::Cod1 if pos.cursor > 0 => self.step_back(pos),
                    EditRule::Cod1 => {}
                    // The cvar is read back before the cursor steps (0x53d659, 0x54fc0a).
                    EditRule::Cod2 | EditRule::Cod4 => {
                        Buf::read(&text, self, pos).step(self, pos, -1);
                    }
                }
                return Some(text);
            }
            Edit::Delete if pos.cursor < buf.len => {
                buf.erase_before(pos.cursor + 1);
                return Some(buf.text());
            }
            Edit::Delete => {}
            Edit::Left if self.rule == EditRule::Cod1 => self.step_back(pos),
            Edit::Left => buf.step(self, pos, -1),
            // Right (0x40012a92): past `maxPaintChars` the paint offset follows.
            Edit::Right if self.rule == EditRule::Cod1 => {
                if pos.cursor < buf.len {
                    if self.max_paint != 0 && pos.cursor >= self.max_paint {
                        pos.offset += 1;
                    }
                    pos.cursor += 1;
                }
            }
            Edit::Right => buf.step(self, pos, 1),
            Edit::Home => *pos = EditPos::default(),
            // End (0x40012a47): with no `maxPaintChars` the offset goes to the end too, so the
            // field paints nothing until Home or a click.
            Edit::End if self.rule == EditRule::Cod1 => {
                pos.cursor = buf.len;
                if buf.len > self.max_paint {
                    pos.offset = buf.len - self.max_paint;
                }
            }
            Edit::End => {
                pos.cursor = buf.len;
                buf.window(self, pos);
            }
            Edit::Insert => *overstrike = !*overstrike,
        }
        None
    }

    /// A typed character at the cursor (0x400127b6..0x40012845, CoD2MP_s.exe
    /// 0x53d6e9..0x53d87a, iw3mp.exe 0x54fcaa..0x54fef5).
    pub(crate) fn type_char(
        &self,
        value: &str,
        pos: &mut EditPos,
        overstrike: bool,
        c: char,
    ) -> Typed {
        let dropped = |next| Typed::Stays { text: None, next };
        let named = c.is_ascii_alphanumeric() || c == '_' || c == '-';
        // A quote would end the `set` line's quoted value early.
        if c.is_control()
            || c == '"'
            || (c == '@' && self.rule == EditRule::Cod4)
            || (self.takes == Takes::FileName && !named)
        {
            return dropped(false);
        }
        let c = match self.takes {
            Takes::Digits if !c.is_ascii_digit() => return Typed::Ended,
            // The language's decimal point is stored as `.` (0x53d72e, 0x54fd0b); vcod's is
            // always `.`.
            Takes::Decimal if !c.is_ascii_digit() && c != '.' => return Typed::Ended,
            Takes::Upper => c.to_ascii_uppercase(),
            _ => c,
        };
        let mut buf = Buf::read(value, self, pos);
        let max = self.max_chars;
        if overstrike {
            if max != 0 && pos.cursor >= max {
                return dropped(self.goto_next);
            }
        } else {
            if buf.len >= EDIT_MAX || (max != 0 && buf.len >= max) {
                return dropped(false);
            }
            let at = pos.cursor.min(buf.len + 1);
            buf.chars.copy_within(at..buf.len + 1, at + 1);
        }
        let Some(slot) = buf.chars.get_mut(pos.cursor) else {
            return dropped(false);
        };
        *slot = c;
        let text = buf.text();
        match self.rule {
            EditRule::Cod1 => {
                if pos.cursor < buf.len + 1 {
                    pos.cursor += 1;
                    if self.max_paint != 0 && pos.cursor > self.max_paint {
                        pos.offset += 1;
                    }
                }
            }
            // The cvar read back, the cursor one step on (0x53d7c0, 0x54fdbe).
            EditRule::Cod2 | EditRule::Cod4 => Buf::read(&text, self, pos).step(self, pos, 1),
        }
        Typed::Stays {
            text: Some(text),
            next: self.goto_next && max != 0 && pos.cursor >= max,
        }
    }

    /// `value` from the paint offset, at most `maxPaintChars`. The renderers of CoD2
    /// (`gfx_d3d_mp_x86_s.dll` 0x10032a30, 0x10032c86) and CoD4 count glyphs only, so colour
    /// codes take none of them.
    pub(crate) fn painted(&self, value: &str, pos: EditPos) -> String {
        let from: String = value.chars().skip(pos.offset).collect();
        match self.max_paint {
            0 => from,
            n if self.rule == EditRule::Cod1 => from.chars().take(n).collect(),
            n => super::paint::truncate_visible(&from, n),
        }
    }

    /// CoD1's Left (0x40012a70).
    fn step_back(&self, pos: &mut EditPos) {
        pos.cursor = pos.cursor.saturating_sub(1);
        if pos.cursor < pos.offset {
            pos.offset -= 1;
        }
    }
}

/// `Item_TextField_HandleKey`'s 1024-byte buffer (0x40012690), NUL-padded,
/// `len` held to `maxChars`. The edits move characters as its `memmove`s do, so
/// a cursor past the text leaves a gap that ends it.
struct Buf {
    chars: Vec<char>,
    len: usize,
}

impl Buf {
    fn read(value: &str, field: &Field, pos: &mut EditPos) -> Buf {
        let mut chars: Vec<char> = value.chars().take(1023).collect();
        let max = field.max_chars;
        let len = match max {
            0 => chars.len(),
            max => chars.len().min(max),
        };
        chars.resize(1024, '\0');
        // CoD2 and CoD4 end the text at `maxChars` (0x53d5c5..0x53d61a, 0x54fb74..0x54fb9a),
        // CoD4 the cursor too.
        if field.rule != EditRule::Cod1 {
            chars[len] = '\0';
        }
        if field.rule == EditRule::Cod4 && max != 0 {
            pos.cursor = pos.cursor.min(max);
        }
        Buf { chars, len }
    }

    /// The text up to the first NUL.
    fn text(&self) -> String {
        self.chars.iter().take_while(|&&c| c != '\0').collect()
    }

    /// The character left of `at` goes (0x4001271a, 0x40012ac6).
    fn erase_before(&mut self, at: usize) {
        if at > 0 {
            let at = at.min(self.len + 1);
            self.chars.copy_within(at..self.len + 1, at - 1);
        }
    }

    /// The cursor `n` characters on, then the paint offset.
    fn step(&self, field: &Field, pos: &mut EditPos, n: i32) {
        pos.cursor = self.stepped(pos.cursor, n);
        self.window(field, pos);
    }

    /// CoD2's cursor step (0x546da0, iw3mp.exe 0x558b20): `n` characters on from `from`, or
    /// `-n` back, a `^N` code (N a digit) passing whole and counting none.
    /// Forward stops at the NUL and passes the codes after the last step.
    fn stepped(&self, from: usize, n: i32) -> usize {
        let at = |i: usize| self.chars.get(i).copied().unwrap_or('\0');
        let mut pos = from;
        let mut n = n;
        if n <= 0 {
            while pos != 0 && n != 0 {
                if pos >= 2 && at(pos - 2) == '^' && at(pos - 1).is_ascii_digit() {
                    pos -= 2;
                } else {
                    pos -= 1;
                    n += 1;
                }
            }
            return pos;
        }
        loop {
            while at(pos) == '^' && at(pos + 1).is_ascii_digit() {
                pos += 2;
            }
            if at(pos) == '\0' || n == 0 {
                return pos;
            }
            pos += 1;
            n -= 1;
        }
    }

    /// CoD2's paint-offset fixup (0x53d550, iw3mp.exe 0x54fab0): the offset comes down to the
    /// cursor, or up to `maxPaintChars` characters back from it.
    fn window(&self, field: &Field, pos: &mut EditPos) {
        if pos.offset > pos.cursor {
            pos.offset = pos.cursor;
        } else if field.max_paint != 0 {
            let lo = self.stepped(pos.cursor, -(field.max_paint as i32));
            pos.offset = pos.offset.max(lo);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_rule_steps_and_types_as_its_game_does() {
        use Edit::*;
        let field = |rule| Field {
            rule,
            takes: Takes::Text,
            max_chars: 6,
            max_paint: 2,
            goto_next: true,
        };
        // After each edit the cursor and the paint offset.
        let run = |rule, edits: &[Edit]| {
            let mut pos = EditPos::default();
            let at = edits.iter().map(|&e| {
                field(rule).edit("ab^1cd", &mut pos, &mut true, e);
                (pos.cursor, pos.offset)
            });
            at.collect::<Vec<_>>()
        };
        let edits = [End, Left, Left, Left, Right, Home];
        let stepped = [(6, 4), (5, 4), (4, 4), (1, 1), (4, 1), (0, 0)];
        assert_eq!(run(EditRule::Cod4, &edits), stepped);
        assert_eq!(run(EditRule::Cod2, &edits), stepped);
        assert_eq!(
            run(EditRule::Cod1, &edits),
            [(6, 4), (5, 4), (4, 4), (3, 3), (4, 4), (0, 0)],
            "a code is two characters"
        );

        let typed = |rule, takes, c| {
            let mut pos = EditPos {
                cursor: 5,
                offset: 0,
            };
            let f = Field {
                takes,
                ..field(rule)
            };
            f.type_char("abcde", &mut pos, true, c)
        };
        let went = |text: Option<&str>, next| Typed::Stays {
            text: text.map(str::to_string),
            next,
        };
        assert_eq!(
            typed(EditRule::Cod4, Takes::Upper, 'f'),
            went(Some("abcdeF"), true),
            "full: the next item"
        );
        assert_eq!(typed(EditRule::Cod4, Takes::Text, '@'), went(None, false));
        assert_eq!(
            typed(EditRule::Cod1, Takes::Text, '@'),
            went(Some("abcde@"), true)
        );
        for rule in [EditRule::Cod1, EditRule::Cod2, EditRule::Cod4] {
            assert_eq!(typed(rule, Takes::Digits, 'f'), Typed::Ended);
            assert_eq!(typed(rule, Takes::FileName, '/'), went(None, false));
        }
    }
}
