//! Lowers a parsed `ast::File` to per-function bytecode. For
//! `Op::Call`/`Op::CallBuiltin`/`Op::CallPtr` the receiver (if `has_recv`) is pushed first, then
//! the arguments in order, then (for `CallPtr` only) the function pointer. Every call op leaves
//! exactly one value; `waittill`/`notify`/`endon` push an `undefined` after their op, so
//! statement-level code pops them alike.

use std::collections::{HashMap, HashSet};

use crate::ast::{
    self, ArmLabel, BinOp, CallTarget, Cast, Expr, ExprKind, FuncDef, Pos, Stmt, StmtKind,
    SwitchArm,
};
use crate::atom::{Atom, Interner};
use crate::bytecode::{Function, Op};
use crate::value::{FuncRef, Value};
use crate::vm::fold;
use crate::{Dialect, VmProfile};

/// What the lexer, the parser or the compiler refuses, and where.
#[derive(Debug)]
pub struct CompileError {
    pub at: Pos,
    pub msg: String,
}

/// What a compile needs beyond the file itself.
pub struct CompileOptions<'a> {
    pub dialect: Dialect,
    /// The names of the functions an `#include`d file defines, by its
    /// canonical path; `None` when there is no such file. Read only for a
    /// CoD2 file that has an `#include`.
    pub include_funcs: &'a dyn Fn(&str) -> Option<Vec<String>>,
    /// Whether an unqualified name is an engine builtin, which beats an
    /// included function of the same name (cod2-gsc-diff.md 3.1). Without
    /// a table no name is one, so an included function always wins.
    pub is_builtin: Option<&'a dyn Fn(&str) -> bool>,
}

fn no_includes(_: &str) -> Option<Vec<String>> {
    None
}

impl Default for CompileOptions<'static> {
    /// CoD 1.1, no includes, no builtin table.
    fn default() -> Self {
        CompileOptions {
            dialect: Dialect::Cod1,
            include_funcs: &no_includes,
            is_builtin: None,
        }
    }
}

/// Compiles every function in `file` as CoD 1.1 script. `path` is this file's canonical script
/// path, which `::name` pointers and local calls resolve to.
pub fn compile_file(
    file: &ast::File,
    path: &str,
    interner: &mut Interner,
) -> Result<Vec<Function>, CompileError> {
    compile_file_with(file, path, interner, &CompileOptions::default())
}

/// [`compile_file`] under `opts`.
pub fn compile_file_with(
    file: &ast::File,
    path: &str,
    interner: &mut Interner,
    opts: &CompileOptions,
) -> Result<Vec<Function>, CompileError> {
    let file_atom = interner.intern_folded(path);
    // A bare `#animtree` resolves against the last `#using_animtree` in the file, wherever it
    // stands. No stock MP script reads it back.
    let animtree = file.animtrees.last().map(|s| interner.intern_folded(s));

    let mut local_funcs = HashSet::new();
    for f in &file.funcs {
        if !local_funcs.insert(interner.intern_folded(&f.name)) {
            // CoD2's wording (cod2-gsc-diff.md 3.1); 1.1d has no such string.
            let msg = if opts.dialect.cod2_family() {
                format!("function '{}' already defined in '{path}'", f.name)
            } else {
                format!("function {} is defined twice in {path}", f.name)
            };
            return Err(CompileError { at: f.at, msg });
        }
    }
    let included = link_includes(file, path, interner, &local_funcs, opts)?;

    let mut out = Vec::with_capacity(file.funcs.len());
    for f in &file.funcs {
        if opts.dialect.cod2_family() {
            crate::definite::check(f)?;
        }
        let c = Compiler {
            interner: &mut *interner,
            dialect: opts.dialect,
            is_builtin: opts.is_builtin,
            file_atom,
            local_funcs: &local_funcs,
            included: &included,
            animtree,
            locals: HashMap::new(),
            slots: 0,
            code: Vec::new(),
            consts: Vec::new(),
            at: Vec::new(),
            cur_at: f.at,
            break_stack: Vec::new(),
            continue_stack: Vec::new(),
            switch_counter: 0,
        };
        out.push(c.compile_function(f)?);
    }
    Ok(out)
}

/// CoD2's include pass: every function an `#include`d file defines, for the unqualified calls the
/// file's own functions and the builtins leave. Not transitive (cod2-gsc-diff.md 3.1).
fn link_includes(
    file: &ast::File,
    path: &str,
    interner: &mut Interner,
    local_funcs: &HashSet<Atom>,
    opts: &CompileOptions,
) -> Result<HashMap<Atom, Atom>, CompileError> {
    let mut included = HashMap::new();
    let mut seen = HashSet::new();
    for inc in &file.includes {
        let err = |msg: String| CompileError { at: inc.at, msg };
        if !seen.insert(inc.path.as_str()) {
            return Err(err(format!("Duplicate #include {}", inc.path)));
        }
        let funcs = (opts.include_funcs)(&inc.path)
            .ok_or_else(|| err(format!("could not find script '{}'", inc.path)))?;
        let inc_atom = interner.intern_folded(&inc.path);
        for name in funcs {
            let atom = interner.intern_folded(&name);
            // Retail's message names the including file, at the `#include` line (`probe_c2d`). That
            // two includes defining one name fail alike is not measured.
            if local_funcs.contains(&atom) || included.insert(atom, inc_atom).is_some() {
                return Err(err(format!(
                    "function '{name}' already defined in '{path}.gsc'"
                )));
            }
        }
    }
    Ok(included)
}

struct Compiler<'a> {
    interner: &'a mut Interner,
    dialect: Dialect,
    is_builtin: Option<&'a dyn Fn(&str) -> bool>,
    file_atom: Atom,
    local_funcs: &'a HashSet<Atom>,
    /// Folded function name to the included file defining it (CoD2).
    included: &'a HashMap<Atom, Atom>,
    animtree: Option<Atom>,
    locals: HashMap<String, u16>,
    /// Slots handed out so far: one per parameter, repeated names
    /// included, then one per new local name.
    slots: u16,
    code: Vec<Op>,
    consts: Vec<Value>,
    /// Each instruction's source position, and the one `emit` records.
    at: Vec<Pos>,
    cur_at: Pos,
    /// Patch sites (indices into `code`) for `break`, one frame per
    /// enclosing loop or switch.
    break_stack: Vec<Vec<usize>>,
    /// Patch sites for `continue`, one frame per enclosing loop. A switch
    /// does not push a frame, so `continue` inside one reaches the loop
    /// around it.
    continue_stack: Vec<Vec<usize>>,
    /// Numbers each switch's hidden subject local (`$switch0`, `$switch1`,
    /// ...) so nested or sequential switches in one function get distinct
    /// slots. `$` cannot start a source identifier, so these never collide.
    switch_counter: u32,
}

impl<'a> Compiler<'a> {
    fn err(&self, msg: impl Into<String>) -> CompileError {
        CompileError {
            at: self.cur_at,
            msg: msg.into(),
        }
    }

    fn emit(&mut self, op: Op) -> usize {
        self.emit_at(self.cur_at, op)
    }

    fn emit_at(&mut self, at: Pos, op: Op) -> usize {
        self.code.push(op);
        self.at.push(at);
        self.code.len() - 1
    }

    fn add_const(&mut self, v: Value) -> Result<u16, CompileError> {
        self.consts.push(v);
        u16::try_from(self.consts.len() - 1).map_err(|_| self.err("too many constants"))
    }

    fn push_const(&mut self, v: Value) -> Result<(), CompileError> {
        let idx = self.add_const(v)?;
        self.emit(Op::Const(idx));
        Ok(())
    }

    /// What the code in `range` comes to, if it is a constant CoD2's compiler folds
    /// (`EvalPrimitiveExpression`, Mac 0x92550).
    fn constant(&self, range: std::ops::Range<usize>) -> Option<Value> {
        let [Op::Const(i)] = self.code[range] else {
            return None;
        };
        let v = self.consts[usize::from(i)];
        (!matches!(v, Value::Anim(_) | Value::Function(_))).then_some(v)
    }

    /// The operator `op` at `at` over the operands compiled from `l` and from `r` on. CoD2 and CoD4
    /// work it out here on two constants, and a pair it does not take is a compile error
    /// (cod11-gsc-language.md 9.1.3).
    fn emit_binary(&mut self, at: Pos, op: Op, l: usize, r: usize) -> Result<(), CompileError> {
        let pair = self
            .constant(l..r)
            .zip(self.constant(r..self.code.len()))
            .filter(|_| self.dialect.cod2_family());
        let Some((a, b)) = pair else {
            self.emit_at(at, op);
            return Ok(());
        };
        let rules = match self.dialect {
            Dialect::Cod4 => &VmProfile::COD4,
            _ => &VmProfile::COD2,
        };
        let v = fold(self.interner, rules, op, a, b).map_err(|kind| CompileError {
            at,
            msg: kind.to_string(),
        })?;
        self.interner.pin(v);
        self.fold_to(l, v)
    }

    /// The code from `from` on becomes the constant `v`.
    fn fold_to(&mut self, from: usize, v: Value) -> Result<(), CompileError> {
        self.code.truncate(from);
        self.at.truncate(from);
        self.push_const(v)
    }

    /// Gets or allocates a stable slot for a local, case-folded like every
    /// other identifier the engine matches. Re-mentioning an existing name
    /// (including a parameter) reuses its slot.
    fn local_slot(&mut self, name: &str) -> Result<u16, CompileError> {
        let folded = name.to_ascii_lowercase();
        if let Some(&slot) = self.locals.get(&folded) {
            return Ok(slot);
        }
        let slot = self.next_slot()?;
        self.locals.insert(folded, slot);
        Ok(slot)
    }

    fn next_slot(&mut self) -> Result<u16, CompileError> {
        let slot = self.slots;
        self.slots = slot
            .checked_add(1)
            .ok_or_else(|| self.err("too many locals"))?;
        Ok(slot)
    }

    /// A new slot even for a repeated name: arguments bind by position (`make_frame`). The last one
    /// owns the name (`maps/redsquare.gsc`).
    fn declare_param(&mut self, name: &str) -> Result<(), CompileError> {
        let folded = name.to_ascii_lowercase();
        let slot = self.next_slot()?;
        self.locals.insert(folded, slot);
        Ok(())
    }

    fn patch(&mut self, idx: usize, target: u32) {
        match &mut self.code[idx] {
            Op::Jump(t) | Op::JumpIfFalse(t) | Op::JumpIfTrue(t) | Op::SwitchKey(t) => *t = target,
            other => unreachable!("patch target {other:?} is not a jump"),
        }
    }

    fn compile_function(mut self, def: &FuncDef) -> Result<Function, CompileError> {
        for p in &def.params {
            self.declare_param(p)?;
        }
        let params = u8::try_from(def.params.len()).map_err(|_| self.err("too many parameters"))?;
        self.compile_block(&def.body)?;
        // Judged on the source's last statement, not on the last op: a jump may land just past the
        // body.
        let last_is_return = matches!(
            def.body.last(),
            Some(Stmt {
                kind: StmtKind::Return(_),
                ..
            })
        );
        if !last_is_return {
            self.emit(Op::ReturnUndef);
        }
        let name = self.interner.intern_folded(&def.name);
        let locals = self.slots;
        Ok(Function {
            file: self.file_atom,
            name,
            params,
            locals,
            code: self.code,
            prepared: Default::default(),
            consts: self.consts,
            at: self.at,
            decl: def.at,
        })
    }

    fn compile_block(&mut self, stmts: &[Stmt]) -> Result<(), CompileError> {
        for s in stmts {
            self.compile_stmt(s)?;
        }
        Ok(())
    }

    fn compile_stmt(&mut self, s: &Stmt) -> Result<(), CompileError> {
        self.cur_at = s.at;
        match &s.kind {
            StmtKind::Expr(e) => {
                self.compile_expr(e)?;
                self.emit(Op::Pop);
            }
            StmtKind::Assign { target, value } => self.compile_assign(target, value)?,
            StmtKind::If {
                cond,
                then,
                otherwise,
            } => self.compile_if(cond, then, otherwise.as_deref())?,
            StmtKind::While { cond, body } => self.compile_while(cond, body)?,
            StmtKind::DoWhile { body, cond } => self.compile_do_while(body, cond)?,
            StmtKind::For {
                init,
                cond,
                step,
                body,
            } => self.compile_for(init.as_deref(), cond.as_ref(), step.as_deref(), body)?,
            StmtKind::Switch {
                subject,
                lead,
                arms,
            } => self.compile_switch(subject, lead, arms)?,
            StmtKind::Return(e) => match e {
                Some(e) => {
                    self.compile_expr(e)?;
                    self.emit(Op::Return);
                }
                None => {
                    self.emit(Op::ReturnUndef);
                }
            },
            StmtKind::Break => self.compile_break()?,
            StmtKind::Continue => self.compile_continue()?,
            StmtKind::Wait(e) => {
                self.compile_expr(e)?;
                self.emit(Op::Wait);
            }
            StmtKind::WaitTillFrameEnd => {
                self.emit(Op::WaitTillFrameEnd);
            }
        }
        Ok(())
    }

    fn compile_assign(&mut self, target: &Expr, value: &Expr) -> Result<(), CompileError> {
        match &target.kind {
            ExprKind::Local(name) => {
                self.compile_expr(value)?;
                let slot = self.local_slot(name)?;
                self.emit(Op::StoreLocal(slot));
            }
            // The value runs before the target is read: one that replaces the target's object or
            // array writes into the new one (`probe_assign_order`).
            ExprKind::Field(obj, name) => {
                self.check_object(obj)?;
                self.compile_expr(value)?;
                self.compile_expr(obj)?;
                let a = self.interner.intern_folded(name);
                self.emit_at(
                    obj.at,
                    match value.kind {
                        ExprKind::Undefined => Op::ClearField(a),
                        _ => Op::StoreField(a),
                    },
                );
            }
            // The literal `undefined` clears the key, and an unset local under it is not vivified,
            // a fatal error (`probe_undef_into_unset`); not measured under a field or element.
            ExprKind::Index(obj, idx) if value.kind == ExprKind::Undefined => {
                self.check_index_write(obj)?;
                match &obj.kind {
                    ExprKind::Local(name) => {
                        let slot = self.local_slot(name)?;
                        self.emit_at(obj.at, Op::OwnLocal(slot));
                    }
                    _ => self.compile_ensure_array(obj)?,
                }
                self.compile_expr(idx)?;
                self.emit_at(idx.at, Op::ClearIndex);
            }
            ExprKind::Index(obj, idx) => {
                self.check_index_write(obj)?;
                self.compile_expr(value)?;
                self.compile_ensure_array(obj)?;
                self.compile_expr(idx)?;
                self.emit_at(idx.at, Op::StoreIndex);
            }
            _ => return Err(self.err("assignment target must be a variable, field or index")),
        }
        Ok(())
    }

    /// The array of an index write. A local, a field or an element is created when undefined
    /// (`probe_autoviv`); anything else has nowhere to write the new array back to and leaves the
    /// error to `StoreIndex`.
    fn compile_ensure_array(&mut self, obj: &Expr) -> Result<(), CompileError> {
        match &obj.kind {
            ExprKind::Local(name) => {
                let slot = self.local_slot(name)?;
                self.emit_at(obj.at, Op::EnsureArrayLocal(slot));
            }
            ExprKind::Field(inner, name) => {
                self.check_object(inner)?;
                self.compile_expr(inner)?;
                let a = self.interner.intern_folded(name);
                self.emit_at(inner.at, Op::EnsureArrayField(a));
            }
            ExprKind::Index(inner, idx) => {
                self.check_index_write(inner)?;
                self.compile_ensure_array(inner)?;
                self.compile_expr(idx)?;
                self.emit_at(idx.at, Op::EnsureArrayIndex);
            }
            _ => self.compile_expr(obj)?,
        }
        Ok(())
    }

    /// Retail's compiler types the bare globals: `game` is an array and
    /// `self`, `level`, `anim` are objects, so the wrong access on one voids
    /// the whole script before it runs (cod11-gsc-language.md §9).
    fn check_object(&self, obj: &Expr) -> Result<(), CompileError> {
        match &obj.kind {
            ExprKind::GameRef => Err(CompileError {
                at: obj.at,
                msg: "not an object".into(),
            }),
            _ => Ok(()),
        }
    }

    /// A bracket write on `self`, `level` or `anim` fails: on CoD1
    /// `not an array, string, or vector` (`probe_level_bracket`), on CoD2 `not an lvalue`
    /// (`probe_c2k`, `probe_c2m`). A read compiles and fails at run time (cod2-gsc-diff.md 3.4).
    fn check_index_write(&self, obj: &Expr) -> Result<(), CompileError> {
        match &obj.kind {
            ExprKind::SelfRef | ExprKind::LevelRef | ExprKind::AnimRef
                if self.dialect.cod2_family() =>
            {
                Err(self.err("not an lvalue"))
            }
            ExprKind::SelfRef | ExprKind::LevelRef | ExprKind::AnimRef
                if self.dialect == Dialect::Cod1 =>
            {
                Err(self.err("not an array, string, or vector"))
            }
            _ => Ok(()),
        }
    }

    /// The file an unqualified call or `::name` resolves to: this file's
    /// own function, else (CoD2) an included one a builtin does not
    /// shadow. `None` leaves it to the host's builtins.
    fn resolve_name(&self, name: &str, atom: Atom) -> Option<Atom> {
        if self.local_funcs.contains(&atom) {
            return Some(self.file_atom);
        }
        let inc = *self.included.get(&atom)?;
        match self.is_builtin {
            Some(is_builtin) if is_builtin(&name.to_ascii_lowercase()) => None,
            _ => Some(inc),
        }
    }

    fn compile_if(
        &mut self,
        cond: &Expr,
        then: &[Stmt],
        otherwise: Option<&[Stmt]>,
    ) -> Result<(), CompileError> {
        self.compile_cond(cond)?;
        let jf = self.emit_at(cond.at, Op::JumpIfFalse(0));
        self.compile_block(then)?;
        match otherwise {
            Some(else_body) => {
                let j_end = self.emit(Op::Jump(0));
                let else_addr = self.code.len() as u32;
                self.patch(jf, else_addr);
                self.compile_block(else_body)?;
                let end = self.code.len() as u32;
                self.patch(j_end, end);
            }
            None => {
                let end = self.code.len() as u32;
                self.patch(jf, end);
            }
        }
        Ok(())
    }

    fn compile_while(&mut self, cond: &Expr, body: &[Stmt]) -> Result<(), CompileError> {
        let cond_start = self.code.len() as u32;
        self.compile_cond(cond)?;
        let jf = self.emit_at(cond.at, Op::JumpIfFalse(0));
        self.break_stack.push(Vec::new());
        self.continue_stack.push(Vec::new());
        self.compile_block(body)?;
        for idx in self.continue_stack.pop().unwrap() {
            self.patch(idx, cond_start);
        }
        self.emit(Op::Jump(cond_start));
        let epilogue = self.code.len() as u32;
        self.patch(jf, epilogue);
        for idx in self.break_stack.pop().unwrap() {
            self.patch(idx, epilogue);
        }
        Ok(())
    }

    // `continue` targets the condition, not the top of the body.
    fn compile_do_while(&mut self, body: &[Stmt], cond: &Expr) -> Result<(), CompileError> {
        let body_start = self.code.len() as u32;
        self.break_stack.push(Vec::new());
        self.continue_stack.push(Vec::new());
        self.compile_block(body)?;
        let cond_start = self.code.len() as u32;
        for idx in self.continue_stack.pop().unwrap() {
            self.patch(idx, cond_start);
        }
        self.compile_cond(cond)?;
        self.emit_at(cond.at, Op::JumpIfTrue(body_start));
        let epilogue = self.code.len() as u32;
        for idx in self.break_stack.pop().unwrap() {
            self.patch(idx, epilogue);
        }
        Ok(())
    }

    fn compile_for(
        &mut self,
        init: Option<&Stmt>,
        cond: Option<&Expr>,
        step: Option<&Stmt>,
        body: &[Stmt],
    ) -> Result<(), CompileError> {
        if let Some(init) = init {
            self.compile_stmt(init)?;
        }
        let cond_start = self.code.len() as u32;
        let jf = match cond {
            Some(cond) => {
                self.compile_cond(cond)?;
                Some(self.emit_at(cond.at, Op::JumpIfFalse(0)))
            }
            None => None,
        };
        self.break_stack.push(Vec::new());
        self.continue_stack.push(Vec::new());
        self.compile_block(body)?;
        // `continue` targets the step, not the condition: it must still run
        // the step before looping back.
        let step_start = self.code.len() as u32;
        for idx in self.continue_stack.pop().unwrap() {
            self.patch(idx, step_start);
        }
        if let Some(step) = step {
            self.compile_stmt(step)?;
        }
        self.emit(Op::Jump(cond_start));
        let epilogue = self.code.len() as u32;
        if let Some(jf) = jf {
            self.patch(jf, epilogue);
        }
        for idx in self.break_stack.pop().unwrap() {
            self.patch(idx, epilogue);
        }
        Ok(())
    }

    // The subject sits in a hidden local because arms fall through into each
    // other with no `Pop` between them.
    fn compile_switch(
        &mut self,
        subject: &Expr,
        lead: &[Stmt],
        arms: &[SwitchArm],
    ) -> Result<(), CompileError> {
        self.compile_expr(subject)?;
        let key = self.emit_at(subject.at, Op::SwitchKey(0));
        let tmp_name = format!("$switch{}", self.switch_counter);
        self.switch_counter += 1;
        let tmp = self.local_slot(&tmp_name)?;
        self.emit(Op::StoreLocal(tmp));

        let mut case_sites = Vec::with_capacity(arms.len());
        for (i, arm) in arms.iter().enumerate() {
            self.cur_at = arm.at;
            let same = |a: &SwitchArm| match (&a.label, &arm.label) {
                (ArmLabel::Case(a), ArmLabel::Case(b)) => a.kind == b.kind,
                (a, b) => a == b,
            };
            if arms[..i].iter().any(same) {
                return Err(self.err("duplicate case expression"));
            }
            if let ArmLabel::Case(label) = &arm.label {
                // A literal only: `case -1:` and `case 1.5:` are refused
                // (cod11-gsc-object-model.md 9.3.1).
                if !matches!(label.kind, ExprKind::Int(0..) | ExprKind::Str(_)) {
                    return Err(self.err("case expression must be an int or string"));
                }
                self.emit(Op::LoadLocal(tmp));
                self.compile_expr(label)?;
                self.emit(Op::CaseEq);
                case_sites.push(self.emit(Op::JumpIfTrue(0)));
            }
        }
        let chain_end = self.emit(Op::Jump(0));

        self.break_stack.push(Vec::new());
        self.compile_block(lead)?;
        let mut case_sites = case_sites.into_iter();
        let mut default_addr = None;
        // An empty arm emits nothing, so its address is the next body's.
        for arm in arms {
            let addr = self.code.len() as u32;
            match arm.label {
                ArmLabel::Case(_) => {
                    self.patch(case_sites.next().expect("one jump site per case arm"), addr)
                }
                ArmLabel::Default => default_addr = Some(addr),
            }
            self.compile_block(&arm.body)?;
        }
        let epilogue = self.code.len() as u32;
        self.patch(key, epilogue);
        self.patch(chain_end, default_addr.unwrap_or(epilogue));

        for idx in self.break_stack.pop().unwrap() {
            self.patch(idx, epilogue);
        }
        Ok(())
    }

    fn compile_break(&mut self) -> Result<(), CompileError> {
        if self.break_stack.is_empty() {
            return Err(self.err("break outside a loop or switch"));
        }
        let idx = self.emit(Op::Jump(0));
        self.break_stack.last_mut().unwrap().push(idx);
        Ok(())
    }

    fn compile_continue(&mut self) -> Result<(), CompileError> {
        if self.continue_stack.is_empty() {
            return Err(self.err("continue outside a loop"));
        }
        let idx = self.emit(Op::Jump(0));
        self.continue_stack.last_mut().unwrap().push(idx);
        Ok(())
    }

    fn compile_expr(&mut self, e: &Expr) -> Result<(), CompileError> {
        match &e.kind {
            ExprKind::Undefined => self.push_const(Value::Undefined)?,
            ExprKind::Int(n) => self.push_const(Value::Int(*n))?,
            ExprKind::Float(f) => self.push_const(Value::Float(*f))?,
            // `&"..."` keeps its exact spelling as a string does; `%anim` is a bare identifier
            // token, so it folds.
            ExprKind::Str(s) => {
                let a = self.interner.intern_exact(s);
                self.push_const(Value::String(a))?;
            }
            ExprKind::Localized(s) => {
                let a = self.interner.intern_exact(s);
                self.push_const(Value::Localized(a))?;
            }
            ExprKind::Anim(s) => {
                let a = self.interner.intern_folded(s);
                self.push_const(Value::Anim(a))?;
            }
            ExprKind::AnimtreeRef => match self.animtree {
                Some(a) => self.push_const(Value::Anim(a))?,
                None => self.push_const(Value::Undefined)?,
            },
            ExprKind::VectorLit(x, y, z) => {
                let mut from = [self.code.len(); 4];
                for (i, e) in [x, y, z].into_iter().enumerate() {
                    self.compile_expr(e)?;
                    from[i + 1] = self.code.len();
                }
                let part = |i: usize| self.constant(from[i]..from[i + 1]);
                match (part(0), part(1), part(2)) {
                    (Some(a), Some(b), Some(c)) if self.dialect.cod2_family() => {
                        let number = |v: Value, e: &Expr| {
                            v.as_f32().ok_or_else(|| CompileError {
                                at: e.at,
                                msg: format!("type {} is not a float", v.type_name()),
                            })
                        };
                        let v = [number(a, x)?, number(b, y)?, number(c, z)?];
                        self.fold_to(from[0], Value::Vector(v))?;
                    }
                    _ => {
                        self.emit_at(x.at, Op::MakeVector);
                    }
                }
            }
            ExprKind::EmptyArray => {
                self.emit(Op::NewArray);
            }
            ExprKind::Local(name) => {
                let slot = self.local_slot(name)?;
                self.emit(Op::LoadLocal(slot));
            }
            ExprKind::SelfRef => {
                self.emit(Op::LoadSelf);
            }
            ExprKind::LevelRef => {
                self.emit(Op::LoadLevel);
            }
            ExprKind::GameRef => {
                self.emit(Op::LoadGame);
            }
            ExprKind::AnimRef => {
                self.emit(Op::LoadAnim);
            }
            ExprKind::Field(obj, name) => {
                // `.size` is its own opcode on retail and takes any operand.
                if !name.eq_ignore_ascii_case("size") {
                    self.check_object(obj)?;
                }
                self.compile_expr(obj)?;
                let a = self.interner.intern_folded(name);
                self.emit_at(obj.at, Op::LoadField(a));
            }
            ExprKind::Index(obj, idx) => {
                self.compile_expr(obj)?;
                self.compile_expr(idx)?;
                self.emit_at(idx.at, Op::LoadIndex);
            }
            // The bare `::name` form: an empty file means this file, not
            // literally the file named "".
            ExprKind::FuncRef { file, name } => {
                let file_atom = if file.is_empty() {
                    let atom = self.interner.intern_folded(name);
                    // A pointer names a function, never a builtin.
                    if self.local_funcs.contains(&atom) {
                        self.file_atom
                    } else {
                        self.included.get(&atom).copied().unwrap_or(self.file_atom)
                    }
                } else {
                    self.interner.intern_folded(file)
                };
                let name_atom = self.interner.intern_folded(name);
                self.push_const(Value::Function(FuncRef {
                    file: file_atom,
                    name: name_atom,
                }))?;
            }
            ExprKind::Call {
                recv,
                target,
                args,
                threaded,
            } => {
                // The call's instructions sit at its name, a nested call's
                // at its own: where a frame waiting in it points.
                let outer = std::mem::replace(&mut self.cur_at, e.at);
                let r = self.compile_call(recv, target, args, *threaded);
                self.cur_at = outer;
                r?
            }
            ExprKind::Bin(op @ (BinOp::And | BinOp::Or), l, r) => {
                self.compile_logical(*op, l, r, true)?
            }
            ExprKind::Bin(op, l, r) => {
                let left = self.code.len();
                self.compile_expr(l)?;
                let right = self.code.len();
                self.compile_expr(r)?;
                let op = match op {
                    // CoD4's take a vector against a number.
                    BinOp::Div if self.dialect == Dialect::Cod4 => Op::DivVector,
                    BinOp::Mul if self.dialect == Dialect::Cod4 => Op::MulVector,
                    // CoD2's `Scr_EvalDivide` divides two ints as floats.
                    BinOp::Div if self.dialect.cod2_family() => Op::DivFloat,
                    // CoD2's `Scr_EvalMultiply` takes no vector.
                    BinOp::Mul if self.dialect.cod2_family() => Op::MulNumber,
                    _ => bin_op(*op),
                };
                self.emit_binary(e.at, op, left, right)?;
            }
            ExprKind::Not(inner) => {
                self.compile_cond(inner)?;
                self.emit_at(inner.at, Op::Not);
            }
            ExprKind::BitNot(inner) => {
                self.compile_expr(inner)?;
                self.emit_at(inner.at, Op::BitNot);
            }
            ExprKind::Cast(kind, inner) => {
                self.compile_expr(inner)?;
                let op = match kind {
                    Cast::Bool => Op::CastBool,
                    Cast::Int => Op::CastInt,
                    Cast::Float => Op::CastFloat,
                    Cast::String => Op::CastString,
                };
                self.emit_at(inner.at, op);
            }
        }
        Ok(())
    }

    /// An expression whose reader casts it to a bool itself, a jump, `!` or [`Op::CastBool`]: its
    /// `&&` and `||` leave the cast out.
    fn compile_cond(&mut self, e: &Expr) -> Result<(), CompileError> {
        match &e.kind {
            ExprKind::Bin(op @ (BinOp::And | BinOp::Or), l, r) => {
                self.compile_logical(*op, l, r, false)
            }
            _ => self.compile_expr(e),
        }
    }

    /// `left, Dup, JumpIfFalse(end), Pop, right, CastBool, end:`, with `JumpIfTrue` for `||`. A
    /// left side that decides stays as it is; CoD4 casts it too (cod11-gsc-language.md 9.1.2).
    fn compile_logical(
        &mut self,
        op: BinOp,
        l: &Expr,
        r: &Expr,
        cast: bool,
    ) -> Result<(), CompileError> {
        if cast {
            self.compile_expr(l)?;
        } else {
            self.compile_cond(l)?;
        }
        self.emit(Op::Dup);
        let jump = match op {
            BinOp::And => Op::JumpIfFalse(0),
            _ => Op::JumpIfTrue(0),
        };
        let jump = self.emit_at(l.at, jump);
        self.emit(Op::Pop);
        self.compile_cond(r)?;
        let mut end = self.code.len() as u32;
        if cast {
            self.emit_at(r.at, Op::CastBool);
            if self.dialect != Dialect::Cod4 {
                end += 1;
            }
        }
        self.patch(jump, end);
        Ok(())
    }

    fn compile_call(
        &mut self,
        recv: &Option<Box<Expr>>,
        target: &CallTarget,
        args: &[Expr],
        threaded: bool,
    ) -> Result<(), CompileError> {
        // Recognised by name at the call site, whatever they resolve to as a function.
        if let CallTarget::Name(name) = target {
            match name.to_ascii_lowercase().as_str() {
                "waittill" => return self.compile_waittill(recv, args),
                "notify" => return self.compile_notify(recv, args),
                "endon" => return self.compile_endon(recv, args),
                "waittillmatch" => return self.compile_waittillmatch(recv, args),
                // CoD4's statements (docs/research/cod4-gsc.md 1).
                "prof_begin" | "prof_end" if self.dialect == Dialect::Cod4 => {
                    return self.push_const(Value::Undefined);
                }
                _ => {}
            }
        }

        if let Some(r) = recv {
            self.compile_expr(r)?;
        }
        for a in args {
            self.compile_expr(a)?;
        }
        let argc = u8::try_from(args.len()).map_err(|_| self.err("too many arguments"))?;
        let has_recv = recv.is_some();
        match target {
            CallTarget::Name(name) => {
                let atom = self.interner.intern_folded(name);
                if let Some(file) = self.resolve_name(name, atom) {
                    self.emit(Op::Call {
                        func: FuncRef { file, name: atom },
                        argc,
                        has_recv,
                        threaded,
                    });
                } else {
                    self.emit(Op::CallBuiltin {
                        name: atom,
                        argc,
                        has_recv,
                    });
                }
            }
            CallTarget::Path { file, name } => {
                let file_atom = self.interner.intern_folded(file);
                let name_atom = self.interner.intern_folded(name);
                self.emit(Op::Call {
                    func: FuncRef {
                        file: file_atom,
                        name: name_atom,
                    },
                    argc,
                    has_recv,
                    threaded,
                });
            }
            CallTarget::Deref(inner) => {
                self.compile_expr(inner)?;
                self.emit(Op::CallPtr {
                    argc,
                    has_recv,
                    threaded,
                });
            }
        }
        Ok(())
    }

    fn compile_waittill(
        &mut self,
        recv: &Option<Box<Expr>>,
        args: &[Expr],
    ) -> Result<(), CompileError> {
        let Some(r) = recv else {
            return Err(self.err("waittill needs a receiver"));
        };
        self.compile_expr(r)?;
        let Some((name_expr, bind_exprs)) = args.split_first() else {
            return Err(self.err("waittill needs an event name"));
        };
        self.compile_expr(name_expr)?;
        let mut binds = Vec::with_capacity(bind_exprs.len());
        for b in bind_exprs {
            let ExprKind::Local(n) = &b.kind else {
                return Err(self.err("waittill bind target must be a local variable"));
            };
            binds.push(self.local_slot(n)?);
        }
        self.emit(Op::WaitTill {
            binds: binds.into_boxed_slice(),
        });
        self.push_const(Value::Undefined)?;
        Ok(())
    }

    fn compile_waittillmatch(
        &mut self,
        recv: &Option<Box<Expr>>,
        args: &[Expr],
    ) -> Result<(), CompileError> {
        let Some(r) = recv else {
            return Err(self.err("waittillmatch needs a receiver"));
        };
        self.compile_expr(r)?;
        let Some((name_expr, extra)) = args.split_first() else {
            return Err(self.err("waittillmatch needs an event name"));
        };
        self.compile_expr(name_expr)?;
        for a in extra {
            self.compile_expr(a)?;
        }
        let argc = u8::try_from(extra.len()).map_err(|_| self.err("too many match values"))?;
        self.emit(Op::WaitTillMatch { argc });
        self.push_const(Value::Undefined)?;
        Ok(())
    }

    fn compile_notify(
        &mut self,
        recv: &Option<Box<Expr>>,
        args: &[Expr],
    ) -> Result<(), CompileError> {
        let Some(r) = recv else {
            return Err(self.err("notify needs a receiver"));
        };
        self.compile_expr(r)?;
        let Some((name_expr, extra)) = args.split_first() else {
            return Err(self.err("notify needs an event name"));
        };
        self.compile_expr(name_expr)?;
        for a in extra {
            self.compile_expr(a)?;
        }
        let argc = u8::try_from(extra.len()).map_err(|_| self.err("too many notify arguments"))?;
        self.emit_at(r.at, Op::Notify { argc });
        self.push_const(Value::Undefined)?;
        Ok(())
    }

    fn compile_endon(
        &mut self,
        recv: &Option<Box<Expr>>,
        args: &[Expr],
    ) -> Result<(), CompileError> {
        let Some(r) = recv else {
            return Err(self.err("endon needs a receiver"));
        };
        self.compile_expr(r)?;
        let Some(name_expr) = args.first() else {
            return Err(self.err("endon needs an event name"));
        };
        self.compile_expr(name_expr)?;
        self.emit_at(r.at, Op::EndOn);
        self.push_const(Value::Undefined)?;
        Ok(())
    }
}

fn bin_op(op: BinOp) -> Op {
    match op {
        BinOp::Add => Op::Add,
        BinOp::Sub => Op::Sub,
        BinOp::Inc => Op::Inc,
        BinOp::Dec => Op::Dec,
        BinOp::Mul => Op::Mul,
        BinOp::Div => Op::Div,
        BinOp::Mod => Op::Mod,
        BinOp::Eq => Op::Eq,
        BinOp::Ne => Op::Ne,
        BinOp::Lt => Op::Lt,
        BinOp::Gt => Op::Gt,
        BinOp::Le => Op::Le,
        BinOp::Ge => Op::Ge,
        BinOp::BitAnd => Op::BitAnd,
        BinOp::BitOr => Op::BitOr,
        BinOp::BitXor => Op::BitXor,
        BinOp::Shl => Op::Shl,
        BinOp::Shr => Op::Shr,
        BinOp::And | BinOp::Or => unreachable!("short-circuit ops are compiled separately"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atom::Interner;
    use crate::bytecode::Op;

    fn compile(src: &str) -> (Interner, Vec<crate::bytecode::Function>) {
        let ast = crate::parse::parse_file(src).unwrap();
        let mut i = Interner::default();
        let fns = compile_file(&ast, "test/script", &mut i).unwrap();
        // A bad jump target or an uneven stack on one path passes asserts on isolated ops.
        for f in &fns {
            crate::bytecode::stack_depth(f)
                .unwrap_or_else(|e| panic!("stack_depth on {:?}: {e}", i.resolve(f.name)));
        }
        (i, fns)
    }

    /// The `if`'s jump lands past the then-branch's `return`, so the implicit
    /// `ReturnUndef` has to be there.
    #[test]
    fn a_trailing_if_with_no_else_ending_in_return_still_terminates_in_bounds() {
        let (_, f) = compile("m() { if(a) { return 1; } }");
        assert_eq!(f[0].code.last(), Some(&Op::ReturnUndef));
    }

    /// `maps/redsquare.gsc` ships `mg42_target(nTarget, eMG42, nGunner, nTarget)`, and retail
    /// accepts it.
    #[test]
    fn a_duplicate_parameter_name_compiles_and_the_last_one_wins() {
        let (_, f) = compile("m(a, b, a) { x = a; }");
        assert_eq!(f[0].params, 3);
        // `a`'s body reference must load the third parameter's slot (2),
        // the one the second `a` declared, not the first.
        assert!(f[0].code.contains(&Op::LoadLocal(2)));
        // `x` takes the slot after every parameter's: a frame with fewer slots than arguments
        // panics in `make_frame`.
        assert_eq!(f[0].locals, 4);
        assert!(f[0].code.contains(&Op::StoreLocal(3)));
    }

    #[test]
    fn break_outside_a_loop_is_a_compile_error() {
        let ast = crate::parse::parse_file("m() { break; }").unwrap();
        let mut i = Interner::default();
        assert!(compile_file(&ast, "test/script", &mut i).is_err());
    }

    fn compile_cod2_with(
        src: &str,
        includes: &[(&str, &[&str])],
        builtins: Option<&[&str]>,
    ) -> Result<(Interner, Vec<crate::bytecode::Function>), CompileError> {
        let ast = crate::parse::parse_file_dialect(src, Dialect::Cod2)?;
        let include_funcs = |p: &str| {
            includes
                .iter()
                .find(|(path, _)| *path == p)
                .map(|(_, f)| f.iter().map(|n| n.to_string()).collect())
        };
        let is_builtin = |n: &str| builtins.is_some_and(|b| b.contains(&n));
        let opts = CompileOptions {
            dialect: Dialect::Cod2,
            include_funcs: &include_funcs,
            is_builtin: builtins.map(|_| &is_builtin as &dyn Fn(&str) -> bool),
        };
        let mut i = Interner::default();
        let fns = compile_file_with(&ast, "test/script", &mut i, &opts)?;
        for f in &fns {
            crate::bytecode::stack_depth(f).unwrap();
        }
        Ok((i, fns))
    }

    fn compile_cod2(src: &str) -> Result<(Interner, Vec<crate::bytecode::Function>), CompileError> {
        compile_cod2_with(src, &[], None)
    }

    fn cod2_err(src: &str) -> String {
        match compile_cod2(src) {
            Ok(_) => panic!("{src} compiled"),
            Err(e) => e.msg,
        }
    }

    /// A name defined twice in one file is refused at the second
    /// definition's line, by name: retail's wording under CoD2.
    #[test]
    fn a_function_defined_twice_names_itself_and_its_line() {
        let src = "main() {}\nother() {}\n\nMAIN() {}\n";
        let e = compile_cod2(src).map(|_| ()).unwrap_err();
        assert_eq!(e.at.line, 4);
        assert!(
            e.msg.starts_with("function 'MAIN' already defined in '"),
            "{}",
            e.msg
        );
        let ast = crate::parse::parse_file(src).unwrap();
        let e = compile_file(&ast, "test/script", &mut Interner::default()).unwrap_err();
        assert_eq!(
            (e.at.line, e.msg.as_str()),
            (4, "function MAIN is defined twice in test/script")
        );
    }

    /// The file a call to `name` in the first function goes to, or `None`
    /// for a builtin.
    fn call_file(i: &Interner, f: &[crate::bytecode::Function], name: &str) -> Option<String> {
        let want = i.get_folded(name).unwrap();
        f[0].code
            .iter()
            .find_map(|o| match o {
                Op::Call { func, .. } if func.name == want => {
                    Some(i.resolve_folded(func.file).to_string())
                }
                Op::CallBuiltin { name, .. } if *name == want => Some(String::new()),
                _ => None,
            })
            .filter(|s| !s.is_empty())
    }

    const UTIL: (&str, &[&str]) = ("maps/mp/_utility", &["abs", "getcvar"]);

    #[test]
    fn an_include_imports_its_functions_for_unqualified_calls() {
        let (i, f) = compile_cod2_with(
            "#include maps\\mp\\_utility;\nm(a) { x = abs(a); }",
            &[UTIL],
            None,
        )
        .unwrap();
        assert_eq!(
            call_file(&i, &f, "abs").as_deref(),
            Some("maps/mp/_utility")
        );
    }

    /// `probe_c2b`: a builtin beats an included function of its name; a
    /// local function beats both (`probe_c2e`).
    #[test]
    fn a_builtin_beats_an_included_function_and_a_local_beats_a_builtin() {
        let src = "#include maps\\mp\\_utility;\nm() { getcvar(\"x\"); }";
        let (i, f) = compile_cod2_with(src, &[UTIL], Some(&["getcvar"])).unwrap();
        assert_eq!(call_file(&i, &f, "getcvar"), None);
        let (i, f) = compile_cod2_with(
            "m() { getcvar(\"x\"); } getcvar(a) { }",
            &[],
            Some(&["getcvar"]),
        )
        .unwrap();
        assert_eq!(call_file(&i, &f, "getcvar").as_deref(), Some("test/script"));
    }

    /// `probe_c2d`: reported at the `#include` line.
    #[test]
    fn a_local_function_named_like_an_included_one_is_a_compile_error() {
        let e = compile_cod2_with("\n#include maps\\mp\\_utility;\nabs(a) { }", &[UTIL], None)
            .err()
            .unwrap();
        assert_eq!(e.at.line, 2);
        assert_eq!(e.msg, "function 'abs' already defined in 'test/script.gsc'");
    }

    #[test]
    fn including_one_file_twice_is_a_compile_error() {
        let e = compile_cod2_with(
            "#include maps\\mp\\_utility;\n#include maps\\MP\\_utility;\nm() { }",
            &[UTIL],
            None,
        )
        .err()
        .unwrap();
        assert!(e.msg.starts_with("Duplicate #include"), "{}", e.msg);
    }

    #[test]
    fn a_bare_pointer_reaches_an_included_function() {
        let (i, f) = compile_cod2_with(
            "#include maps\\mp\\_utility;\nm() { x = ::abs; }",
            &[UTIL],
            None,
        )
        .unwrap();
        let file = f[0].consts.iter().find_map(|c| match c {
            Value::Function(r) => Some(i.resolve_folded(r.file).to_string()),
            _ => None,
        });
        assert_eq!(file.as_deref(), Some("maps/mp/_utility"));
    }

    #[test]
    fn waittillframeend_is_a_statement_in_cod2_and_a_local_read_in_cod1() {
        let (_, f) = compile_cod2("m() { waittillframeend; }").unwrap();
        assert_eq!(f[0].code, [Op::WaitTillFrameEnd, Op::ReturnUndef]);
        // 1.1 has no such keyword or opcode; vcod reads it as a local, as
        // it always has (retail 1.1d refuses the line as `bad syntax`).
        let (_, f) = compile("m() { waittillframeend; }");
        assert_eq!(f[0].code, [Op::LoadLocal(0), Op::Pop, Op::ReturnUndef]);
    }

    /// cod2-gsc-diff.md 3.4.
    #[test]
    fn cod2_reads_self_and_level_by_index_but_refuses_the_write() {
        assert!(compile_cod2("m() { x = self[1]; y = level[\"k\"]; }").is_ok());
        assert_eq!(cod2_err("m() { level[\"k\"] = \"v\"; }"), "not an lvalue");
        assert_eq!(cod2_err("m() { self[0] = \"w\"; }"), "not an lvalue");
        assert_eq!(cod2_err("m() { self[0][1] = \"w\"; }"), "not an lvalue");
        assert_eq!(cod2_err("m() { game.x = 1; }"), "not an object");
        assert_eq!(cod2_err("m() { game.x[0] = 1; }"), "not an object");
        let ast = crate::parse::parse_file("m() { x = self[1]; }").unwrap();
        assert!(compile_file(&ast, "test/script", &mut Interner::default()).is_ok());
        let ast = crate::parse::parse_file("m() { self[1] = 1; }").unwrap();
        let e = compile_file(&ast, "test/script", &mut Interner::default()).unwrap_err();
        assert_eq!(e.msg, "not an array, string, or vector");
    }

    /// `probe_c2h`, `probe_c2l`, `probe_c2m`.
    #[test]
    fn cod2_refuses_a_local_not_assigned_on_every_path() {
        assert_eq!(
            cod2_err("m(a) { if (a) y = 1; f(y); }"),
            "uninitialised variable 'y'"
        );
        assert_eq!(
            cod2_err("m() { isDefined(x); }"),
            "uninitialised variable 'x'"
        );
        assert!(compile_cod2("m(a) { if (a) y = 1; else y = 2; f(y); }").is_ok());
        // 1.1 reads it as undefined.
        compile("m() { isDefined(x); }");
    }

    /// A `case` label is an int or a string literal; `-1` and `1.5` are
    /// refused, in every dialect (`probe_switch_case_neg`, `probe_switch_case_float`).
    #[test]
    fn a_case_label_is_an_int_or_string_literal() {
        for label in ["-1", "1.5", "a", "\"a\" + \"b\""] {
            let src = format!("m(x) {{ switch (x) {{ case {label}: break; }} }}");
            let ast = crate::parse::parse_file(&src).unwrap();
            let e = compile_file(&ast, "test/script", &mut Interner::default()).unwrap_err();
            assert_eq!(e.msg, "case expression must be an int or string", "{label}");
            assert_eq!(cod2_err(&src), "case expression must be an int or string");
        }
        compile(r#"m(x) { switch (x) { case 0: case "a": break; } }"#);
    }

    /// What the five retail servers load and refuse (cod11-gsc-language.md 9.1.3).
    #[test]
    fn cod2_and_cod4_work_out_two_constants() {
        let compile = |expr: &str, dialect| {
            let src = format!("m(v) {{ v = {expr}; return v; }}");
            let ast = crate::parse::parse_file_dialect(&src, dialect).unwrap();
            let opts = CompileOptions {
                dialect,
                ..Default::default()
            };
            compile_file_with(&ast, "test/script", &mut Interner::default(), &opts)
        };
        let refused = [
            "1 / 0",
            "1.5 / 0",
            "1 % 0",
            "7.5 % 2",
            "\"a\" < \"b\"",
            "\"a\" - \"b\"",
            "1 == \"a\"",
            "&\"A\" == 1",
            "undefined + 1",
            "1 & -1.5",
            "(1, 2, 3) / 0",
            "(1, 0, 0) < (2, 0, 0)",
            "v + (1 / 0)",
            "(1 / 0) && v",
            "(1, \"a\", 2)",
            "(1, 2, undefined)",
        ];
        let loaded = [
            "1 + \"a\"",
            "1 && \"a\"",
            "!\"a\"",
            "v / 0",
            "v + 1 / 2",
            "(1, 2, v) / 0",
            "(v, \"a\", 2)",
            "-5",
            "1 == 1.5",
            "\"a\" == \"b\"",
        ];
        for expr in refused.iter().chain(&loaded) {
            assert!(compile(expr, Dialect::Cod1).is_ok(), "{expr} on 1.1");
            for dialect in [Dialect::Cod2, Dialect::Cod4] {
                let ok = compile(expr, dialect).is_ok();
                assert_eq!(ok, loaded.contains(expr), "{expr} on {dialect:?}");
            }
        }
        for expr in ["-\"a\"", "-v", "-(5)", "-(1, 2, 3)", "- -5"] {
            for dialect in [Dialect::Cod1, Dialect::Cod2, Dialect::Cod4] {
                let src = format!("m(v) {{ v = {expr}; }}");
                let ast = crate::parse::parse_file_dialect(&src, dialect);
                assert!(ast.is_err(), "{expr} on {dialect:?}");
            }
        }
    }

    /// What the five retail servers load and refuse (cod11-gsc-language.md 4.1).
    #[test]
    fn each_compiler_takes_the_forms_its_retail_takes() {
        for (body, cod1, cod2) in [
            ("x = (int)v;", true, false),
            ("x = (float)v;", true, false),
            ("x = (bool)v;", true, false),
            ("x = (string)v;", true, false),
            ("x = (vector)v;", false, false),
            ("x = ( int )v;", false, false),
            ("x = (INT)v;", false, false),
            ("int = 1; x = (int);", false, true),
            ("int = 1; f(int);", false, true),
            ("int = 1; f( int );", true, true),
            ("for (;;waittillframeend) f();", true, true),
            ("for (;;break) f();", false, false),
            ("for (;;continue) f();", false, false),
            ("x = 1; x ~= 1;", false, false),
            ("switch (v) { }", true, true),
            ("switch (v) { f(); }", true, false),
            ("switch (v) { continue; case 1: f(); }", false, false),
        ] {
            let src = format!("m(v) {{ {body} }}");
            for (dialect, loads) in [
                (Dialect::Cod1, cod1),
                (Dialect::Cod2, cod2),
                (Dialect::Cod4, cod2),
            ] {
                let opts = CompileOptions {
                    dialect,
                    ..Default::default()
                };
                let ours = crate::parse::parse_file_dialect(&src, dialect)
                    .and_then(|ast| compile_file_with(&ast, "t", &mut Interner::default(), &opts));
                assert_eq!(ours.is_ok(), loads, "{body} on {dialect:?}");
            }
        }
    }

    /// A repeated `case` label, `default` included, is refused; `1` and
    /// `"1"` are two labels (`probe_switch_dup_int`, `probe_switch_mixed`).
    #[test]
    fn a_repeated_case_label_is_refused() {
        for arms in [
            "case 1: break; case 1: break;",
            "case \"a\": break; case \"a\": break;",
            "default: break; case 1: break; default: break;",
        ] {
            let src = format!("m(x) {{ switch (x) {{ {arms} }} }}");
            let ast = crate::parse::parse_file(&src).unwrap();
            let e = compile_file(&ast, "test/script", &mut Interner::default()).unwrap_err();
            assert_eq!(e.msg, "duplicate case expression", "{arms}");
            assert_eq!(cod2_err(&src), "duplicate case expression");
        }
        compile(r#"m(x) { switch (x) { case 1: case "1": case "A": case "a": default: break; } }"#);
    }

    #[test]
    fn definite_assignment_follows_loops_switches_and_binds() {
        // A loop body may not run; a `while (1)` leaves only by `break`.
        assert!(compile_cod2("m(a) { while (a) y = 1; f(y); }").is_err());
        assert!(compile_cod2("m() { while (1) { y = 1; break; } f(y); }").is_ok());
        assert!(compile_cod2("m() { for (;;) { if (g()) { y = 1; break; } } f(y); }").is_ok());
        assert!(compile_cod2("m() { for (i = 0; i < 3; i++) f(i); f(i); }").is_ok());
        assert!(compile_cod2("m() { do { y = 1; } while (g()); f(y); }").is_ok());
        // Every arm, `default` included, assigns.
        assert!(
            compile_cod2("m(a) { switch (a) { case 1: y = 1; break; default: y = 2; } f(y); }")
                .is_ok()
        );
        assert!(compile_cod2("m(a) { switch (a) { case 1: y = 1; break; } f(y); }").is_err());
        // Code past a `return` reads nothing.
        assert!(compile_cod2("m(a) { if (a) return; else y = 1; f(y); }").is_ok());
        assert!(compile_cod2("m() { self waittill(\"e\", y); f(y); }").is_ok());
        assert!(compile_cod2("m() { x[0] = 1; f(x); }").is_ok());
        assert!(compile_cod2("m() { x++; }").is_err());
    }

    /// `probe_c2a`: the thread's return value never reaches `x`.
    #[test]
    fn cod2_assigns_a_thread_call_s_undefined() {
        let (_, f) = compile_cod2("m() { x = thread g(); } g() { wait 0.05; return 5; }").unwrap();
        assert!(
            f[0].code
                .iter()
                .any(|o| matches!(o, Op::Call { threaded: true, .. }))
        );
        assert!(crate::parse::parse_file("m() { x = thread g(); }").is_err());
    }
}
