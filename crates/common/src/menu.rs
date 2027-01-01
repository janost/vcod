//! The `.menu` grammar's tokenizer and the item cvar test, shared by the
//! menu parser in [`crate::ui_menu`].

/// `PC_Script_Parse`'s buffer without its NUL (cod11-front-end.md 3).
const SCRIPT_TEXT: usize = 1023;

/// A `{ }` script or value list. Kept as text, each word ending in a NUL: a menu may hold
/// thousands, and a list of words takes up to 28 times their text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Script(Box<str>);

impl Script {
    /// Cut where retail's buffer is full: it holds a word as `"word" `, one of a character as `a `.
    pub fn of(words: impl IntoIterator<Item = impl AsRef<str>>) -> Script {
        let mut text = String::new();
        let mut room = SCRIPT_TEXT;
        for word in words {
            let word = word.as_ref();
            let len = word.chars().count();
            let quote = usize::from(len != 1);
            if room <= quote {
                break;
            }
            text.extend(word.chars().take(room - quote));
            text.push('\0');
            room = room.saturating_sub(len + 2 * quote + 1);
        }
        Script(text.into())
    }

    pub fn words(&self) -> impl Iterator<Item = &str> {
        self.0.split_terminator('\0')
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CvarGate {
    pub cvar: String,
    /// `true` for `showCvar` (visible when the value is listed), `false` for
    /// `hideCvar` (visible when it is not).
    pub show: bool,
    pub values: Script,
}

impl CvarGate {
    /// A cvar the client has never heard of reads as the empty string, same
    /// as retail's `Cvar_VariableString` on an unknown name.
    pub fn passes(&self, value: Option<&str>) -> bool {
        let v = value.unwrap_or("");
        self.values.words().any(|x| x == v) == self.show
    }
}

/// `//` and `/* */` comments dropped, `#`-lines skipped, quoted strings kept
/// as one token, `{`, `}` and `;` as their own tokens. In a quoted string `\n`, `\r`,
/// `\t`, `\"` and `\\` are the characters (`PS_ReadEscapeCharacter`, CoDMP.exe 0x4425c0).
pub(crate) fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Byte tests only, all ASCII, so every slice boundary is a char boundary.
        let c = bytes[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if c == b'#' || (c == b'/' && bytes.get(i + 1) == Some(&b'/')) {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if c == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
        } else if c == b'"' {
            let start = i + 1;
            i += 1;
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1 + usize::from(bytes[i] == b'\\');
            }
            let end = i.min(bytes.len());
            tokens.push(unescape(&text[start..end]));
            i += 1;
        } else if c == b'{' || c == b'}' || c == b';' {
            tokens.push((c as char).to_string());
            i += 1;
        } else {
            let start = i;
            while i < bytes.len() {
                let c = bytes[i];
                if c.is_ascii_whitespace() || matches!(c, b'{' | b'}' | b';' | b'"') {
                    break;
                }
                i += 1;
            }
            tokens.push(text[start..i].to_string());
        }
    }
    tokens
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        let known = match (c, chars.clone().next()) {
            ('\\', Some('n')) => '\n',
            ('\\', Some('r')) => '\r',
            ('\\', Some('t')) => '\t',
            ('\\', Some(c @ ('"' | '\\'))) => c,
            _ => {
                out.push(c);
                continue;
            }
        };
        chars.next();
        out.push(known);
    }
    out
}

/// The tokens strictly between the `{` at `tokens[*i]` and its matching `}`,
/// advancing `*i` past the closing brace. Empty and `*i` unchanged if
/// `tokens[*i]` is not `{`.
pub(crate) fn block<'a>(tokens: &'a [String], i: &mut usize) -> &'a [String] {
    if tokens.get(*i).map(String::as_str) != Some("{") {
        return &[];
    }
    let start = *i + 1;
    let mut depth = 1;
    let mut j = start;
    while j < tokens.len() && depth > 0 {
        match tokens[j].as_str() {
            "{" => depth += 1,
            "}" => depth -= 1,
            _ => {}
        }
        j += 1;
    }
    // Unbalanced input (a brace with no match) takes everything left rather
    // than panicking: a menu cut off mid-block still parses what it has.
    let end = if depth == 0 { j - 1 } else { j };
    *i = j;
    &tokens[start..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cvar_gate_hides_disallowed_weapon() {
        let gate = CvarGate {
            cvar: "scr_allow_m1carbine".into(),
            show: false,
            values: Script::of(["0"]),
        };
        assert!(!gate.passes(Some("0")));
        assert!(gate.passes(Some("1")));
        assert!(gate.passes(None));
    }

    #[test]
    fn a_block_cut_off_takes_what_is_left() {
        let t = tokenize("{ menuDef { name \"x\"");
        let mut i = 0;
        assert_eq!(block(&t, &mut i), ["menuDef", "{", "name", "x"]);
        assert_eq!(i, t.len());
    }

    #[test]
    fn non_ascii_text_tokenizes_without_panicking() {
        // 0x85 and 0xA0 are UTF-8 continuation bytes that read as whitespace as a char.
        assert_eq!(tokenize("name à"), ["name", "à"]);
        tokenize("{ menuDef { itemDef { text Å } } }");
        assert_eq!(tokenize("name\u{a0}\"x\""), ["name\u{a0}", "x"]);
    }
}
