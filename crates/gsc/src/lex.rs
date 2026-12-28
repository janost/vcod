//! Source text to tokens. The grammar this covers is in
//! docs/research/cod11-gsc-language.md.

use crate::Dialect;
use crate::ast::{Cast, Pos};
use crate::compile::CompileError;

#[derive(Clone, PartialEq, Debug)]
pub enum Tok {
    Ident(String),
    Int(i32),
    Float(f32),
    Str(String),
    Localized(String),
    Anim(String),
    UsingAnimtree(String),
    /// Bare `#animtree`, no parens: distinct from `UsingAnimtree`, which
    /// always carries a name.
    AnimtreeRef,
    /// `#include`, CoD2 only; the path and `;` follow as ordinary tokens.
    Include,
    /// `waittillframeend`, a keyword in CoD2 only.
    WaitTillFrameEnd,
    If,
    Else,
    While,
    Do,
    For,
    Switch,
    Case,
    Default,
    Break,
    Continue,
    Return,
    Thread,
    Wait,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Assign,
    PlusAssign,
    MinusAssign,
    StarAssign,
    SlashAssign,
    PercentAssign,
    AmpAssign,
    PipeAssign,
    CaretAssign,
    ShlAssign,
    ShrAssign,
    PlusPlus,
    MinusMinus,
    EqEq,
    NotEq,
    Lt,
    Gt,
    Le,
    Ge,
    AndAnd,
    OrOr,
    Not,
    Amp,
    Pipe,
    Shl,
    Shr,
    Caret,
    Tilde,
    /// `(int)` and its like, one token under CoD1 (docs/research/cod11-gsc-language.md 4.1).
    Cast(Cast),
    Dot,
    Comma,
    Semi,
    Colon,
    ColonColon,
    Backslash,
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Eof,
}

/// As the source spells it, in quotes: what a compile error names.
impl std::fmt::Display for Tok {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Tok::Ident(s) => s,
            Tok::Int(n) => return write!(f, "'{n}'"),
            Tok::Float(n) => return write!(f, "'{n}'"),
            Tok::Str(s) => return write!(f, "\"{s}\""),
            Tok::Localized(s) => return write!(f, "&\"{s}\""),
            Tok::Anim(s) => return write!(f, "'%{s}'"),
            Tok::UsingAnimtree(_) => "#using_animtree",
            Tok::AnimtreeRef => "#animtree",
            Tok::Include => "#include",
            Tok::WaitTillFrameEnd => "waittillframeend",
            Tok::If => "if",
            Tok::Else => "else",
            Tok::While => "while",
            Tok::Do => "do",
            Tok::For => "for",
            Tok::Switch => "switch",
            Tok::Case => "case",
            Tok::Default => "default",
            Tok::Break => "break",
            Tok::Continue => "continue",
            Tok::Return => "return",
            Tok::Thread => "thread",
            Tok::Wait => "wait",
            Tok::Plus => "+",
            Tok::Minus => "-",
            Tok::Star => "*",
            Tok::Slash => "/",
            Tok::Percent => "%",
            Tok::Assign => "=",
            Tok::PlusAssign => "+=",
            Tok::MinusAssign => "-=",
            Tok::StarAssign => "*=",
            Tok::SlashAssign => "/=",
            Tok::PercentAssign => "%=",
            Tok::AmpAssign => "&=",
            Tok::PipeAssign => "|=",
            Tok::CaretAssign => "^=",
            Tok::ShlAssign => "<<=",
            Tok::ShrAssign => ">>=",
            Tok::PlusPlus => "++",
            Tok::MinusMinus => "--",
            Tok::EqEq => "==",
            Tok::NotEq => "!=",
            Tok::Lt => "<",
            Tok::Gt => ">",
            Tok::Le => "<=",
            Tok::Ge => ">=",
            Tok::AndAnd => "&&",
            Tok::OrOr => "||",
            Tok::Not => "!",
            Tok::Amp => "&",
            Tok::Pipe => "|",
            Tok::Shl => "<<",
            Tok::Shr => ">>",
            Tok::Caret => "^",
            Tok::Tilde => "~",
            Tok::Cast(cast) => cast.token(),
            Tok::Dot => ".",
            Tok::Comma => ",",
            Tok::Semi => ";",
            Tok::Colon => ":",
            Tok::ColonColon => "::",
            Tok::Backslash => "\\",
            Tok::LParen => "(",
            Tok::RParen => ")",
            Tok::LBrace => "{",
            Tok::RBrace => "}",
            Tok::LBracket => "[",
            Tok::RBracket => "]",
            Tok::Eof => return f.write_str("the end of the file"),
        };
        write!(f, "'{text}'")
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Spanned {
    pub tok: Tok,
    pub at: Pos,
}

pub fn lex(src: &str) -> Result<Vec<Spanned>, CompileError> {
    lex_dialect(src, Dialect::Cod1)
}

/// [`lex`] for a given game's grammar: CoD2 adds the `#include` directive
/// and the `waittillframeend` keyword (docs/research/cod2-gsc-diff.md 3.1,
/// 3.2).
pub fn lex_dialect(src: &str, dialect: Dialect) -> Result<Vec<Spanned>, CompileError> {
    Lexer {
        b: src.as_bytes(),
        i: 0,
        line: 1,
        dialect,
        col_scan: Default::default(),
    }
    .run()
}

struct Lexer<'a> {
    b: &'a [u8],
    i: usize,
    line: u32,
    dialect: Dialect,
    /// `pos`'s last answer: how far it scanned and where that line starts,
    /// so a long line is scanned once, not once a token.
    col_scan: std::cell::Cell<(usize, usize)>,
}

fn is_ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}

fn is_ident_cont(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// Whether the token before a `%` could be the end of an operand, which is
/// the one-token lookback that tells `i%count` (modulo) from `%anim_name`
/// (an animation reference). Both spellings occur; see `run`.
fn ends_an_expression(prev: Option<&Tok>) -> bool {
    matches!(
        prev,
        Some(Tok::Ident(_) | Tok::Int(_) | Tok::Float(_) | Tok::RParen | Tok::RBracket)
    )
}

/// `true` and `false` are the integers 1 and 0, and unlike every keyword
/// they are case-sensitive: `probe_bool` measured `TRUE` reading back as an
/// undefined local on retail while `true` read back as 1.
fn bool_literal(text: &str) -> Option<Tok> {
    match text {
        "true" => Some(Tok::Int(1)),
        "false" => Some(Tok::Int(0)),
        _ => None,
    }
}

// Case-insensitive: the engine matches keywords and identifiers alike
// without regard to case.
fn keyword(text: &str) -> Option<Tok> {
    Some(match text.to_ascii_lowercase().as_str() {
        "if" => Tok::If,
        "else" => Tok::Else,
        "while" => Tok::While,
        "do" => Tok::Do,
        "for" => Tok::For,
        "switch" => Tok::Switch,
        "case" => Tok::Case,
        "default" => Tok::Default,
        "break" => Tok::Break,
        "continue" => Tok::Continue,
        "return" => Tok::Return,
        "thread" => Tok::Thread,
        "wait" => Tok::Wait,
        _ => return None,
    })
}

impl<'a> Lexer<'a> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn peek_at(&self, off: usize) -> Option<u8> {
        self.b.get(self.i + off).copied()
    }

    fn err(&self, at: Pos, msg: impl Into<String>) -> CompileError {
        CompileError {
            at,
            msg: msg.into(),
        }
    }

    fn expect(&mut self, c: u8) -> Result<(), CompileError> {
        if self.peek() == Some(c) {
            self.i += 1;
            Ok(())
        } else {
            Err(self.err(self.pos(), format!("expected '{}'", c as char)))
        }
    }

    // `/# #/` developer blocks are dropped whole, as a release engine drops them.
    fn skip_trivia(&mut self) -> Result<(), CompileError> {
        loop {
            match (self.peek(), self.peek_at(1)) {
                (Some(c), _) if c.is_ascii_whitespace() => {
                    if c == b'\n' {
                        self.line += 1;
                    }
                    self.i += 1;
                }
                (Some(b'/'), Some(b'/')) => {
                    self.i += 2;
                    while !matches!(self.peek(), None | Some(b'\n')) {
                        self.i += 1;
                    }
                }
                (Some(b'/'), Some(b'*')) => {
                    let open = self.pos();
                    self.i += 2;
                    loop {
                        match self.peek() {
                            None => return Err(self.err(open, "unterminated block comment")),
                            Some(b'*') if self.peek_at(1) == Some(b'/') => {
                                self.i += 2;
                                break;
                            }
                            Some(b'\n') => {
                                self.line += 1;
                                self.i += 1;
                            }
                            Some(_) => self.i += 1,
                        }
                    }
                }
                (Some(b'/'), Some(b'#')) => {
                    let open = self.pos();
                    self.i += 2;
                    loop {
                        match self.peek() {
                            None => return Err(self.err(open, "unterminated developer block")),
                            Some(b'#') if self.peek_at(1) == Some(b'/') => {
                                self.i += 2;
                                break;
                            }
                            Some(b'\n') => {
                                self.line += 1;
                                self.i += 1;
                            }
                            Some(_) => self.i += 1,
                        }
                    }
                }
                _ => break,
            }
        }
        Ok(())
    }

    // Handles `\\`, `\"` and `\n`; any other `\x` keeps both bytes.
    fn read_string(&mut self) -> Result<String, CompileError> {
        let open = self.pos();
        self.i += 1; // opening quote
        let mut out = Vec::new();
        loop {
            match self.peek() {
                None => return Err(self.err(open, "unterminated string")),
                Some(b'"') => {
                    self.i += 1;
                    return String::from_utf8(out)
                        .map_err(|_| self.err(open, "string is not valid utf-8"));
                }
                Some(b'\\') => {
                    self.i += 1;
                    match self.peek() {
                        None => return Err(self.err(open, "unterminated string")),
                        Some(b'\\') => {
                            out.push(b'\\');
                            self.i += 1;
                        }
                        Some(b'"') => {
                            out.push(b'"');
                            self.i += 1;
                        }
                        Some(b'n') => {
                            out.push(b'\n');
                            self.i += 1;
                        }
                        // A diagnostic string that quotes a script path like `\shared::` keeps its
                        // `\`.
                        Some(other) => {
                            out.push(b'\\');
                            out.push(other);
                            self.i += 1;
                        }
                    }
                }
                // CoD2's compiler refuses a line break inside a string: `bad token '"'` at the
                // opening quote (cod2-gsc-diff.md 3.5).
                Some(b'\n') if self.dialect.cod2_family() => {
                    return Err(self.err(open, "bad token '\"': a line break in a string"));
                }
                Some(b'\n') => {
                    self.line += 1;
                    out.push(b'\n');
                    self.i += 1;
                }
                Some(c) => {
                    out.push(c);
                    self.i += 1;
                }
            }
        }
    }

    fn read_ident(&mut self) -> String {
        let start = self.i;
        self.i += 1;
        while matches!(self.peek(), Some(c) if is_ident_cont(c)) {
            self.i += 1;
        }
        String::from_utf8(self.b[start..self.i].to_vec()).expect("ident bytes are ascii")
    }

    // A digit, or `.` followed by a digit; no exponents, no hex, no sign.
    // Never fails: a literal past i32::MAX saturates there.
    fn read_number(&mut self) -> Tok {
        let start = self.i;
        let mut has_dot = false;
        if self.peek() == Some(b'.') {
            has_dot = true;
            self.i += 1;
        }
        while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
            self.i += 1;
        }
        if !has_dot
            && self.peek() == Some(b'.')
            && matches!(self.peek_at(1), Some(c) if c.is_ascii_digit())
        {
            has_dot = true;
            self.i += 1;
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.i += 1;
            }
        }
        let text = std::str::from_utf8(&self.b[start..self.i]).expect("digits are ascii");
        if has_dot {
            return Tok::Float(text.parse().expect("well-formed float literal"));
        }
        // Past i32::MAX it saturates, as on retail: `-2147483648` is `-2147483647` there
        // (`probe_lexer`).
        Tok::Int(text.parse().unwrap_or(i32::MAX))
    }

    // `#using_animtree("name")` or bare `#animtree`; any other `#`
    // directive is an error.
    fn read_directive(&mut self) -> Result<Tok, CompileError> {
        let at = self.pos();
        self.i += 1; // '#'
        let word = if matches!(self.peek(), Some(c) if is_ident_start(c)) {
            self.read_ident()
        } else {
            return Err(self.err(at, "unexpected '#'"));
        };
        if word.eq_ignore_ascii_case("animtree") {
            return Ok(Tok::AnimtreeRef);
        }
        if self.dialect.cod2_family() && word.eq_ignore_ascii_case("include") {
            return Ok(Tok::Include);
        }
        if !word.eq_ignore_ascii_case("using_animtree") {
            return Err(self.err(at, format!("unknown directive '#{word}'")));
        }
        self.skip_trivia()?;
        self.expect(b'(')?;
        self.skip_trivia()?;
        if self.peek() != Some(b'"') {
            return Err(self.err(self.pos(), "expected a string after #using_animtree("));
        }
        let name = self.read_string()?;
        self.skip_trivia()?;
        self.expect(b')')?;
        Ok(Tok::UsingAnimtree(name))
    }

    /// Where the cursor is.
    fn pos(&self) -> Pos {
        let (scanned, mut start) = self.col_scan.get();
        let from = if scanned <= self.i { scanned } else { 0 };
        if from == 0 {
            start = 0;
        }
        if let Some(n) = self.b[from..self.i].iter().rposition(|&c| c == b'\n') {
            start = from + n + 1;
        }
        self.col_scan.set((self.i, start));
        Pos {
            line: self.line,
            col: (self.i - start) as u32,
        }
    }

    /// CoD1's cast tokens: this exact text, so `( int )` and `(INT)` hold a variable and `f(int)` is
    /// a syntax error.
    fn cast(&mut self) -> Option<Tok> {
        let cast = Cast::ALL
            .into_iter()
            .find(|c| self.b[self.i..].starts_with(c.token().as_bytes()))
            .filter(|_| self.dialect == Dialect::Cod1)?;
        self.i += cast.token().len();
        Some(Tok::Cast(cast))
    }

    fn shift_assign(&mut self) -> Option<Tok> {
        let tok = match self.b.get(self.i..self.i + 3)? {
            b"<<=" => Tok::ShlAssign,
            b">>=" => Tok::ShrAssign,
            _ => return None,
        };
        self.i += 3;
        Some(tok)
    }

    fn two_char_op(&mut self) -> Option<Tok> {
        let tok = match (self.peek()?, self.peek_at(1)) {
            (b'<', Some(b'<')) => Tok::Shl,
            (b'>', Some(b'>')) => Tok::Shr,
            (b':', Some(b':')) => Tok::ColonColon,
            (b'=', Some(b'=')) => Tok::EqEq,
            (b'!', Some(b'=')) => Tok::NotEq,
            (b'<', Some(b'=')) => Tok::Le,
            (b'>', Some(b'=')) => Tok::Ge,
            (b'&', Some(b'&')) => Tok::AndAnd,
            (b'|', Some(b'|')) => Tok::OrOr,
            (b'+', Some(b'=')) => Tok::PlusAssign,
            (b'-', Some(b'=')) => Tok::MinusAssign,
            (b'*', Some(b'=')) => Tok::StarAssign,
            (b'/', Some(b'=')) => Tok::SlashAssign,
            (b'%', Some(b'=')) => Tok::PercentAssign,
            (b'&', Some(b'=')) => Tok::AmpAssign,
            (b'|', Some(b'=')) => Tok::PipeAssign,
            (b'^', Some(b'=')) => Tok::CaretAssign,
            (b'+', Some(b'+')) => Tok::PlusPlus,
            (b'-', Some(b'-')) => Tok::MinusMinus,
            _ => return None,
        };
        self.i += 2;
        Some(tok)
    }

    fn one_char_op(&mut self) -> Option<Tok> {
        let tok = match self.peek()? {
            b'+' => Tok::Plus,
            b'-' => Tok::Minus,
            b'*' => Tok::Star,
            b'/' => Tok::Slash,
            b'=' => Tok::Assign,
            b'<' => Tok::Lt,
            b'>' => Tok::Gt,
            b'!' => Tok::Not,
            b'&' => Tok::Amp,
            b'|' => Tok::Pipe,
            b'^' => Tok::Caret,
            b'~' => Tok::Tilde,
            b'.' => Tok::Dot,
            b',' => Tok::Comma,
            b';' => Tok::Semi,
            b':' => Tok::Colon,
            b'\\' => Tok::Backslash,
            b'(' => Tok::LParen,
            b')' => Tok::RParen,
            b'{' => Tok::LBrace,
            b'}' => Tok::RBrace,
            b'[' => Tok::LBracket,
            b']' => Tok::RBracket,
            _ => return None,
        };
        self.i += 1;
        Some(tok)
    }

    fn run(mut self) -> Result<Vec<Spanned>, CompileError> {
        let mut out: Vec<Spanned> = Vec::new();
        loop {
            self.skip_trivia()?;
            let at = self.pos();
            let Some(c) = self.peek() else { break };

            let tok = if c == b'#' {
                self.read_directive()?
            } else if c == b'&' && self.peek_at(1) == Some(b'"') {
                self.i += 1;
                Tok::Localized(self.read_string()?)
            } else if c == b'%' && self.peek_at(1) != Some(b'=') {
                self.i += 1;
                // Retail also accepts the tight `i%count` for modulo (`probe_lexer`), so a `%`
                // after something able to end an expression is the operator.
                if matches!(self.peek(), Some(c2) if is_ident_start(c2))
                    && !ends_an_expression(out.last().map(|s| &s.tok))
                {
                    Tok::Anim(self.read_ident())
                } else {
                    Tok::Percent
                }
            } else if c == b'"' {
                Tok::Str(self.read_string()?)
            } else if c.is_ascii_digit()
                || (c == b'.' && matches!(self.peek_at(1), Some(d) if d.is_ascii_digit()))
            {
                self.read_number()
            } else if is_ident_start(c) {
                let text = self.read_ident();
                match bool_literal(&text) {
                    Some(t) => t,
                    None if self.dialect.cod2_family()
                        && text.eq_ignore_ascii_case("waittillframeend") =>
                    {
                        Tok::WaitTillFrameEnd
                    }
                    None => keyword(&text).unwrap_or(Tok::Ident(text)),
                }
            } else if let Some(t) = self
                .cast()
                .or_else(|| self.shift_assign())
                .or_else(|| self.two_char_op())
            {
                t
            } else if let Some(t) = self.one_char_op() {
                t
            } else {
                return Err(self.err(at, format!("bad token '{}'", c.escape_ascii())));
            };
            out.push(Spanned { tok, at });
        }
        out.push(Spanned {
            tok: Tok::Eof,
            at: self.pos(),
        });
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(src: &str) -> Vec<Tok> {
        lex(src).unwrap().into_iter().map(|s| s.tok).collect()
    }

    #[test]
    fn columns_are_found_in_one_pass() {
        let cols: Vec<_> = lex("ab cd\n  ef /* x\n */ g")
            .unwrap()
            .into_iter()
            .map(|s| (s.at.line, s.at.col))
            .collect();
        assert_eq!(cols, [(1, 0), (1, 3), (2, 2), (3, 4), (3, 5)]);
        let long = "a ".repeat(500_000);
        let took = vcod_common::testing::fastest(|| {
            assert_eq!(lex(&long).unwrap().len(), 500_001);
        });
        assert!(took < std::time::Duration::from_secs(2), "{took:?}");
    }

    /// `probe_bool` measured `TRUE` reading back undefined on retail.
    #[test]
    fn bool_literals_are_ints_and_case_sensitive() {
        assert_eq!(toks("true false"), vec![Tok::Int(1), Tok::Int(0), Tok::Eof]);
        assert_eq!(
            toks("TRUE False"),
            vec![
                Tok::Ident("TRUE".to_string()),
                Tok::Ident("False".to_string()),
                Tok::Eof,
            ]
        );
    }

    #[test]
    fn comments_and_developer_blocks_are_skipped() {
        // A /# #/ block is developer-only; a release engine drops it whole.
        assert_eq!(
            toks("a // line\n /* block */ b /# dev(); #/ c"),
            vec![
                Tok::Ident("a".into()),
                Tok::Ident("b".into()),
                Tok::Ident("c".into()),
                Tok::Eof,
            ]
        );
    }

    #[test]
    fn string_escapes() {
        assert_eq!(toks(r#""a\\b""#), vec![Tok::Str("a\\b".into()), Tok::Eof]);
        assert_eq!(toks(r#""a\"b""#), vec![Tok::Str("a\"b".into()), Tok::Eof]);
        assert_eq!(toks(r#""a\nb""#), vec![Tok::Str("a\nb".into()), Tok::Eof]);
    }

    #[test]
    fn unrecognized_escapes_keep_the_backslash() {
        assert_eq!(toks(r#""a\sb""#), vec![Tok::Str("a\\sb".into()), Tok::Eof]);
    }

    #[test]
    fn sigils_and_paths() {
        assert_eq!(
            toks(r#"&"OBJ_KEY" %pb_stand_alert maps\mp\_load::main"#),
            vec![
                Tok::Localized("OBJ_KEY".into()),
                Tok::Anim("pb_stand_alert".into()),
                Tok::Ident("maps".into()),
                Tok::Backslash,
                Tok::Ident("mp".into()),
                Tok::Backslash,
                Tok::Ident("_load".into()),
                Tok::ColonColon,
                Tok::Ident("main".into()),
                Tok::Eof,
            ]
        );
    }

    #[test]
    fn brackets_are_never_glued() {
        // a[b[c]] must not lex a `]]` token, so `[` and `]` stay single.
        assert_eq!(
            toks("a[b[c]]"),
            vec![
                Tok::Ident("a".into()),
                Tok::LBracket,
                Tok::Ident("b".into()),
                Tok::LBracket,
                Tok::Ident("c".into()),
                Tok::RBracket,
                Tok::RBracket,
                Tok::Eof,
            ]
        );
    }

    #[test]
    fn an_unterminated_string_names_its_line() {
        let e = lex("a\nb\n\"oops").unwrap_err();
        assert_eq!(e.at.line, 3);
    }

    /// CoD2 refuses a string that runs over a line break (retail's
    /// `bad token '"'`, cod2-gsc-diff.md 3.5); CoD1's lexer keeps it.
    #[test]
    fn a_cod2_string_may_not_span_lines() {
        let src = "a = \"x\ny\";";
        let e = lex_dialect(src, Dialect::Cod2).unwrap_err();
        assert_eq!(e.at.line, 1);
        assert!(lex(src).is_ok());
    }

    // `probe_lexer`. Two stock scripts use one as an endless value.
    #[test]
    fn an_oversized_int_literal_saturates_at_i32_max() {
        assert_eq!(toks("99999999999"), vec![Tok::Int(i32::MAX), Tok::Eof]);
        assert_eq!(toks("2147483648"), vec![Tok::Int(i32::MAX), Tok::Eof]);
        // The anti-panic property is not scoped to one digit width past
        // i32::MAX; pin it against a pathological input too.
        let t = toks(&"9".repeat(100));
        assert_eq!(t, vec![Tok::Int(i32::MAX), Tok::Eof]);
    }

    /// `probe_lexer`.
    #[test]
    fn a_tight_modulo_lexes_as_modulo_and_an_anim_reference_still_lexes() {
        assert_eq!(
            toks("i%count"),
            vec![
                Tok::Ident("i".into()),
                Tok::Percent,
                Tok::Ident("count".into()),
                Tok::Eof,
            ]
        );
        assert_eq!(toks("i%count"), toks("i % count"));
        // After `)` and `]` too, both of which end an operand.
        assert_eq!(toks("(a)%b")[3], Tok::Percent);
        assert_eq!(toks("a[0]%b")[4], Tok::Percent);
        assert_eq!(toks("7%count")[1], Tok::Percent);
        // Anywhere an operand cannot have ended, `%name` is still an anim.
        assert_eq!(
            toks("f(%pb_stand_alert)")[2],
            Tok::Anim("pb_stand_alert".into())
        );
        assert_eq!(
            toks("x = %pb_stand_alert")[2],
            Tok::Anim("pb_stand_alert".into())
        );
        assert_eq!(toks("f(a, %pb_run)")[4], Tok::Anim("pb_run".into()));
    }
}
