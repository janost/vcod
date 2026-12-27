//! Recursive descent with precedence climbing.

use crate::Dialect;
use crate::ast::*;
use crate::compile::CompileError;
use crate::lex::{Spanned, Tok};

// The inverse of `lex::keyword`, for the one place a keyword token is
// legal as a plain word: a field name after `.`.
fn keyword_text(tok: &Tok) -> Option<&'static str> {
    Some(match tok {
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
        Tok::WaitTillFrameEnd => "waittillframeend",
        _ => return None,
    })
}

/// How deep the tree may nest, a chain of binary operators or postfixes counting one level a link.
/// The parser and every pass over its tree recurse once a level, so this bounds their native stack.
/// Stock scripts reach 37 (CoD2 and CoD4).
pub const MAX_DEPTH: u32 = 256;

pub struct Parser<'a> {
    t: &'a [Spanned],
    i: usize,
    dialect: Dialect,
    /// The nesting [`MAX_DEPTH`] bounds, where the parse now is.
    depth: u32,
}

impl<'a> Parser<'a> {
    pub fn new(t: &'a [Spanned]) -> Self {
        Self::with_dialect(t, Dialect::Cod1)
    }

    pub fn with_dialect(t: &'a [Spanned], dialect: Dialect) -> Self {
        Parser {
            t,
            i: 0,
            dialect,
            depth: 0,
        }
    }

    fn peek(&self) -> &Tok {
        &self.t[self.i].tok
    }
    fn pos(&self) -> Pos {
        self.t[self.i].at
    }
    fn bump(&mut self) -> Tok {
        let t = self.t[self.i].tok.clone();
        self.i += 1;
        t
    }
    fn eat(&mut self, t: &Tok) -> bool {
        if self.peek() == t {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, t: &Tok) -> Result<(), CompileError> {
        if self.eat(t) {
            Ok(())
        } else {
            Err(self.err(&format!("expected {t}")))
        }
    }
    fn err(&self, msg: &str) -> CompileError {
        CompileError {
            at: self.pos(),
            msg: format!("{msg}, found {}", self.peek()),
        }
    }

    /// One level deeper, failing past [`MAX_DEPTH`]. A parse error ends the
    /// parse, so only a successful path needs the matching [`Self::leave`].
    fn enter(&mut self) -> Result<(), CompileError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.err(&format!("nested past {MAX_DEPTH} levels")));
        }
        Ok(())
    }

    fn leave(&mut self, levels: u32) {
        self.depth -= levels;
    }

    fn ident_name(&mut self) -> Result<String, CompileError> {
        match self.peek().clone() {
            Tok::Ident(s) => {
                self.bump();
                Ok(s)
            }
            _ => Err(self.err("expected an identifier")),
        }
    }

    // Any keyword is also a legal field name (`self.Wait`, `maps/_load.gsc`). It folds to the
    // lexer's spelling.
    fn field_name(&mut self) -> Result<String, CompileError> {
        if let Some(kw) = keyword_text(self.peek()) {
            self.bump();
            return Ok(kw.to_string());
        }
        self.ident_name()
    }

    pub fn expr(&mut self) -> Result<Expr, CompileError> {
        self.binary(0)
    }

    // Precedence climbing, loosest first, in C's order: `|` below `^` below `&` below `==`
    // (`probe_bitops`).
    fn binary(&mut self, min_prec: u8) -> Result<Expr, CompileError> {
        let mut lhs = self.unary()?;
        let mut links = 0;
        while let Some((op, prec)) = self.peek_binop() {
            if prec < min_prec {
                break;
            }
            let at = self.pos();
            self.bump();
            self.enter()?;
            links += 1;
            let rhs = self.binary(prec + 1)?;
            let at = match op {
                BinOp::And | BinOp::Or => rhs.at,
                _ => at,
            };
            lhs = Expr {
                at,
                kind: ExprKind::Bin(op, Box::new(lhs), Box::new(rhs)),
            };
        }
        self.leave(links);
        Ok(lhs)
    }

    fn peek_binop(&self) -> Option<(BinOp, u8)> {
        Some(match self.peek() {
            Tok::OrOr => (BinOp::Or, 1),
            Tok::AndAnd => (BinOp::And, 2),
            Tok::Pipe => (BinOp::BitOr, 3),
            Tok::Caret => (BinOp::BitXor, 4),
            Tok::Amp => (BinOp::BitAnd, 5),
            Tok::EqEq => (BinOp::Eq, 6),
            Tok::NotEq => (BinOp::Ne, 6),
            Tok::Lt => (BinOp::Lt, 7),
            Tok::Gt => (BinOp::Gt, 7),
            Tok::Le => (BinOp::Le, 7),
            Tok::Ge => (BinOp::Ge, 7),
            // C's order: shifts between the relations and the sums.
            Tok::Shl => (BinOp::Shl, 8),
            Tok::Shr => (BinOp::Shr, 8),
            Tok::Plus => (BinOp::Add, 9),
            Tok::Minus => (BinOp::Sub, 9),
            Tok::Star => (BinOp::Mul, 10),
            Tok::Slash => (BinOp::Div, 10),
            Tok::Percent => (BinOp::Mod, 10),
            _ => return None,
        })
    }

    // A `!` or a cast, binding tighter than any binary operator and applying to the following unary
    // in turn, or a signed number.
    fn unary(&mut self) -> Result<Expr, CompileError> {
        self.enter()?;
        let e = self.unary_at()?;
        self.leave(1);
        Ok(e)
    }

    fn unary_at(&mut self) -> Result<Expr, CompileError> {
        let at = self.pos();
        let kind = if self.eat(&Tok::Not) {
            ExprKind::Not(Box::new(self.unary()?))
        } else if self.eat(&Tok::Minus) {
            // Retail has no unary minus, only a number's sign (cod11-gsc-language.md 9.1.3).
            let number = match self.peek() {
                Tok::Int(n) => ExprKind::Int(n.wrapping_neg()),
                Tok::Float(f) => ExprKind::Float(-f),
                _ => return Err(self.err("expected a number after '-'")),
            };
            self.bump();
            number
        } else if let Some(cast) = self.try_cast() {
            ExprKind::Cast(cast, Box::new(self.unary()?))
        } else {
            let base = self.primary()?;
            return self.postfix(base);
        };
        Ok(Expr { at, kind })
    }

    // Consumes `(` int/float/vector `)`, any case, only when the whole pattern matches.
    fn try_cast(&mut self) -> Option<Cast> {
        if self.t.get(self.i)?.tok != Tok::LParen {
            return None;
        }
        let Tok::Ident(name) = &self.t.get(self.i + 1)?.tok else {
            return None;
        };
        let cast = match name.to_ascii_lowercase().as_str() {
            "int" => Cast::Int,
            "float" => Cast::Float,
            "vector" => Cast::Vector,
            _ => return None,
        };
        if self.t.get(self.i + 2)?.tok != Tok::RParen {
            return None;
        }
        self.i += 3;
        Some(cast)
    }

    // An expression directly followed by an identifier is a method call's receiver. A call paren
    // never attaches to a field access or an index result, only to this form.
    fn postfix(&mut self, mut base: Expr) -> Result<Expr, CompileError> {
        let mut links = 0;
        loop {
            if matches!(
                self.peek(),
                Tok::Dot | Tok::LBracket | Tok::Thread | Tok::Ident(_)
            ) {
                self.enter()?;
                links += 1;
            }
            match self.peek().clone() {
                Tok::Dot => {
                    self.bump();
                    let at = self.pos();
                    let name = self.field_name()?;
                    base = Expr {
                        at,
                        kind: ExprKind::Field(Box::new(base), name),
                    };
                }
                // Two adjacent `[` are a method call through a pointer
                // (`self [[anim.SetPoseMovement]](...)`), not indexing.
                Tok::LBracket if self.t.get(self.i + 1).map(|s| &s.tok) == Some(&Tok::LBracket) => {
                    let (target, at) = self.call_target()?;
                    base = self.finish_call(Some(Box::new(base)), target, false, at)?;
                }
                Tok::LBracket => {
                    self.bump();
                    let idx = self.expr()?;
                    self.expect(&Tok::RBracket)?;
                    base = Expr {
                        at: base.at,
                        kind: ExprKind::Index(Box::new(base), Box::new(idx)),
                    };
                }
                Tok::Thread => {
                    self.bump();
                    let (target, at) = self.call_target()?;
                    base = self.finish_call(Some(Box::new(base)), target, true, at)?;
                }
                Tok::Ident(name) => {
                    let at = self.pos();
                    self.bump();
                    let target = self.call_target_from(name)?;
                    base = self.finish_call(Some(Box::new(base)), target, false, at)?;
                }
                _ => break,
            }
        }
        self.leave(links);
        Ok(base)
    }

    // `name`, or `a\b::name`, always followed by a call. A path must close with `::`, or
    // `self a\b\c(1);` would call `a` and drop the rest.
    fn call_target_from(&mut self, first: String) -> Result<CallTarget, CompileError> {
        let mut path = vec![first];
        while self.eat(&Tok::Backslash) {
            path.push(self.ident_name()?);
        }
        if self.eat(&Tok::ColonColon) {
            let name = self.ident_name()?;
            let file = path.join("/").to_ascii_lowercase();
            return Ok(CallTarget::Path { file, name });
        }
        if path.len() > 1 {
            return Err(self.err("expected :: to close a namespaced path"));
        }
        Ok(CallTarget::Name(
            path.pop().expect("path always has one segment"),
        ))
    }

    // `[[ expr ]]` (`thread [[shoot]](turret);`) or an identifier, not attached to a `.`/`[]`
    // chain.
    fn call_target(&mut self) -> Result<(CallTarget, Pos), CompileError> {
        if *self.peek() == Tok::LBracket
            && self.t.get(self.i + 1).map(|s| &s.tok) == Some(&Tok::LBracket)
        {
            self.bump(); // first `[`
            self.bump(); // second `[`
            let (inner, at) = self.deref_inner()?;
            return Ok((CallTarget::Deref(Box::new(inner)), at));
        }
        let at = self.pos();
        let name = self.ident_name()?;
        Ok((self.call_target_from(name)?, at))
    }

    /// A `[[ ]]` call's pointer, its `]]` eaten, and the call's position, the pointer's own.
    fn deref_inner(&mut self) -> Result<(Expr, Pos), CompileError> {
        let inner = self.expr()?;
        self.expect(&Tok::RBracket)?;
        self.expect(&Tok::RBracket)?;
        let at = inner.at;
        Ok((inner, at))
    }

    // `expect(LParen)`, then `args_list()`, then the `Expr::Call` node.
    // Shared by every call form: bare, path, deref, method and threaded.
    fn finish_call(
        &mut self,
        recv: Option<Box<Expr>>,
        target: CallTarget,
        threaded: bool,
        at: Pos,
    ) -> Result<Expr, CompileError> {
        self.expect(&Tok::LParen)?;
        let args = self.args_list()?;
        Ok(Expr {
            at,
            kind: ExprKind::Call {
                recv,
                target,
                args,
                threaded,
            },
        })
    }

    fn args_list(&mut self) -> Result<Vec<Expr>, CompileError> {
        if self.eat(&Tok::RParen) {
            return Ok(Vec::new());
        }
        let mut args = Vec::new();
        loop {
            args.push(self.expr()?);
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(&Tok::RParen)?;
        Ok(args)
    }

    // The reference keywords (`self`, `level`, `game`, `anim`, `undefined`) match in any case, like
    // every other identifier.
    fn primary(&mut self) -> Result<Expr, CompileError> {
        let at = self.pos();
        let kind = match self.peek().clone() {
            Tok::Int(n) => ExprKind::Int(n),
            Tok::Float(f) => ExprKind::Float(f),
            Tok::Str(s) => ExprKind::Str(s),
            Tok::Localized(s) => ExprKind::Localized(s),
            Tok::Anim(s) => ExprKind::Anim(s),
            Tok::AnimtreeRef => ExprKind::AnimtreeRef,
            Tok::LBracket => return self.bracket_primary(),
            Tok::LParen => return self.paren_primary(),
            Tok::Ident(name) => {
                self.bump();
                return self.ident_primary(name, at);
            }
            // `::Callback_StartGameType`: no file segment, unlike `ident_primary`'s
            // `path\path::name`.
            Tok::ColonColon => {
                self.bump();
                let kind = ExprKind::FuncRef {
                    file: String::new(),
                    name: self.ident_name()?,
                };
                return Ok(Expr { at, kind });
            }
            _ => return Err(self.err("expected an expression")),
        };
        self.bump();
        Ok(Expr { at, kind })
    }

    // There is no `[[` token: two adjacent `[` are read as one form only here.
    fn bracket_primary(&mut self) -> Result<Expr, CompileError> {
        let at = self.pos();
        self.bump(); // first `[`
        if self.eat(&Tok::RBracket) {
            let kind = ExprKind::EmptyArray;
            return Ok(Expr { at, kind });
        }
        self.expect(&Tok::LBracket)?;
        let (inner, at) = self.deref_inner()?;
        if *self.peek() == Tok::LParen {
            return self.finish_call(None, CallTarget::Deref(Box::new(inner)), false, at);
        }
        // The corpus never leaves a deref uncalled; fall back to the
        // referenced value itself rather than invent an AST node for it.
        Ok(inner)
    }

    // A parenthesized expression, or `(a, b, c)` as a vector literal once a
    // comma follows the first element.
    fn paren_primary(&mut self) -> Result<Expr, CompileError> {
        let at = self.pos();
        self.bump(); // `(`
        let first = self.expr()?;
        if self.eat(&Tok::Comma) {
            let second = self.expr()?;
            self.expect(&Tok::Comma)?;
            let third = self.expr()?;
            self.expect(&Tok::RParen)?;
            let kind = ExprKind::VectorLit(Box::new(first), Box::new(second), Box::new(third));
            return Ok(Expr { at, kind });
        }
        self.expect(&Tok::RParen)?;
        Ok(first)
    }

    // `first` is already consumed.
    fn ident_primary(&mut self, first: String, at: Pos) -> Result<Expr, CompileError> {
        let global = match first.to_ascii_lowercase().as_str() {
            "self" => Some(ExprKind::SelfRef),
            "level" => Some(ExprKind::LevelRef),
            "game" => Some(ExprKind::GameRef),
            "anim" => Some(ExprKind::AnimRef),
            "undefined" => Some(ExprKind::Undefined),
            _ => None,
        };
        if let Some(kind) = global {
            return Ok(Expr { at, kind });
        }

        let mut path = vec![first.clone()];
        while self.eat(&Tok::Backslash) {
            path.push(self.ident_name()?);
        }
        // A bare `name::func`, without a backslash, takes this branch too; no shipped script has
        // one.
        if *self.peek() == Tok::ColonColon {
            self.bump();
            let name = self.ident_name()?;
            let file = path.join("/").to_ascii_lowercase();
            if *self.peek() == Tok::LParen {
                return self.finish_call(None, CallTarget::Path { file, name }, false, at);
            }
            let kind = ExprKind::FuncRef { file, name };
            return Ok(Expr { at, kind });
        }

        if path.len() > 1 {
            return Err(self.err("expected :: to close a namespaced path"));
        }

        if *self.peek() == Tok::LParen {
            return self.finish_call(None, CallTarget::Name(first), false, at);
        }
        let kind = ExprKind::Local(first);
        Ok(Expr { at, kind })
    }

    fn file(&mut self) -> Result<File, CompileError> {
        let mut file = File::default();
        while *self.peek() != Tok::Eof {
            match self.peek().clone() {
                Tok::UsingAnimtree(name) => {
                    self.bump();
                    self.expect(&Tok::Semi)?;
                    file.animtrees.push(name);
                }
                // `#include maps\mp\_utility;`: a backslash path, no `::`.
                // The lexer only makes the token under CoD2.
                Tok::Include => {
                    let at = self.pos();
                    self.bump();
                    let mut path = vec![self.ident_name()?];
                    while self.eat(&Tok::Backslash) {
                        path.push(self.ident_name()?);
                    }
                    self.expect(&Tok::Semi)?;
                    file.includes.push(Include {
                        path: crate::canonical(&path.join("/")),
                        at,
                    });
                }
                _ => file.funcs.push(self.func_def()?),
            }
        }
        Ok(file)
    }

    fn func_def(&mut self) -> Result<FuncDef, CompileError> {
        let at = self.pos();
        let name = self.ident_name()?;
        self.expect(&Tok::LParen)?;
        let mut params = Vec::new();
        if !self.eat(&Tok::RParen) {
            loop {
                params.push(self.ident_name()?);
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
            self.expect(&Tok::RParen)?;
        }
        let body = self.block()?;
        Ok(FuncDef {
            name,
            params,
            body,
            at,
        })
    }

    fn block(&mut self) -> Result<Vec<Stmt>, CompileError> {
        self.expect(&Tok::LBrace)?;
        let mut stmts = Vec::new();
        while *self.peek() != Tok::RBrace {
            stmts.extend(self.statement()?);
        }
        self.bump(); // `}`
        Ok(stmts)
    }

    // If/while/for/do bodies accept a `{ ... }` block or one bare statement;
    // `statement()` already flattens both shapes into a `Vec<Stmt>`.
    fn body(&mut self) -> Result<Vec<Stmt>, CompileError> {
        self.statement()
    }

    // A nested `{ ... }` block has no `Stmt` of its own and flattens into its statements; a bare
    // `;` gives none.
    fn statement(&mut self) -> Result<Vec<Stmt>, CompileError> {
        self.enter()?;
        let stmts = self.statement_at()?;
        self.leave(1);
        Ok(stmts)
    }

    fn statement_at(&mut self) -> Result<Vec<Stmt>, CompileError> {
        match self.peek().clone() {
            Tok::LBrace => self.block(),
            Tok::Semi => {
                self.bump();
                Ok(Vec::new())
            }
            Tok::If => Ok(vec![self.if_stmt()?]),
            Tok::While => Ok(vec![self.while_stmt()?]),
            Tok::Do => Ok(vec![self.do_while_stmt()?]),
            Tok::For => Ok(vec![self.for_stmt()?]),
            Tok::Switch => Ok(vec![self.switch_stmt()?]),
            Tok::Return => {
                let at = self.pos();
                self.bump();
                if self.eat(&Tok::Semi) {
                    Ok(vec![Stmt {
                        at,
                        kind: StmtKind::Return(None),
                    }])
                } else {
                    let e = self.expr()?;
                    self.expect(&Tok::Semi)?;
                    Ok(vec![Stmt {
                        at,
                        kind: StmtKind::Return(Some(e)),
                    }])
                }
            }
            Tok::Break => {
                let at = self.pos();
                self.bump();
                self.expect(&Tok::Semi)?;
                Ok(vec![Stmt {
                    at,
                    kind: StmtKind::Break,
                }])
            }
            Tok::Continue => {
                let at = self.pos();
                self.bump();
                self.expect(&Tok::Semi)?;
                Ok(vec![Stmt {
                    at,
                    kind: StmtKind::Continue,
                }])
            }
            Tok::WaitTillFrameEnd => {
                let at = self.pos();
                self.bump();
                self.expect(&Tok::Semi)?;
                Ok(vec![Stmt {
                    at,
                    kind: StmtKind::WaitTillFrameEnd,
                }])
            }
            Tok::Wait => {
                let at = self.pos();
                self.bump();
                let e = self.expr()?;
                self.expect(&Tok::Semi)?;
                Ok(vec![Stmt {
                    at,
                    kind: StmtKind::Wait(e),
                }])
            }
            // A receiverless `thread f();` stands only in statement position; `postfix` handles the
            // other form. The target may be a deref (`thread [[shoot]]();`).
            Tok::Thread => {
                let at = self.pos();
                self.bump();
                let (target, name) = self.call_target()?;
                let call = self.finish_call(None, target, true, name)?;
                self.expect(&Tok::Semi)?;
                Ok(vec![Stmt {
                    at,
                    kind: StmtKind::Expr(call),
                }])
            }
            _ => {
                let s = self.simple_stmt()?;
                self.expect(&Tok::Semi)?;
                Ok(vec![s])
            }
        }
    }

    fn if_stmt(&mut self) -> Result<Stmt, CompileError> {
        let at = self.pos();
        self.bump(); // `if`
        self.expect(&Tok::LParen)?;
        let cond = self.expr()?;
        self.expect(&Tok::RParen)?;
        let then = self.body()?;
        let otherwise = if self.eat(&Tok::Else) {
            Some(self.body()?)
        } else {
            None
        };
        Ok(Stmt {
            at,
            kind: StmtKind::If {
                cond,
                then,
                otherwise,
            },
        })
    }

    fn while_stmt(&mut self) -> Result<Stmt, CompileError> {
        let at = self.pos();
        self.bump(); // `while`
        self.expect(&Tok::LParen)?;
        let cond = self.expr()?;
        self.expect(&Tok::RParen)?;
        let body = self.body()?;
        Ok(Stmt {
            at,
            kind: StmtKind::While { cond, body },
        })
    }

    // The body runs before the condition is first tested, which is the
    // whole difference from `while`.
    fn do_while_stmt(&mut self) -> Result<Stmt, CompileError> {
        let at = self.pos();
        self.bump(); // `do`
        let body = self.body()?;
        self.expect(&Tok::While)?;
        self.expect(&Tok::LParen)?;
        let cond = self.expr()?;
        self.expect(&Tok::RParen)?;
        self.expect(&Tok::Semi)?;
        Ok(Stmt {
            at,
            kind: StmtKind::DoWhile { body, cond },
        })
    }

    fn for_stmt(&mut self) -> Result<Stmt, CompileError> {
        let at = self.pos();
        self.bump(); // `for`
        self.expect(&Tok::LParen)?;
        let init = if *self.peek() == Tok::Semi {
            None
        } else {
            Some(Box::new(self.simple_stmt()?))
        };
        self.expect(&Tok::Semi)?;
        let cond = if *self.peek() == Tok::Semi {
            None
        } else {
            Some(self.expr()?)
        };
        self.expect(&Tok::Semi)?;
        let step = if *self.peek() == Tok::RParen {
            None
        } else {
            Some(Box::new(self.simple_stmt()?))
        };
        self.expect(&Tok::RParen)?;
        let body = self.body()?;
        Ok(Stmt {
            at,
            kind: StmtKind::For {
                init,
                cond,
                step,
                body,
            },
        })
    }

    // An arm with no body falls into the next. `default` keeps its place.
    fn switch_stmt(&mut self) -> Result<Stmt, CompileError> {
        let at = self.pos();
        self.bump(); // `switch`
        self.expect(&Tok::LParen)?;
        let subject = self.expr()?;
        self.expect(&Tok::RParen)?;
        self.expect(&Tok::LBrace)?;

        let mut arms: Vec<SwitchArm> = Vec::new();

        while *self.peek() != Tok::RBrace {
            let at = self.pos();
            match self.peek().clone() {
                Tok::Case => {
                    self.bump();
                    let label = self.expr()?;
                    self.expect(&Tok::Colon)?;
                    arms.push(SwitchArm {
                        at,
                        label: ArmLabel::Case(label),
                        body: Vec::new(),
                    });
                }
                Tok::Default => {
                    self.bump();
                    self.expect(&Tok::Colon)?;
                    arms.push(SwitchArm {
                        at,
                        label: ArmLabel::Default,
                        body: Vec::new(),
                    });
                }
                _ => {
                    let stmts = self.statement()?;
                    arms.last_mut()
                        .ok_or_else(|| self.err("statement before any case label"))?
                        .body
                        .extend(stmts);
                }
            }
        }
        self.bump(); // `}`
        Ok(Stmt {
            at,
            kind: StmtKind::Switch { subject, arms },
        })
    }

    // Compound assignment and increment/decrement desugar into `Assign`. The trailing `;` stays: a
    // `for` clause has none.
    fn simple_stmt(&mut self) -> Result<Stmt, CompileError> {
        let at = self.pos();
        let target = self.expr()?;
        let kind = match self.peek().clone() {
            Tok::Assign => {
                self.bump();
                // CoD2 takes `x = thread f();`, which stores what `f` returned if it never
                // suspended, else undefined (cod2-gsc-diff.md 3.5).
                let value = if self.dialect.cod2_family() && *self.peek() == Tok::Thread {
                    self.bump();
                    let (target, at) = self.call_target()?;
                    self.finish_call(None, target, true, at)?
                } else {
                    self.expr()?
                };
                StmtKind::Assign { target, value }
            }
            Tok::PlusAssign => self.compound_assign(target, BinOp::Add)?,
            Tok::MinusAssign => self.compound_assign(target, BinOp::Sub)?,
            Tok::StarAssign => self.compound_assign(target, BinOp::Mul)?,
            Tok::SlashAssign => self.compound_assign(target, BinOp::Div)?,
            Tok::PipeAssign => self.compound_assign(target, BinOp::BitOr)?,
            Tok::PlusPlus => {
                self.bump();
                self.step_assign(target, BinOp::Inc)
            }
            Tok::MinusMinus => {
                self.bump();
                self.step_assign(target, BinOp::Dec)
            }
            _ => StmtKind::Expr(target),
        };
        Ok(Stmt { at, kind })
    }

    fn compound_assign(&mut self, target: Expr, op: BinOp) -> Result<StmtKind, CompileError> {
        let at = self.pos();
        self.bump();
        let rhs = self.expr()?;
        let kind = ExprKind::Bin(op, Box::new(target.clone()), Box::new(rhs));
        let value = Expr { at, kind };
        Ok(StmtKind::Assign { target, value })
    }

    fn step_assign(&mut self, target: Expr, op: BinOp) -> StmtKind {
        let at = target.at;
        let one = Expr {
            at,
            kind: ExprKind::Int(1),
        };
        let kind = ExprKind::Bin(op, Box::new(target.clone()), Box::new(one));
        let value = Expr { at, kind };
        StmtKind::Assign { target, value }
    }
}

/// Lexes and parses a whole script file as CoD 1.1 script.
pub fn parse_file(src: &str) -> Result<File, CompileError> {
    parse_file_dialect(src, Dialect::Cod1)
}

/// [`parse_file`] under a given game's grammar.
pub fn parse_file_dialect(src: &str, dialect: Dialect) -> Result<File, CompileError> {
    let toks = crate::lex::lex_dialect(src, dialect)?;
    Parser::with_dialect(&toks, dialect).file()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expr(src: &str) -> ExprKind {
        let toks = crate::lex::lex(src).unwrap();
        let mut p = Parser::new(&toks);
        p.expr().unwrap().kind
    }

    fn expr_err(src: &str) -> CompileError {
        let toks = crate::lex::lex(src).unwrap();
        let mut p = Parser::new(&toks);
        p.expr().unwrap_err()
    }

    #[test]
    fn logical_or_is_loosest() {
        let e = expr("a && b || c");
        let ExprKind::Bin(BinOp::Or, l, _) = e else {
            panic!("{e:?}")
        };
        assert!(matches!(l.kind, ExprKind::Bin(BinOp::And, _, _)));
    }

    #[test]
    fn casts_apply_to_the_following_unary() {
        let e = expr("(int)(x + 360) % 360");
        let ExprKind::Bin(BinOp::Mod, l, _) = e else {
            panic!("{e:?}")
        };
        assert!(matches!(l.kind, ExprKind::Cast(Cast::Int, _)));
    }

    /// `maps/_load.gsc:1416` `if (self.Wait > 0)`: `Wait` is a keyword
    /// everywhere else, but legal as a field name.
    #[test]
    fn field_name_can_be_a_keyword() {
        let e = expr("self.Wait");
        let ExprKind::Field(recv, name) = e else {
            panic!("{e:?}")
        };
        assert!(matches!(recv.kind, ExprKind::SelfRef));
        assert_eq!(name, "wait");
    }

    // `keyword_text` is a hand-kept inverse of `lex::keyword`.
    #[test]
    fn keyword_text_round_trips_every_keyword() {
        let keywords = [
            Tok::If,
            Tok::Else,
            Tok::While,
            Tok::Do,
            Tok::For,
            Tok::Switch,
            Tok::Case,
            Tok::Default,
            Tok::Break,
            Tok::Continue,
            Tok::Return,
            Tok::Thread,
            Tok::Wait,
        ];
        assert_eq!(keywords.len(), 13);
        for tok in &keywords {
            let text = keyword_text(tok).unwrap_or_else(|| panic!("no keyword_text for {tok:?}"));
            let relexed = crate::lex::lex(text).expect("keyword text always lexes");
            assert_eq!(
                &relexed[0].tok, tok,
                "{text:?} relexes to {:?}, not back to {tok:?}",
                relexed[0].tok
            );
        }
    }

    #[test]
    fn a_namespaced_path_without_double_colon_is_an_error() {
        expr_err(r#"maps\_load(1)"#);
        expr_err(r#"maps\_load"#);
    }

    /// `animscripts/cover_prone.gsc:23` `self [[anim.SetPoseMovement]](...)`,
    /// a receiver-attached call through a dereferenced pointer, no `thread`.
    #[test]
    fn method_call_can_target_a_dereferenced_pointer() {
        let toks = crate::lex::lex(r#"self [[anim.SetPoseMovement]]("prone", "stop")"#).unwrap();
        let e = Parser::new(&toks).expr().unwrap();
        let ExprKind::Call {
            recv: Some(recv),
            target: CallTarget::Deref(inner),
            args,
            threaded: false,
        } = e.kind
        else {
            panic!("{e:?}")
        };
        assert!(matches!(recv.kind, ExprKind::SelfRef));
        assert!(matches!(inner.kind, ExprKind::Field(_, _)));
        assert_eq!(args.len(), 2);
        // The caret goes under the pointer's field name.
        assert_eq!(e.at, Pos { line: 1, col: 12 });
    }

    /// `animscripts/combat.gsc:15` `self animscripts\wounded::combat(...);`.
    #[test]
    fn method_call_target_can_be_namespaced() {
        let e = expr(r#"self animscripts\wounded::combat("pose is wounded")"#);
        let ExprKind::Call {
            recv: Some(recv),
            target: CallTarget::Path { file, name },
            args,
            ..
        } = e
        else {
            panic!("{e:?}")
        };
        assert!(matches!(recv.kind, ExprKind::SelfRef));
        assert_eq!(file, "animscripts/wounded");
        assert_eq!(name, "combat");
        assert_eq!(args.len(), 1);
    }

    #[test]
    fn a_namespaced_receiver_call_without_double_colon_is_an_error() {
        expr_err(r#"self a\b\c(1)"#);
    }

    /// `animscripts/b30cal/prone.gsc:51` `self UseAnimTree(#animtree);`.
    #[test]
    fn bare_animtree_directive_is_an_expression() {
        assert!(matches!(expr("#animtree"), ExprKind::AnimtreeRef));
    }

    fn file(src: &str) -> File {
        parse_file(src).unwrap()
    }

    fn statement(f: &File, i: usize) -> &Expr {
        match &f.funcs[0].body[i].kind {
            StmtKind::Expr(e) => e,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn nesting_past_the_cap_is_a_parse_error() {
        let n = 100_000;
        let cases = [
            format!("f() {{ x = {}1{}; }}", "(".repeat(n), ")".repeat(n)),
            format!("f() {{ x = {}1; }}", "!".repeat(n)),
            format!("f() {{ {}{} }}", "{".repeat(n), "}".repeat(n)),
            format!("f() {{ {} x = 1; }}", "if (1) ".repeat(n)),
            format!("f() {{ x = 1{}; }}", "+1".repeat(n)),
            format!("f() {{ x = a{}; }}", ".b".repeat(n)),
        ];
        for src in &cases {
            let e = parse_file(src).unwrap_err();
            assert!(e.msg.contains("nested past"), "{}", e.msg);
        }
    }

    #[test]
    fn nesting_under_the_cap_compiles() {
        let n = MAX_DEPTH as usize - 8;
        let cases = [
            format!("f() {{ x = {}1{}; }}", "(".repeat(n), ")".repeat(n)),
            format!("f() {{ x = 1{}; }}", "+1".repeat(n)),
            format!("f() {{ {} x = 1; }}", "if (1) ".repeat(n)),
        ];
        for src in &cases {
            let ast = parse_file_dialect(src, Dialect::Cod2).unwrap();
            let mut interner = crate::atom::Interner::default();
            let opts = crate::compile::CompileOptions {
                dialect: Dialect::Cod2,
                ..Default::default()
            };
            crate::compile::compile_file_with(&ast, "t", &mut interner, &opts).unwrap();
        }
    }

    #[test]
    fn hostile_scripts_never_panic_hang_or_fill_memory() {
        let script = "main( n ) {\n level.x[ \"k\" ] = ( 1, -2.5, n * 7 );\n\
            for ( i = 0; i < 9; i++ ) { if ( !isdefined( n ) || i & 1 ) continue; wait 0.5; }\n\
            switch ( n ) { case 1: self thread a\\b::c( &\"REF\" ); break; default: return n; }\n}\n";
        let compiles = |b: &[u8]| {
            let text = vcod_common::text::latin1(b);
            [Dialect::Cod1, Dialect::Cod2, Dialect::Cod4].map(|dialect| {
                let opts = crate::compile::CompileOptions {
                    dialect,
                    ..Default::default()
                };
                parse_file_dialect(&text, dialect).is_ok_and(|ast| {
                    let mut names = crate::atom::Interner::default();
                    crate::compile::compile_file_with(&ast, "t", &mut names, &opts).is_ok()
                })
            }) == [true; 3]
        };
        vcod_common::testing::fuzz_files(&[("gsc", script.into(), compiles)], 3000);
    }

    /// One script in the corpus uses this, animscripts/predict.gsc.
    #[test]
    fn do_while_runs_its_body_before_testing() {
        let f = file("m() { do { x(); } while (cond); }");
        let StmtKind::DoWhile { body, .. } = &f.funcs[0].body[0].kind else {
            panic!()
        };
        assert_eq!(body.len(), 1);
    }

    #[test]
    fn pipe_assign_desugars_to_bitwise_or() {
        let f = file("m() { iDFlags |= level.iDFLAGS_NO_KNOCKBACK; }");
        let StmtKind::Assign {
            value:
                Expr {
                    kind: ExprKind::Bin(BinOp::BitOr, _, _),
                    ..
                },
            ..
        } = &f.funcs[0].body[0].kind
        else {
            panic!("|= must desugar to a BitOr assignment")
        };
    }

    /// `animscripts/mg42/common.gsc:42` `thread [[shoot]](turret);` and
    /// `maps/_utility.gsc:181` `level thread [[process]](ents[i], var);`.
    #[test]
    fn threaded_calls_can_target_a_dereferenced_pointer() {
        let f = file(r#"m() { thread [[shoot]](turret); level thread [[process]](x); }"#);
        let ExprKind::Call {
            recv: None,
            target: CallTarget::Deref(_),
            threaded: true,
            ..
        } = &statement(&f, 0).kind
        else {
            panic!("{:?}", f.funcs[0].body[0])
        };
        let ExprKind::Call {
            recv: Some(_),
            target: CallTarget::Deref(_),
            threaded: true,
            ..
        } = &statement(&f, 1).kind
        else {
            panic!("{:?}", f.funcs[0].body[1])
        };
    }

    #[test]
    fn statement_level_thread_can_target_a_namespaced_path() {
        let f = file(r#"m() { thread maps\_utility::foo(); }"#);
        let ExprKind::Call {
            recv: None,
            target: CallTarget::Path { file, name },
            threaded: true,
            ..
        } = &statement(&f, 0).kind
        else {
            panic!("{:?}", f.funcs[0].body[0])
        };
        assert_eq!(file, "maps/_utility");
        assert_eq!(name, "foo");
    }

    #[test]
    fn using_animtree_is_collected_not_a_statement() {
        let f = file(r#"#using_animtree("30cal"); m() { }"#);
        assert_eq!(f.animtrees, vec!["30cal"]);
        assert_eq!(f.funcs.len(), 1);
    }

    #[test]
    fn a_parse_error_names_its_line() {
        let e = parse_file("m() {\n\n  a = ;\n}").unwrap_err();
        assert_eq!(e.at.line, 3);
    }
}
