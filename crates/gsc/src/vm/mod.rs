//! The `Host` trait, the struct, entity and array model at run time, and the `Vm` around them.
//! `interp` holds the instruction loop, `sched` the threads; both are child modules because they
//! read `Vm`'s private fields.

use std::borrow::Cow;
use std::rc::Rc;

use crate::atom::{Atom, Interner};
use crate::bytecode::Function;
use crate::fxhash::FxHashMap;
use crate::heap::{ArrayKey, Heap};
use crate::value::{ArrayId, EntId, FuncRef, StructId, Value};
use profile::VmProfile;
use sched::Thread;

mod interp;
pub(crate) use interp::{bool_of, fold, string_float, string_int};
pub mod profile;
pub mod sched;

/// A receiver: what a notify, waittill or endon is keyed on. `level` is a struct; `game` is an
/// array and never one.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Target {
    Entity(EntId),
    Struct(StructId),
}

/// An array key with its text rather than an `Atom`, since atoms are per-`Vm`.
#[derive(Clone, Debug)]
enum CarryKey {
    Int(i32),
    Str(String),
}

/// `Scr_GetObjectUsage` (0x80a0c4c): one for the object, one per defined variable, and an array's
/// own usage over its holders.
fn object_usage(heap: &Heap, holders: &crate::fxhash::FxHashMap<u32, u32>, vars: &[Value]) -> f64 {
    let mut memo = crate::fxhash::FxHashMap::default();
    usage_of(heap, holders, vars, &mut memo)
}

/// [`object_usage`] over `vars`, each array's own usage read from `memo`.
fn usage_of(
    heap: &Heap,
    holders: &crate::fxhash::FxHashMap<u32, u32>,
    vars: &[Value],
    memo: &mut crate::fxhash::FxHashMap<u32, f64>,
) -> f64 {
    for v in vars {
        if let Value::Array(a) = v {
            array_usage(heap, holders, *a, memo);
        }
    }
    1.0 + vars
        .iter()
        .filter(|v| !matches!(v, Value::Undefined))
        .map(|v| match v {
            Value::Array(a) => {
                let n = holders.get(&a.0).copied().unwrap_or(1).max(1);
                // An array still open below is a cycle: counted as empty.
                1.0 + memo.get(&a.0).copied().unwrap_or(1.0) / f64::from(n)
            }
            _ => 1.0,
        })
        .sum::<f64>()
}

/// Fills `memo` with the usage of `root`'s elements and of every array
/// under it, each array once however many hold it, deepest first.
fn array_usage(
    heap: &Heap,
    holders: &crate::fxhash::FxHashMap<u32, u32>,
    root: ArrayId,
    memo: &mut crate::fxhash::FxHashMap<u32, f64>,
) {
    let mut open = std::collections::HashSet::<u32, crate::fxhash::FxBuildHasher>::default();
    let mut todo = vec![(root, false)];
    while let Some((a, expanded)) = todo.pop() {
        if memo.contains_key(&a.0) {
            continue;
        }
        let elems: Vec<Value> = heap.array_entries(a).into_iter().map(|(_, v)| v).collect();
        if expanded {
            let u = 1.0
                + elems
                    .iter()
                    .filter(|v| !matches!(v, Value::Undefined))
                    .map(|v| match v {
                        Value::Array(b) => {
                            let n = holders.get(&b.0).copied().unwrap_or(1).max(1);
                            1.0 + memo.get(&b.0).copied().unwrap_or(1.0) / f64::from(n)
                        }
                        _ => 1.0,
                    })
                    .sum::<f64>();
            memo.insert(a.0, u);
            open.remove(&a.0);
        } else if open.insert(a.0) {
            todo.push((a, true));
            for v in elems {
                if let Value::Array(b) = v
                    && !memo.contains_key(&b.0)
                    && !open.contains(&b.0)
                {
                    todo.push((b, false));
                }
            }
        }
    }
}

/// A value lifted out of a `Vm`'s heap: atoms as text, an array or struct as the index of its
/// [`CarryNode`], since interner and heap ids die with the `Vm`.
#[derive(Clone, Debug)]
enum CarryValue {
    /// `Undefined`, `Int`, `Float` and `Vector`: no heap or interner reach.
    Plain(Value),
    Str(String),
    Localized(String),
    Anim(String),
    Function {
        file: String,
        name: String,
    },
    Array(usize),
    Struct(usize),
}

/// One array or struct lifted out, once however many places hold it, so
/// a shared or cyclic graph carries as the same graph.
#[derive(Debug)]
enum CarryNode {
    Array(Vec<(CarryKey, CarryValue)>),
    Struct(Vec<(String, CarryValue)>),
}

/// The `game[]` table that `exitLevel(true)` or `map_restart(true)` hands to the next level
/// (docs/research/cod11-map-cycle.md, section 1). Entity handles become `Undefined`
/// (`# probe_persist_restart`).
#[derive(Default, Debug)]
pub struct GameCarry(ArrayCarry);

/// One client's `pers[]` across the same handover, lifted and rebuilt the
/// same way. Node 0 is the array itself.
#[derive(Default, Debug)]
pub struct ArrayCarry {
    nodes: Vec<CarryNode>,
}

/// `root` and everything it reaches, lifted out of `heap` with every atom
/// resolved through `interner`.
fn lift_array(heap: &Heap, interner: &Interner, root: ArrayId) -> ArrayCarry {
    let mut lift = Lift {
        interner,
        arrays: Default::default(),
        structs: Default::default(),
        todo: Vec::new(),
        count: 0,
    };
    lift.value(Value::Array(root));
    let mut nodes: Vec<Option<CarryNode>> = Vec::new();
    while let Some((n, v)) = lift.todo.pop() {
        let node = match v {
            Value::Array(id) => CarryNode::Array(
                heap.array_entries(id)
                    .into_iter()
                    .map(|(k, v)| {
                        let key = match k {
                            ArrayKey::Int(i) => CarryKey::Int(i),
                            ArrayKey::Str(a) => CarryKey::Str(interner.resolve(a).to_string()),
                        };
                        (key, lift.value(v))
                    })
                    .collect(),
            ),
            Value::Struct(id) => {
                let mut fields: Vec<(String, CarryValue)> = heap
                    .struct_fields(id)
                    .into_iter()
                    .map(|(f, v)| (interner.resolve(f).to_string(), lift.value(v)))
                    .collect();
                // `struct_fields` walks a `HashMap`; sorted so a carry is
                // reproducible run to run.
                fields.sort_by(|a, b| a.0.cmp(&b.0));
                CarryNode::Struct(fields)
            }
            _ => unreachable!("only arrays and structs are queued"),
        };
        if nodes.len() <= n {
            nodes.resize_with(n + 1, || None);
        }
        nodes[n] = Some(node);
    }
    ArrayCarry {
        nodes: nodes
            .into_iter()
            .map(|n| n.expect("every node queued is lifted"))
            .collect(),
    }
}

/// [`lift_array`]'s walk: each array and struct numbered on first sight
/// and queued for its contents.
struct Lift<'a> {
    interner: &'a Interner,
    arrays: crate::fxhash::FxHashMap<u32, usize>,
    structs: crate::fxhash::FxHashMap<u32, usize>,
    todo: Vec<(usize, Value)>,
    count: usize,
}

impl Lift<'_> {
    fn value(&mut self, v: Value) -> CarryValue {
        let interner = self.interner;
        match v {
            Value::Undefined | Value::Int(_) | Value::Float(_) | Value::Vector(_) => {
                CarryValue::Plain(v)
            }
            Value::String(a) => CarryValue::Str(interner.resolve(a).to_string()),
            Value::Localized(a) => CarryValue::Localized(interner.resolve(a).to_string()),
            Value::Anim(a) => CarryValue::Anim(interner.resolve(a).to_string()),
            Value::Function(f) => CarryValue::Function {
                file: interner.resolve(f.file).to_string(),
                name: interner.resolve(f.name).to_string(),
            },
            // The entity table is the level's; a handle into it means nothing
            // to the next one.
            Value::Entity(_) => CarryValue::Plain(Value::Undefined),
            Value::Array(id) => CarryValue::Array(self.node(v, id.0, true)),
            Value::Struct(id) => CarryValue::Struct(self.node(v, id.0, false)),
        }
    }

    fn node(&mut self, v: Value, id: u32, array: bool) -> usize {
        let seen = if array {
            &mut self.arrays
        } else {
            &mut self.structs
        };
        if let Some(&n) = seen.get(&id) {
            return n;
        }
        let n = self.count;
        self.count += 1;
        seen.insert(id, n);
        self.todo.push((n, v));
        n
    }
}

/// `lift_array` undone, into an array `id` this `Vm` already owns: node 0 lands in `id`, every
/// other node once in a new object.
fn plant_array(heap: &mut Heap, interner: &mut Interner, id: ArrayId, carry: &ArrayCarry) {
    let ids: Vec<Value> = carry
        .nodes
        .iter()
        .enumerate()
        .map(|(n, node)| match node {
            CarryNode::Array(_) if n == 0 => Value::Array(id),
            CarryNode::Array(_) => Value::Array(heap.new_array()),
            CarryNode::Struct(_) => Value::Struct(heap.new_struct()),
        })
        .collect();
    for (node, at) in carry.nodes.iter().zip(&ids) {
        match (node, *at) {
            (CarryNode::Array(entries), Value::Array(a)) => {
                for (k, v) in entries {
                    // Array keys intern exact, field names fold (atom.rs).
                    let key = match k {
                        CarryKey::Int(i) => ArrayKey::Int(*i),
                        CarryKey::Str(s) => ArrayKey::Str(interner.intern_exact(s)),
                    };
                    let value = plant_value(interner, v, &ids);
                    heap.share(value);
                    heap.set_index(a, key, value);
                }
            }
            (CarryNode::Struct(fields), Value::Struct(s)) => {
                for (name, v) in fields {
                    let f = interner.intern_folded(name);
                    let value = plant_value(interner, v, &ids);
                    heap.share(value);
                    heap.set_field(s, f, value);
                }
            }
            _ => unreachable!("each node planted as its own kind"),
        }
    }
}

fn plant_value(interner: &mut Interner, v: &CarryValue, ids: &[Value]) -> Value {
    match v {
        CarryValue::Plain(v) => *v,
        CarryValue::Str(s) => Value::String(interner.intern_exact(s)),
        CarryValue::Localized(s) => Value::Localized(interner.intern_exact(s)),
        CarryValue::Anim(s) => Value::Anim(interner.intern_folded(s)),
        CarryValue::Function { file, name } => Value::Function(FuncRef {
            file: interner.intern_folded(file),
            name: interner.intern_folded(name),
        }),
        CarryValue::Array(n) | CarryValue::Struct(n) => ids[*n],
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum ErrorKind {
    /// The host has no such builtin; the thread dies. `BuiltinSet::unknown_calls` lists the
    /// statically visible ones at load time.
    MissingBuiltin(Atom),
    BadType(&'static str),
    /// Per-frame instruction cap (`Vm::budget`).
    Budget,
    /// A call or a thread past `interp::MAX_FRAMES` frames: retail's
    /// `script stack overflow (too many embedded function calls)`.
    StackOverflow,
    /// A `wait` or `waittill` reached inside `call_now`.
    SuspendedInImmediateCall,
    Custom(String),
    /// The host's `G_Error` inside a builtin: the thread dies, the pass
    /// ends there, and the host drops the level.
    GameError(&'static str),
    /// Past `interp::MAX_VARIABLES` or `MAX_STRING_BYTES`: retail's
    /// `exceeded maximum number of script variables`. Ends the thread whose op allocated.
    TooManyVariables,
    /// A pass a cap cut short. Logged, never raised: the thread it names lives on.
    PassCap,
    /// A builtin's panic text, under [`contain_builtin_panics`]: the thread dies; what the builtin
    /// had done stands.
    Panic(String),
}

thread_local! {
    static CONTAIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Turns a builtin's panic on this thread into [`ErrorKind::Panic`] for
/// the thread that called it. Off by default, so a test sees the panic.
pub fn contain_builtin_panics(on: bool) {
    CONTAIN.set(on);
}

/// The host may keep the arguments' strings, so they turn permanent first, unless this builtin only
/// reads their text ([`Host::reads_text_only`]).
pub(crate) fn call_builtin(
    host: &mut dyn Host,
    cx: &mut Cx,
    name: Atom,
    recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    if args.iter().any(|&v| cx.interner.holds_temporary(v)) && !host.reads_text_only(cx, name) {
        for &v in args {
            cx.interner.pin(v);
        }
    }
    let v = if !CONTAIN.get() {
        host.builtin(cx, name, recv, args)
    } else {
        let call = std::panic::AssertUnwindSafe(|| host.builtin(cx, name, recv, args));
        std::panic::catch_unwind(call).unwrap_or_else(|p| {
            let text = p
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| p.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "a non-text panic".into());
            Err(ErrorKind::Panic(text))
        })
    };
    if let Ok(r) = &v {
        cx.heap.reach(*r);
    }
    v
}

impl ErrorKind {
    /// Whether retail below `developer 1` runs on past it: every error but vcod's own, which stand
    /// for retail's terminal ones.
    pub fn recoverable(&self) -> bool {
        matches!(self, ErrorKind::BadType(_) | ErrorKind::Custom(_))
    }
}

/// The text retail prints for the error, where retail has it.
impl std::fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            ErrorKind::BadType(text) | ErrorKind::GameError(text) => text,
            ErrorKind::Custom(text) => text,
            ErrorKind::Budget => "potential infinite loop in script",
            ErrorKind::StackOverflow => "script stack overflow (too many embedded function calls)",
            ErrorKind::TooManyVariables => "exceeded maximum number of script variables",
            ErrorKind::MissingBuiltin(_) => "no such builtin",
            ErrorKind::SuspendedInImmediateCall => "wait or waittill in an immediate call",
            ErrorKind::PassCap => "the frame's pass was cut short",
            ErrorKind::Panic(text) => return write!(f, "builtin panicked: {text}"),
        })
    }
}

/// One live thread for `Vm::thread_usage`, counted as in cod_lnxded 0x80a0d4c; the innermost frame
/// first.
#[derive(Clone, PartialEq, Debug)]
pub struct ThreadUsage {
    pub stack: Vec<UsagePos>,
    pub vars: f32,
    pub endons: f32,
}

/// Where a frame sits, `ip` naming the op it runs next.
#[derive(Clone, Copy)]
struct CodePos {
    func: FuncRef,
    ip: u32,
}

/// A canonical path as the game's console spells it.
pub(crate) fn game_path(path: &str, dialect: crate::Dialect) -> String {
    match dialect {
        crate::Dialect::Cod1 => path.replace('/', "\\"),
        crate::Dialect::Cod2 | crate::Dialect::Cod4 => path.to_string(),
    }
}

/// `(file '%s', line %d)`, the source line (each tab one space, a `\r` kept) and a `*` under the
/// column: cod_lnxded 0x809b89c.
pub fn write_position(
    out: &mut String,
    file: &str,
    at: crate::ast::Pos,
    source: Option<&str>,
    dialect: crate::Dialect,
) {
    let file = game_path(file, dialect);
    out.push_str(&format!("(file '{file}.gsc', line {})\n", at.line));
    let line = (at.line as usize).checked_sub(1);
    let Some(line) = line.and_then(|n| source?.split('\n').nth(n)) else {
        return;
    };
    let col = at.col as usize;
    let col = line.get(..col).map_or(col, |s| s.chars().count());
    out.push_str(&line.replace('\t', " "));
    out.push('\n');
    out.push_str(&" ".repeat(col));
    out.push_str("*\n");
}

/// Where a frame sits. Ordered by install order, then the source position: retail sorts stacks by
/// code address (0x80a2218), and this follows it as far as vcod's compile order matches.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct UsagePos {
    pub order: u32,
    /// The canonical path, `maps/mp/_load`.
    pub file: String,
    pub at: crate::ast::Pos,
    /// What `@ <offset>` prints: vcod's own numbering, every installed function's ops counted in
    /// install order, not retail's bytes.
    pub offset: u32,
}

/// Where installed code sits: each file's place in install order and each
/// function's first op in one running count, for `Vm::thread_usage`.
#[derive(Clone, Default)]
struct CodeLayout {
    files: FxHashMap<Atom, u32>,
    funcs: FxHashMap<FuncRef, u32>,
    len: u32,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ScriptError {
    pub file: Atom,
    pub func: Atom,
    pub at: crate::ast::Pos,
    pub kind: ErrorKind,
}

/// What [`Vm::log_repeating`] dedups on: where, how the thread fared and
/// which kind of error, never its text, which may carry script values.
#[derive(Clone, PartialEq, Eq, Hash)]
struct ErrorKey {
    file: Atom,
    func: Atom,
    line: u32,
    recovered: bool,
    kind: std::mem::Discriminant<ErrorKind>,
}

/// Why `Vm::install` rejected a batch of functions.
#[derive(Clone, PartialEq, Debug)]
pub enum InstallError {
    /// `bytecode::stack_depth`'s abstract stack walk rejected one of the
    /// functions before any of the batch was installed.
    BadStack(String),
    /// Two installed functions share a `FuncRef`.
    Duplicate(FuncRef),
}

impl std::fmt::Display for InstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InstallError::BadStack(msg) => write!(f, "{msg}"),
            InstallError::Duplicate(r) => write!(f, "duplicate function {r:?}"),
        }
    }
}

/// `Host::spawn_returned` is called with the token once the thread ran.
pub(crate) struct QueuedSpawn {
    pub func: FuncRef,
    pub recv: Option<Target>,
    pub args: Vec<Value>,
    pub then: Option<u32>,
}

/// What a `Host` callback may reach: disjoint fields of `Vm`, so a builtin can allocate. Nothing
/// runs under a builtin: a notify queued here is applied when the thread's step ends, a spawn runs
/// when the builtin returns.
pub struct Cx<'a> {
    interner: &'a mut Interner,
    heap: &'a mut Heap,
    level: StructId,
    game: ArrayId,
    notifies: &'a mut Vec<(Target, Atom, Vec<Value>)>,
    spawns: &'a mut Vec<QueuedSpawn>,
}

impl Cx<'_> {
    /// For a string value a builtin returns or stores. Case-preserving; a
    /// name the engine matches case-insensitively wants `intern_folded`.
    pub fn intern_exact(&mut self, s: &str) -> Atom {
        self.interner.intern_exact(s)
    }

    /// For a field name, function name, file path or event name (atom.rs).
    pub fn intern_folded(&mut self, s: &str) -> Atom {
        self.interner.intern_folded(s)
    }

    pub fn resolve(&self, a: Atom) -> &str {
        self.interner.resolve(a)
    }

    /// The folded spelling, for dispatch on a builtin's name; `resolve` returns the text as
    /// written.
    pub fn resolve_folded(&self, a: Atom) -> &str {
        self.interner.resolve_folded(a)
    }

    /// `Scr_GetFloat`'s cast (cod11-gsc-language.md 9.7): an int reads as its value, on CoD1 a
    /// string as the number it spells.
    pub fn as_float(&self, v: Value) -> Option<f32> {
        match v {
            Value::String(s) if self.interner.string_numbers => string_float(self.resolve(s)),
            v => v.as_f32(),
        }
    }

    /// `Scr_GetInt`'s cast: a float truncates toward zero, a string as in [`Self::as_float`].
    pub fn as_int(&self, v: Value) -> Option<i32> {
        match v {
            Value::String(s) if self.interner.string_numbers => string_int(self.resolve(s)),
            v => v.as_i32(),
        }
    }

    /// `Scr_GetString`'s cast (cod11-gsc-language.md 9.7): a number or a vector reads as its text, a
    /// localized string is refused.
    pub fn as_string(&self, v: Value) -> Option<Cow<'_, str>> {
        match v {
            Value::String(s) => Some(self.resolve(s).into()),
            Value::Localized(_) => None,
            v => self.format_number(v).map(Cow::Owned),
        }
    }

    /// `Scr_GetBool`'s cast, a condition's.
    pub fn as_bool(&self, v: Value) -> Result<bool, ErrorKind> {
        bool_of(v, self.interner)
    }

    /// [`Interner::id`]: what a host's per-atom cache is keyed on.
    pub fn interner_id(&self) -> u64 {
        self.interner.id()
    }

    pub fn new_struct(&mut self) -> StructId {
        self.heap.new_struct()
    }

    pub fn new_array(&mut self) -> ArrayId {
        self.heap.new_array()
    }

    pub fn get_field(&self, s: StructId, f: Atom) -> Value {
        let v = self.heap.get_field(s, f);
        self.interner.pin(v);
        v
    }

    pub fn set_field(&mut self, s: StructId, f: Atom, v: Value) {
        self.heap.reach(v);
        self.heap.set_field(s, f, v);
    }

    /// Notes that script was handed `v` ([`Heap::reach`]): an entity the
    /// engine gives an object without handing it over.
    pub fn reach(&mut self, v: Value) {
        self.heap.reach(v);
    }

    /// Gives `s` an undefined `f`: what reading an unset field leaves on retail's object, which
    /// `scriptUsage` counts (1.1d `probe_usage_ents`, `read`).
    pub fn touch_field(&mut self, s: StructId, f: Atom) {
        self.heap.touch_field(s, f);
    }

    /// Drops `f` from `s`: an entity field assigned undefined, which
    /// retail removes (`probe_usage_ents`, `unset`).
    pub fn clear_field(&mut self, s: StructId, f: Atom) {
        self.heap.clear_field(s, f);
    }

    pub fn get_index(&self, a: ArrayId, k: ArrayKey) -> Value {
        let v = self.heap.get_index(a, k);
        self.interner.pin(v);
        v
    }

    pub fn set_index(&mut self, a: ArrayId, k: ArrayKey, v: Value) {
        self.heap.reach(v);
        self.heap.set_index(a, k, v);
    }

    pub fn array_len(&self, a: ArrayId) -> usize {
        self.heap.array_len(a)
    }

    /// An array's keys, the most recently added first, for a builtin that
    /// lists them (CoD4's `getArrayKeys`).
    pub fn array_keys_newest_first(&self, a: ArrayId) -> Vec<ArrayKey> {
        let keys = self.heap.array_keys_newest_first(a);
        for k in &keys {
            if let ArrayKey::Str(a) = *k {
                self.interner.pin(Value::String(a));
            }
        }
        keys
    }

    /// One array's contents for another `Vm`, such as a client's `pers[]` across a level boundary.
    pub fn take_array(&self, a: ArrayId) -> ArrayCarry {
        lift_array(self.heap, self.interner, a)
    }

    /// `take_array` undone, into an array this `Vm` owns; entries under other keys stay.
    pub fn install_array(&mut self, a: ArrayId, carry: &ArrayCarry) {
        plant_array(self.heap, self.interner, a, carry);
    }

    /// The `%g` rendering string concatenation uses. `None` for a value that has none.
    pub fn format_number(&self, v: Value) -> Option<String> {
        crate::value::format_number(v, self.interner)
    }

    pub fn level(&self) -> Target {
        Target::Struct(self.level)
    }

    /// `game`'s array id (array-typed on retail, `# probe_game`).
    pub fn game(&self) -> ArrayId {
        self.game
    }

    pub fn notify(&mut self, target: Target, event: Atom, args: Vec<Value>) {
        self.notifies.push((target, event, args));
    }

    /// Starts a thread once this builtin returns, before the caller's next op: retail's
    /// `Scr_ExecEntThread`. An unknown `func` is an abort recorded against the caller. Only for a
    /// `Cx` from a builtin or `Host::spawn_returned`: any other drops it.
    pub fn spawn(&mut self, func: FuncRef, recv: Option<Target>, args: Vec<Value>) {
        self.spawns.push(QueuedSpawn {
            func,
            recv,
            args,
            then: None,
        });
    }

    /// `spawn`, then `Host::spawn_returned(token)` once the thread suspended or failed to start. A
    /// spawn from that hook goes ahead of the rest of the queue, so a loop of one thread per pass
    /// (`G_RadiusDamage`) runs each pass after the previous thread.
    pub fn spawn_then(
        &mut self,
        func: FuncRef,
        recv: Option<Target>,
        args: Vec<Value>,
        token: u32,
    ) {
        self.spawns.push(QueuedSpawn {
            func,
            recv,
            args,
            then: Some(token),
        });
    }

    /// `Vm::func_ref`, for a builtin naming a script function to `spawn`.
    pub fn func_ref(&mut self, path: &str, name: &str) -> FuncRef {
        FuncRef {
            file: self.interner.intern_folded(path),
            name: self.interner.intern_folded(name),
        }
    }
}

/// Everything CoD-specific the VM can reach.
pub trait Host {
    fn builtin(
        &mut self,
        cx: &mut Cx,
        name: Atom,
        recv: Option<Target>,
        args: &[Value],
    ) -> Result<Value, ErrorKind>;

    /// Reading an unset field yields `Undefined` in gsc, so there is no
    /// error to report.
    fn get_field(&mut self, cx: &mut Cx, ent: EntId, field: Atom) -> Value;

    fn set_field(
        &mut self,
        cx: &mut Cx,
        ent: EntId,
        field: Atom,
        value: Value,
    ) -> Result<(), ErrorKind>;

    /// A script's own `ent.field = value`, which a host may refuse where its
    /// own [`Host::set_field`] calls may not (retail's read-only fields).
    fn store_field(
        &mut self,
        cx: &mut Cx,
        ent: EntId,
        field: Atom,
        value: Value,
    ) -> Result<(), ErrorKind> {
        self.set_field(cx, ent, field, value)
    }

    /// Whether `ent` still names the object it was handed out for. If not, the VM reads `isDefined`
    /// as 0 and raises on a field or method before the host sees it.
    fn is_live(&self, _ent: EntId) -> bool {
        true
    }

    /// [`Host::get_field`] on a live entity, `None` for a dead one: one call, so a host can look
    /// the entity up once.
    fn get_live_field(&mut self, cx: &mut Cx, ent: EntId, field: Atom) -> Option<Value> {
        self.is_live(ent).then(|| self.get_field(cx, ent, field))
    }

    /// The other half of a `Cx::spawn_then`, with its token. A spawn queued
    /// here starts before the builtin's remaining queued threads.
    fn spawn_returned(&mut self, _cx: &mut Cx, _token: u32) {}

    /// Whether builtin `name` keeps no `Atom` of its arguments (a print, a log line). Their
    /// run-time strings then stay temporary, for [`Vm::collect`] to free; any other builtin's turn
    /// permanent.
    fn reads_text_only(&mut self, _cx: &Cx, _name: Atom) -> bool {
        false
    }

    /// Pushes every struct and array value the host holds between frames onto `out`.
    /// [`Vm::collect`] frees what neither the VM nor this names, so a value left out reads as a
    /// slot another allocation took.
    fn roots(&self, out: &mut Vec<Value>);
}

impl From<EntId> for Target {
    fn from(e: EntId) -> Self {
        Target::Entity(e)
    }
}

impl From<StructId> for Target {
    fn from(s: StructId) -> Self {
        Target::Struct(s)
    }
}

/// The installed functions and the interner their atoms index, without run state:
/// [`Vm::from_program`] starts a level that reloads the same scripts without a compile.
#[derive(Clone)]
pub struct Program {
    interner: Interner,
    functions: FxHashMap<FuncRef, Rc<Function>>,
    layout: CodeLayout,
}

impl Program {
    /// An atom below it names something the scripts or their loader spelled, as retail's canonical
    /// strings do (`scriptUsage`'s radiant keys).
    pub fn atom_count(&self) -> u32 {
        self.interner.texts().count() as u32
    }
}

pub struct Vm {
    interner: Interner,
    heap: Heap,
    functions: FxHashMap<FuncRef, Rc<Function>>,
    /// Where installed code sits, for `thread_usage`.
    layout: CodeLayout,
    level: StructId,
    game: ArrayId,
    /// The bare `anim`, a struct like `level` (`probe_anim_dot`, cod11-gsc-language.md "Why: the
    /// compiler types the bare globals").
    anim: StructId,
    /// The game's rules ([`Vm::apply_profile`]).
    rules: VmProfile,
    /// The thread step's last `switch` key, `Undefined` before one
    /// ([`profile::SwitchOther::LastKey`]).
    switch_key: Value,
    /// `.size` on an array or string, interned once here rather than per
    /// `LoadField`: `_load.gsc` reads it inside three loops.
    size_atom: Atom,
    /// Kept in start order so a `run_frame` walk, and a `notify` wake, are
    /// both deterministic.
    threads: Vec<Thread>,
    next_thread: u32,
    /// The order threads were queued in, for the scheduler's last-in,
    /// first-out pick (`Thread::seq`).
    next_seq: u64,
    /// Instructions one step may run before `ErrorKind::Budget`, those of the threads it spawns
    /// included (`pool`). The heaviest stock step, a CoD4 map's load, runs 394,000.
    budget: u32,
    /// What the step running a thread call or a builtin's spawns has left,
    /// for the spawned thread's immediate run to draw on and hand back.
    pool: Option<u32>,
    /// Instructions the outermost steps have run, for a pass's ceiling
    /// (`sched::MAX_PASS_INSTRUCTIONS`).
    spent: u64,
    /// The frames under the running thread on the native stack, outermost first, each waiting on a
    /// thread it spawned: retail keeps one stack for all (`interp::MAX_FRAMES`).
    outer_frames: Vec<CodePos>,
    /// Where the outermost thread now running resumed: its last wait, or its function.
    started: Option<CodePos>,
    /// The scripts' text, for an error's source lines.
    sources: crate::load::LoaderState,
    /// The script clock every `wait` counts from ([`Vm::time`]): the last frame's `level.time`
    /// between frames, a thread's own due time while `run_frame` walks it forward.
    now_ms: i32,
    /// `spawn` calls nested on the native stack; `outer_frames` bounds it.
    spawn_depth: u32,
    /// Every runtime error, in order, up to `MAX_RECORDED_ABORTS`; only without `recover_errors`
    /// did its thread die.
    aborts: Vec<ScriptError>,
    /// How many threads have died in total, including the ones `aborts`
    /// stopped recording, so a truncated list cannot pass for a whole one.
    aborts_seen: u32,
    /// A thread raised [`ErrorKind::GameError`] since the pass began.
    game_error: bool,
    /// Each logged error's place and kind, with its first text, when it was last logged and how
    /// often it came since ([`Vm::log_repeating`]).
    error_log: FxHashMap<ErrorKey, (String, std::time::Instant, u32)>,
    /// Retail below `developer 1`: a failed instruction's results read undefined and the thread
    /// runs on. Off, the thread dies.
    recover_errors: bool,
    /// The frame a frame-counted `wait` counts ([`Vm::set_frame_ms`]).
    frame_ms: i32,
    /// What the last spawned thread returned on its immediate run.
    thread_returned: Option<Value>,
    /// Stamps each `waittill` as it parks, for `newest_waiter_first`.
    next_wait: u64,
    /// Threads a notify ended since the outermost step began, for
    /// `kill_mid_step`'s check.
    killed: Vec<sched::ThreadId>,
    /// Returned frames' locals and operand stacks, emptied, for the next
    /// call to reuse (`interp::Vm::recycle_frame`).
    frame_pool: Vec<(Vec<Value>, Vec<Value>)>,
    /// Who an endon or a `waittill` registered on each (target, event)
    /// ([`sched::NotifyIndex`]).
    notify_index: sched::NotifyIndex,
    /// The threads the scheduler may pick next ([`sched::ReadyIndex`]).
    ready: sched::ReadyIndex,
    /// The threads still due when a pass stopped at a cap, in pick order,
    /// each under its queue stamp: the next pass runs them first.
    deferred: std::collections::VecDeque<(sched::ThreadId, u64)>,
    /// `interp::MAX_VARIABLES` and `interp::MAX_STRING_BYTES`; a test lowers
    /// them.
    max_vars: u64,
    max_string_bytes: usize,
    /// Scratch a string is built in before it is interned.
    text: String,
    /// The level's one warning at half of either ceiling is out.
    leak_warned: bool,
}

impl Default for Vm {
    fn default() -> Self {
        Self::new()
    }
}

impl Vm {
    pub fn new() -> Self {
        Self::from_program(&Program {
            interner: Interner::default(),
            functions: FxHashMap::default(),
            layout: CodeLayout::default(),
        })
    }

    /// A fresh `Vm`, as `new` builds one, with `program` already installed.
    /// The heap, the threads and the clock start empty.
    pub fn from_program(program: &Program) -> Self {
        let mut heap = Heap::new();
        let level = heap.new_struct();
        let game = heap.new_array();
        let anim = heap.new_struct();
        let mut interner = program.interner.clone();
        let size_atom = interner.intern_folded("size");
        Vm {
            interner,
            heap,
            functions: program.functions.clone(),
            layout: program.layout.clone(),
            level,
            game,
            anim,
            rules: VmProfile::COD1,
            switch_key: Value::Undefined,
            size_atom,
            threads: Vec::new(),
            next_thread: 0,
            next_seq: 0,
            budget: 1_000_000,
            pool: None,
            spent: 0,
            outer_frames: Vec::new(),
            started: None,
            sources: Default::default(),
            now_ms: 0,
            spawn_depth: 0,
            aborts: Vec::new(),
            aborts_seen: 0,
            game_error: false,
            error_log: FxHashMap::default(),
            recover_errors: false,
            frame_ms: 50,
            thread_returned: None,
            next_wait: 0,
            killed: Vec::new(),
            frame_pool: Vec::new(),
            notify_index: Default::default(),
            ready: Default::default(),
            deferred: Default::default(),
            max_vars: interp::MAX_VARIABLES,
            max_string_bytes: interp::MAX_STRING_BYTES,
            text: String::new(),
            leak_warned: false,
        }
    }

    /// Whether a runtime error ends its thread (off, retail's `developer 1`)
    /// or the thread runs on past it (on, below `developer 1`).
    pub fn set_recover_errors(&mut self, on: bool) {
        self.recover_errors = on;
    }

    /// The server frame's length under [`VmProfile::frame_waits`], 50 ms by default. Retail counts
    /// `G_RunFrame`s, so a `wait 5` at `sv_fps` 40 is 2.5 s of `level.time`
    /// (cod4-server-frame.md 8). A parked wait keeps the length it was taken at.
    pub fn set_frame_ms(&mut self, ms: i32) {
        self.frame_ms = ms.max(1);
    }

    /// Drops the endons of the calls above `depth` on `thread`, under
    /// [`VmProfile::endons_end_with_call`].
    pub(crate) fn end_call_endons(&mut self, thread: Option<sched::ThreadId>, depth: usize) {
        if !self.rules.endons_end_with_call {
            return;
        }
        if let Some(i) = thread.and_then(|id| self.thread_index(id)) {
            self.threads[i].endons.retain(|e| e.2 <= depth);
        }
    }

    /// What counts against `interp::MAX_VARIABLES`: the heap's variables
    /// and the live threads.
    fn vars(&self) -> u64 {
        self.heap.vars() + self.threads.len() as u64 * interp::THREAD_VARIABLES
    }

    /// Whether the variables or the interned strings are past half of the
    /// level's ceiling, where [`Self::over_ceiling`] takes over.
    #[inline]
    pub(crate) fn near_ceiling(&self) -> bool {
        self.vars() > self.max_vars / 2 || self.interner.memory() > self.max_string_bytes / 2
    }

    /// Whether the level is past its variable or string limit. Half way there it logs the count and
    /// `at`, the op that allocated, once.
    #[cold]
    pub(crate) fn over_ceiling(&mut self, at: impl FnOnce() -> ScriptError) -> bool {
        let (vars, bytes) = (self.vars(), self.interner.memory());
        if vars > self.max_vars || bytes > self.max_string_bytes {
            return true;
        }
        if !self.leak_warned {
            self.leak_warned = true;
            let (max_vars, max_bytes) = (self.max_vars, self.max_string_bytes);
            self.log_repeating(&at(), true, None, |vm, e| {
                format!(
                    "the scripts may leak: they hold {vars} of at most {max_vars} variables \
                     and {bytes} of at most {max_bytes} bytes of strings, the last from {}",
                    vm.place(e)
                )
            });
        }
        false
    }

    /// Frees every struct, array and temporary string neither the VM nor `host` names. Only between
    /// frames: a thread being stepped has its frames off the thread list.
    pub fn collect(&mut self, host: &dyn Host) {
        debug_assert!(self.spawn_depth == 0 && self.pool.is_none());
        let target = |t: &Target| match *t {
            Target::Struct(s) => Value::Struct(s),
            Target::Entity(_) => Value::Undefined,
        };
        let mut roots = vec![
            Value::Struct(self.level),
            Value::Array(self.game),
            Value::Struct(self.anim),
        ];
        roots.extend(self.thread_returned);
        let mut atoms = self.interner.marks();
        for t in &self.threads {
            // The event names a thread waits on or ends on.
            for e in &t.endons {
                atoms[e.1.0 as usize] = true;
            }
            if let sched::ThreadState::WaitingNotify { event, .. } = t.state {
                atoms[event.0 as usize] = true;
            }
            for f in &t.frames {
                roots.extend_from_slice(&f.locals);
                roots.extend_from_slice(&f.stack[..f.sp as usize]);
                roots.extend(f.recv.as_ref().map(target));
            }
            roots.extend(t.endons.iter().map(|e| target(&e.0)));
            if let sched::ThreadState::WaitingNotify {
                target: on,
                matches,
                ..
            } = &t.state
            {
                roots.push(target(on));
                roots.extend_from_slice(matches);
            }
        }
        host.roots(&mut roots);
        self.heap.collect(roots, &mut atoms);
        self.heap.retain_reached(|e| host.is_live(e));
        self.interner.sweep(atoms);
    }

    pub fn set_budget(&mut self, budget: u32) {
        self.budget = budget;
    }

    pub fn thread_count(&self) -> usize {
        self.threads.len()
    }

    /// As `scriptUsage` reports them (cod_lnxded 0x809d2d0): the call stack innermost first, the
    /// locals held and the endons registered.
    pub fn thread_usage(&self) -> Vec<ThreadUsage> {
        let holders = self.array_holders();
        let usage = |vars: &[Value]| object_usage(&self.heap, &holders, vars);
        self.threads
            .iter()
            .map(|t| ThreadUsage {
                stack: t.frames.iter().rev().map(|f| self.usage_pos(f)).collect(),
                // The thread's own one, then each frame's local object
                // (1.1d `probe_usage`: a thread waiting with no locals is 2).
                vars: t
                    .frames
                    .iter()
                    .fold(1.0f32, |sum, f| sum + usage(&f.locals) as f32),
                // The usage of the thread's endon object (0x80a0b50): none
                // without an endon, else one plus one per endon.
                endons: match t.endons.len() {
                    0 => 0.0,
                    n => (n + 1) as f32,
                },
            })
            .collect()
    }

    fn usage_pos(&self, f: &interp::Frame) -> UsagePos {
        let pos = f.pos();
        let base = self.layout.funcs.get(&pos.func);
        let order = self.layout.files.get(&pos.func.file);
        UsagePos {
            order: order.copied().unwrap_or(u32::MAX),
            file: self.interner.resolve(pos.func.file).to_string(),
            at: self.source_pos(pos),
            offset: base.map_or(0, |b| b + pos.ip.saturating_sub(1)),
        }
    }

    /// The op before `pos.ip`, the call or wait a frame sits on; the function itself before its
    /// first op.
    fn source_pos(&self, pos: CodePos) -> crate::ast::Pos {
        let Some(func) = self.functions.get(&pos.func) else {
            return Default::default();
        };
        let at = pos.ip.checked_sub(1).and_then(|i| func.at.get(i as usize));
        at.copied().unwrap_or(func.decl)
    }

    /// Hands the VM the scripts' text, which its errors quote.
    pub fn set_sources(&mut self, sources: crate::load::LoaderState) {
        self.sources = sources;
    }

    /// How many fields, elements and frame locals hold each array: `refCount + 1`, by which
    /// `scriptUsage` divides an array's usage.
    fn array_holders(&self) -> crate::fxhash::FxHashMap<u32, u32> {
        let mut holders = self.heap.array_holders();
        for v in self
            .threads
            .iter()
            .flat_map(|t| &t.frames)
            .flat_map(|f| &f.locals)
        {
            if let Value::Array(a) = v {
                *holders.entry(a.0).or_insert(0) += 1;
            }
        }
        holders
    }

    /// `scriptUsage`'s var usage over `objects`, an entity's struct and the target its notifies go
    /// to (0x809d6ec, 1.1d `probe_usage_ents`): one per object, one per field `named` passes, and
    /// with any `waittill` or `endon` on it two, plus two per event name and one per registration.
    pub fn objects_usage(
        &self,
        objects: impl Iterator<Item = (StructId, Target)>,
        named: impl Fn(Atom) -> bool,
    ) -> f32 {
        let holders = self.array_holders();
        let mut notifies: crate::fxhash::FxHashMap<Target, crate::fxhash::FxHashMap<Atom, u32>> =
            Default::default();
        for t in &self.threads {
            let waits = match &t.state {
                sched::ThreadState::WaitingNotify { target, event, .. } => Some((*target, *event)),
                _ => None,
            };
            for (target, event) in waits.into_iter().chain(t.endons.iter().map(|e| (e.0, e.1))) {
                *notifies
                    .entry(target)
                    .or_default()
                    .entry(event)
                    .or_insert(0) += 1;
            }
        }
        objects.fold(0.0f32, |sum, (s, target)| {
            let fields: Vec<Value> = self
                .heap
                .struct_fields(s)
                .into_iter()
                .filter(|(k, _)| named(*k))
                .map(|(_, v)| v)
                .collect();
            // An undefined field is one a read of it made (`Cx::touch_field`),
            // which `object_usage` skips as it skips an unset local.
            let touched = fields
                .iter()
                .filter(|v| matches!(v, Value::Undefined))
                .count();
            let list = notifies
                .get(&target)
                .map_or(0, |names| 2 + names.values().map(|n| 2 + n).sum::<u32>());
            sum + (object_usage(&self.heap, &holders, &fields) + touched as f64 + f64::from(list))
                as f32
        })
    }

    /// For the `stringUsage` console command; unswept temporary strings included.
    pub fn string_lengths(&self) -> Vec<usize> {
        self.interner.texts().map(str::len).collect()
    }

    /// vcod's: retail keeps no such log. `abort_count` counts past it.
    const MAX_RECORDED_ABORTS: usize = 256;

    /// How often a repeating error's count is logged.
    const REPEAT_LOG: std::time::Duration = std::time::Duration::from_secs(10);

    /// vcod's limit on the places [`Self::log_repeating`] tracks before it starts over.
    const MAX_ERROR_PLACES: usize = 4096;

    /// Logs a runtime error, counts it, and keeps it in `aborts` up to the cap, whether the thread
    /// died of it or ran on (`recovered`). `below` are the thread's frames under the failed one.
    pub(crate) fn record_error(
        &mut self,
        e: ScriptError,
        recovered: bool,
        below: &[interp::Frame],
    ) {
        self.log_repeating(&e, recovered, Some(below), |vm, e| {
            let how = if recovered {
                "script error, thread runs on, in"
            } else {
                "thread aborted in"
            };
            format!("{how} {}", vm.describe(e))
        });
        self.aborts_seen = self.aborts_seen.saturating_add(1);
        if self.aborts.len() < Self::MAX_RECORDED_ABORTS {
            self.aborts.push(e);
        }
    }

    /// Retail's console block for `e` (cod_lnxded 0x809bda4, cod11-gsc-language.md 9.1.1).
    fn error_block(&self, e: &ScriptError, below: &[interp::Frame]) -> String {
        let dialect = self.rules.dialect;
        let position = |out: &mut String, file: Atom, at| {
            let file = self.interner.resolve(file);
            write_position(out, file, at, self.sources.text(file), dialect);
        };
        let mut out = String::from("******* script runtime error *******\n");
        out.push_str(&self.error_text(e));
        out.push_str(": ");
        position(&mut out, e.file, e.at);
        let below = below.iter().map(interp::Frame::pos);
        for pos in self.outer_frames.iter().copied().chain(below).rev() {
            out.push_str("called from:\n");
            position(&mut out, pos.func.file, self.source_pos(pos));
        }
        if let Some(pos) = self.started {
            out.push_str(if dialect.cod2_family() {
                "started from:\n"
            } else {
                "called from:\n"
            });
            position(&mut out, pos.func.file, self.source_pos(pos));
        }
        out.push_str("************************************");
        out.retain(|c| c != '\r');
        out
    }

    /// Logs `text`, and with `below` retail's block, the first time `e`'s place and kind come up,
    /// then their count every [`Self::REPEAT_LOG`]. vcod's: retail prints every error, and only under `developer` or
    /// `logfile` (cod11-gsc-language.md, "Runtime errors below developer 1").
    fn log_repeating(
        &mut self,
        e: &ScriptError,
        recovered: bool,
        below: Option<&[interp::Frame]>,
        text: impl FnOnce(&Self, &ScriptError) -> String,
    ) {
        let now = std::time::Instant::now();
        let key = ErrorKey {
            file: e.file,
            func: e.func,
            line: e.at.line,
            recovered,
            kind: std::mem::discriminant(&e.kind),
        };
        match self.error_log.get_mut(&key) {
            None => {
                let text = text(self, e);
                match below {
                    Some(below) => log::warn!("gsc: {text}\n{}", self.error_block(e, below)),
                    None => log::warn!("gsc: {text}"),
                }
                if self.error_log.len() >= Self::MAX_ERROR_PLACES {
                    self.error_log.clear();
                }
                self.error_log.insert(key, (text, now, 0));
            }
            Some((first, at, n)) => {
                *n += 1;
                if now.duration_since(*at) >= Self::REPEAT_LOG {
                    log::warn!(
                        "gsc: {first} (again {n} times in {} s)",
                        now.duration_since(*at).as_secs()
                    );
                    *at = now;
                    *n = 0;
                }
            }
        }
    }

    /// The first `MAX_RECORDED_ABORTS` errors since this `Vm` was built; `abort_count` tells
    /// whether there were more.
    pub fn aborts(&self) -> &[ScriptError] {
        &self.aborts
    }

    /// How many threads have died of an error in total, `aborts` truncated
    /// or not.
    pub fn abort_count(&self) -> u32 {
        self.aborts_seen
    }

    /// One error as `file::func:line: text`, a missing builtin by its name.
    pub fn describe(&self, e: &ScriptError) -> String {
        format!("{}: {}", self.place(e), self.error_text(e))
    }

    fn error_text(&self, e: &ScriptError) -> String {
        let mut text = match &e.kind {
            ErrorKind::MissingBuiltin(name) => {
                format!("no such builtin {:?}", self.interner.resolve(*name))
            }
            other => other.to_string(),
        };
        // Some of the host's texts end in retail's newline.
        text.truncate(text.trim_end().len());
        text
    }

    /// `file::func:line`.
    fn place(&self, e: &ScriptError) -> String {
        format!(
            "{}::{}:{}",
            self.interner.resolve(e.file),
            self.interner.resolve(e.func),
            e.at.line,
        )
    }

    pub fn interner_mut(&mut self) -> &mut Interner {
        &mut self.interner
    }

    pub fn interner(&self) -> &Interner {
        &self.interner
    }

    /// For the host's own allocations and reads outside the instruction loop. An id the host
    /// mishandles reads `Undefined` or drops the write. A string read here is not pinned
    /// (`Interner::pin`): read one to keep through `Cx`.
    pub fn heap(&self) -> &Heap {
        &self.heap
    }

    /// `level` as a call, notify, waittill or endon target.
    pub fn level(&self) -> Target {
        Target::Struct(self.level)
    }

    /// `level`'s struct, for the host's heap reads between frames.
    pub fn level_id(&self) -> StructId {
        self.level
    }

    /// `game`, an array on retail (`# probe_game`).
    pub fn game_id(&self) -> ArrayId {
        self.game
    }

    /// `game[]` for the next level: a deep copy with every atom as text, an entity handle as
    /// `Undefined`.
    pub fn take_game(&self) -> GameCarry {
        GameCarry(self.take_array(self.game))
    }

    /// One array's contents, for a host carrying something other than
    /// `game[]` across the same boundary (a client's `pers[]`).
    pub fn take_array(&self, a: ArrayId) -> ArrayCarry {
        lift_array(&self.heap, &self.interner, a)
    }

    /// `take_game`'s inverse: the carried table into this `Vm`'s own
    /// `game[]`, before any script runs.
    pub fn install_game(&mut self, carry: &GameCarry) {
        let game = self.game;
        plant_array(&mut self.heap, &mut self.interner, game, &carry.0);
    }

    /// The installed functions and the interner as they stand. Taken before
    /// anything runs, it holds only what the loader put there.
    pub fn program(&self) -> Program {
        Program {
            interner: self.interner.clone(),
            functions: self.functions.clone(),
            layout: self.layout.clone(),
        }
    }

    /// Every installed function, for a loader's cross-file scan and
    /// builtin pre-scan.
    pub fn functions(&self) -> impl Iterator<Item = &Function> {
        self.functions.values().map(Rc::as_ref)
    }

    /// `start_thread` panics on a miss, so ask here first about a name you did not choose.
    pub fn has_function(&self, f: FuncRef) -> bool {
        self.functions.contains_key(&f)
    }

    /// All or nothing. Refuses a function that fails the stack walk (`bytecode::stack_depth`),
    /// which `run_ops` relies on, and a `FuncRef` already installed.
    pub fn install(&mut self, fns: Vec<Function>) -> Result<(), InstallError> {
        let mut prepared = Vec::with_capacity(fns.len());
        for f in &fns {
            prepared
                .push(crate::bytecode::prepare(f, self.size_atom).map_err(InstallError::BadStack)?);
        }
        let mut seen = std::collections::HashSet::new();
        for f in &fns {
            let key = FuncRef {
                file: f.file,
                name: f.name,
            };
            if self.functions.contains_key(&key) || !seen.insert(key) {
                return Err(InstallError::Duplicate(key));
            }
        }
        for (mut f, prepared) in fns.into_iter().zip(prepared) {
            let key = FuncRef {
                file: f.file,
                name: f.name,
            };
            f.prepared = prepared;
            let next = self.layout.files.len() as u32;
            self.layout.files.entry(f.file).or_insert(next);
            self.layout.funcs.insert(key, self.layout.len);
            self.layout.len += f.code.len() as u32;
            self.functions.insert(key, Rc::new(f));
        }
        Ok(())
    }

    /// For a loader that rolls back a partially loaded reference chain.
    pub fn uninstall(&mut self, refs: &[FuncRef]) {
        for r in refs {
            self.functions.remove(r);
        }
    }

    pub fn func_ref(&mut self, path: &str, name: &str) -> FuncRef {
        FuncRef {
            file: self.interner.intern_folded(path),
            name: self.interner.intern_folded(name),
        }
    }

    /// What a host callback reaches, queueing on `notifies` and `spawns`.
    #[inline]
    fn cx<'a>(
        &'a mut self,
        notifies: &'a mut Vec<(Target, Atom, Vec<Value>)>,
        spawns: &'a mut Vec<QueuedSpawn>,
    ) -> Cx<'a> {
        Cx {
            interner: &mut self.interner,
            heap: &mut self.heap,
            level: self.level,
            game: self.game,
            notifies,
            spawns,
        }
    }

    /// Runs `f` with a `Cx`, for a host that builds objects before any thread exists. What it
    /// notifies or spawns is discarded.
    pub fn with_cx<R>(&mut self, f: impl FnOnce(&mut Cx) -> R) -> R {
        let mut notifies = Vec::new();
        let mut spawns = Vec::new();
        let out = f(&mut self.cx(&mut notifies, &mut spawns));
        debug_assert!(notifies.is_empty(), "load-time code must not notify");
        debug_assert!(
            spawns.is_empty(),
            "Cx::spawn is only honoured from a builtin"
        );
        out
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::interp::{DEAD_ENTITY, DEAD_OBJECT};
    use super::profile::VmProfile;
    use super::*;
    use crate::value::{EntId, Value};
    use std::collections::HashMap;

    #[derive(Default)]
    pub(crate) struct TestHost {
        pub calls: Vec<(String, Vec<Value>)>,
        pub fields: HashMap<(u32, String), Value>,
        /// Handles `is_live` refuses.
        pub dead: Vec<EntId>,
    }

    impl TestHost {
        /// Whether the script reached the builtin `name`.
        pub(crate) fn called(&self, name: &str) -> bool {
            self.calls.iter().any(|(n, _)| n == name)
        }

        /// What the script passed to `mark`, a string as its text.
        pub(crate) fn marks(&self, vm: &Vm) -> Vec<String> {
            self.calls
                .iter()
                .filter(|(n, _)| n == "mark")
                .map(|(_, a)| match a[0] {
                    Value::String(s) => vm.interner().resolve(s).to_string(),
                    ref v => format!("{v:?}"),
                })
                .collect()
        }
    }

    impl Host for TestHost {
        fn builtin(
            &mut self,
            cx: &mut Cx,
            name: Atom,
            _recv: Option<Target>,
            args: &[Value],
        ) -> Result<Value, ErrorKind> {
            // `IPrintLn(...)` must reach the "iprintln" arm below.
            let n = cx.resolve_folded(name).to_string();
            self.calls.push((n.clone(), args.to_vec()));
            match n.as_str() {
                "double" => match args[0] {
                    Value::Int(i) => Ok(Value::Int(i * 2)),
                    _ => Err(ErrorKind::BadType("double wants an int")),
                },
                "isdefined" => Ok(Value::Int((args[0] != Value::Undefined) as i32)),
                "spawnstruct" => Ok(Value::Struct(cx.new_struct())),
                "boom" => panic!("boom"),
                "fatal" => Err(ErrorKind::GameError("fatal")),
                _ => Ok(Value::Undefined),
            }
        }

        fn get_field(&mut self, cx: &mut Cx, e: EntId, f: Atom) -> Value {
            let k = (e.0, cx.resolve(f).to_string());
            self.fields.get(&k).copied().unwrap_or(Value::Undefined)
        }

        fn is_live(&self, e: EntId) -> bool {
            !self.dead.contains(&e)
        }

        fn set_field(&mut self, cx: &mut Cx, e: EntId, f: Atom, v: Value) -> Result<(), ErrorKind> {
            self.fields.insert((e.0, cx.resolve(f).to_string()), v);
            Ok(())
        }

        fn roots(&self, out: &mut Vec<Value>) {
            out.extend(self.fields.values());
        }
    }

    /// `src` compiled and installed as `test/script` under `p`'s rules.
    pub(crate) fn vm_from(src: &str, p: &VmProfile) -> Vm {
        let ast = crate::parse::parse_file_dialect(src, p.dialect).unwrap();
        let mut vm = Vm::new();
        vm.apply_profile(p);
        let opts = crate::compile::CompileOptions {
            dialect: p.dialect,
            ..Default::default()
        };
        let fns = crate::compile::compile_file_with(&ast, "test/script", vm.interner_mut(), &opts)
            .unwrap();
        vm.install(fns).unwrap();
        vm
    }

    /// `main(args)` through `call_now`, on no receiver.
    pub(crate) fn call(
        vm: &mut Vm,
        host: &mut dyn Host,
        args: Vec<Value>,
    ) -> Result<Value, ScriptError> {
        let main = vm.func_ref("test/script", "main");
        vm.call_now(host, main, None, args)
    }

    /// Compiles one file, then runs `main` to completion.
    fn run(src: &str) -> (Value, TestHost) {
        let mut host = TestHost::default();
        let v = call(&mut vm_from(src, &VmProfile::COD1), &mut host, vec![]).unwrap();
        (v, host)
    }

    fn run_err(src: &str) -> ScriptError {
        let mut vm = vm_from(src, &VmProfile::COD1);
        call(&mut vm, &mut TestHost::default(), vec![]).expect_err("expected a runtime error")
    }

    /// The limits are lowered here so each case stays small.
    #[test]
    fn a_leaking_script_ends_at_the_variable_ceiling() {
        for src in [
            "main() { for (i = 0; ; i++) a[i] = i; }",
            "main() { a[0] = 1; for (;;) { b = a; b[1] = 2; } }",
            "main() { for (;;) thread f(); } f() { wait 1; }",
            "main() { for (i = 0; ; i++) s = \"x\" + i; }",
        ] {
            for recover in [false, true] {
                let mut vm = vm_from(src, &VmProfile::COD1);
                vm.set_recover_errors(recover);
                vm.max_vars = vm.heap.vars() + 5_000;
                vm.max_string_bytes = vm.interner.memory() + 50_000;
                let e = call(&mut vm, &mut TestHost::default(), vec![]).unwrap_err();
                assert_eq!(e.kind, ErrorKind::TooManyVariables, "{src}");
                assert!(vm.vars() < vm.max_vars + 10);
                assert!(vm.interner.memory() < vm.max_string_bytes + 500);
                let warned: Vec<_> = vm.error_log.values().map(|(text, ..)| text).collect();
                assert_eq!(warned.len(), 1, "{warned:?}");
                assert!(warned[0].contains("may leak"), "{warned:?}");
                assert!(warned[0].contains("from test/script::main:1"), "{warned:?}");
            }
        }
    }

    /// Runs `src`'s `main` as a thread on entity 1 over `frames` 50 ms
    /// frames, every frame free of errors; with `sweep`, a sweep after each.
    fn run_frames(src: &str, frames: i32, sweep: bool) -> (TestHost, Vm) {
        let mut host = TestHost::default();
        let vm = run_frames_on(&mut host, src, frames, sweep);
        (host, vm)
    }

    /// [`run_frames`] on a host of the test's own.
    fn run_frames_on(host: &mut dyn Host, src: &str, frames: i32, sweep: bool) -> Vm {
        let mut vm = vm_from(src, &VmProfile::COD1);
        let main = vm.func_ref("test/script", "main");
        let me = Some(Target::Entity(EntId(1, 0)));
        vm.start_thread(host, main, me, vec![]);
        for frame in 1..=frames {
            let errors = vm.run_frame(host, frame * 50);
            assert!(errors.is_empty(), "frame {frame}: {errors:?}");
            if sweep {
                vm.collect(host);
            }
        }
        vm
    }

    fn level_value(vm: &Vm, name: &str) -> Value {
        let f = vm.interner().get_folded(name).unwrap();
        vm.heap().get_field(vm.level_id(), f)
    }

    /// Through a helper that copies at the write, as stock `add_to_array` does.
    #[test]
    fn arrays_a_thread_drops_are_freed_and_the_heap_stays_flat() {
        let src = "main() { for (;;) { for (i = 0; i < 100; i++) { \
             a = []; a[0] = i; a = add(a, i); level.last = a; } wait 0.05; } } \
             add(arr, v) { arr[arr.size] = v; return arr; }";
        let (_, vm) = run_frames(src, 1000, false);
        let (arrays, _) = vm.heap().objects();
        assert!(arrays < 40_000, "{arrays} array slots for 300,000 arrays");
        let Value::Array(a) = level_value(&vm, "last") else {
            panic!("level.last is not an array");
        };
        let got: Vec<_> = vm.heap().array_entries(a);
        let want: Vec<_> = (0..2).map(|i| (ArrayKey::Int(i), Value::Int(99))).collect();
        assert_eq!(got, want);
    }

    #[test]
    fn a_sweep_between_frames_keeps_what_a_script_can_still_reach() {
        let src = r#"main() {
             a = []; a[0] = 1; b = a;
             level.f = []; level.f[0] = 1;
             c = []; c[1] = 5;
             self.list = []; self.list[0] = 7;
             s = spawnstruct();
             thread waiter(s);
             thread guarded();
             thread parked();
             wait 0.05;
             for (i = 0; i < 10; i++) { x = []; x[0] = i; y = spawnstruct(); y notify("die"); }
             b[1] = 2;
             g = level.f; g[1] = 2; g[2] = 3;
             c[0] = c;
             arg = []; arg[0] = 3;
             wait 0.05;
             s notify("go", arg);
             wait 0.3;
             level.copies = a.size * 10 + b.size;
             level.field = level.f.size * 10 + g.size;
             level.self = isdefined(c[0][0]) * 10 + c[0][1];
             level.ent = self.list[0];
           }
           waiter(s) { s waittill("go", got); level.got = got[0]; }
           guarded() {
             level.k = spawnstruct(); level.k endon("die"); level.k = undefined;
             wait 0.2; level.alive = 1;
           }
           parked() { level.p = spawnstruct(); thread unset(); level.p waittill("die"); level.woke = 1; }
           unset() { wait 0.01; level.p = undefined; }"#;
        let (_, vm) = run_frames(src, 20, true);
        let want = [
            ("copies", 12),
            ("field", 13),
            ("self", 5),
            ("ent", 7),
            ("got", 3),
            ("alive", 1),
        ];
        for (name, v) in want {
            assert_eq!(level_value(&vm, name), Value::Int(v), "level.{name}");
        }
        assert_eq!(vm.thread_count(), 1, "the parked thread still waits");
        // The garbage went: what is left is a handful of objects.
        assert!(vm.heap().vars() < 40, "{} vars", vm.heap().vars());
    }

    #[test]
    fn strings_a_thread_drops_are_freed_and_the_interner_stays_flat() {
        let src = "main() { level.n = 0; for (;;) { for (i = 0; i < 100; i++) { \
             s = \"line \" + level.n + \" of a log that never rotates\"; level.n++; } \
             level.last = s; wait 0.05; } }";
        let (_, vm) = run_frames(src, 1000, false);
        let bytes = vm.interner().bytes();
        assert!(
            bytes < 2 << 20,
            "{bytes} bytes of strings for 100,000 lines"
        );
        let Value::String(last) = level_value(&vm, "last") else {
            panic!("level.last is not a string");
        };
        assert_eq!(
            vm.interner().resolve(last),
            "line 99999 of a log that never rotates"
        );
    }

    /// Keeps `keep(s)`'s atom in a Rust field, as a server's attach table
    /// does, and only reads `log(s)`'s text.
    #[derive(Default)]
    struct KeepHost {
        kept: Vec<Atom>,
        logged: usize,
    }

    impl Host for KeepHost {
        fn builtin(
            &mut self,
            cx: &mut Cx,
            name: Atom,
            _: Option<Target>,
            args: &[Value],
        ) -> Result<Value, ErrorKind> {
            match (cx.resolve_folded(name), args.first()) {
                ("keep", Some(&Value::String(a))) => self.kept.push(a),
                ("log", Some(&Value::String(a))) => self.logged += cx.resolve(a).len(),
                ("spawnstruct", _) => return Ok(Value::Struct(cx.new_struct())),
                _ => {}
            }
            Ok(Value::Undefined)
        }

        fn get_field(&mut self, _: &mut Cx, _: EntId, _: Atom) -> Value {
            Value::Undefined
        }

        fn set_field(&mut self, _: &mut Cx, _: EntId, _: Atom, _: Value) -> Result<(), ErrorKind> {
            Ok(())
        }

        fn reads_text_only(&mut self, cx: &Cx, name: Atom) -> bool {
            cx.resolve_folded(name) == "log"
        }

        fn roots(&self, _: &mut Vec<Value>) {}
    }

    #[test]
    fn a_sweep_frees_no_string_the_host_or_a_script_can_still_name() {
        let src = r#"main() {
             keep("kept " + 1);
             level.a["k" + 7] = 70;
             level.s = spawnstruct(); level.s.name = "name " + 2;
             thread waiter(); thread ender();
             for (n = 0; n < 200; n++) {
               for (i = 0; i < 20; i++) log("garbage " + n + " " + i);
               wait 0.05;
             }
             level notify("ev" + 5);
             level notify("stop" + 1);
             wait 0.05;
             level.key = level.a["k" + (3 + 4)];
             level.field = level.s.name == "name " + (1 + 1);
           }
           waiter() { level waittill("ev" + 5); level.woke = 1; }
           ender() { level endon("stop" + 1); level.ended = 0; wait 100; level.ended = 1; }"#;
        let mut host = KeepHost::default();
        let vm = run_frames_on(&mut host, src, 205, true);
        assert_eq!(level_value(&vm, "key"), Value::Int(70));
        assert_eq!(level_value(&vm, "field"), Value::Int(1));
        assert_eq!(level_value(&vm, "woke"), Value::Int(1));
        assert_eq!(level_value(&vm, "ended"), Value::Int(0));
        assert_eq!(vm.thread_count(), 0, "the ender's endon ended it");
        assert_eq!(host.kept.len(), 1);
        assert_eq!(vm.interner().resolve(host.kept[0]), "kept 1");
        assert!(host.logged > 40_000);
        let garbage = vm
            .interner()
            .texts()
            .filter(|t| t.starts_with("garbage"))
            .count();
        assert!(garbage <= 20, "{garbage} garbage strings left");
    }

    #[test]
    fn a_doubling_string_stops_at_the_length_cap() {
        for recover in [false, true] {
            let src = r#"main() { s = "x"; for (;;) s = s + s; }"#;
            let mut vm = vm_from(src, &VmProfile::COD1);
            vm.set_recover_errors(recover);
            let e = call(&mut vm, &mut TestHost::default(), vec![]).unwrap_err();
            let want = if recover {
                ErrorKind::Budget
            } else {
                ErrorKind::BadType("string too long")
            };
            assert_eq!(e.kind, want);
            let texts = || vm.interner().texts();
            assert!(texts().all(|t| t.len() <= interp::MAX_STRING_LEN));
            assert!(texts().map(str::len).sum::<usize>() < 64 * 1024);
        }
    }

    /// Expressions and statements the retail probes `semantics_ab` replays
    /// leave out.
    #[test]
    fn what_no_probe_prints() {
        for (body, want) in [
            ("return (int)3.9;", Value::Int(3)),
            ("return (float)3;", Value::Float(3.0)),
            ("return (int)\"\u{b}7\";", Value::Int(7)),
            ("return (int)\"\u{b}-7\";", Value::Int(-7)),
            ("return (float)\"\u{b}2.5\";", Value::Float(2.5)),
            ("return !\"\u{b}7\";", Value::Int(0)),
            ("return !\"0.5\";", Value::Int(1)),
            ("return 5 == \"5\";", Value::Int(1)),
            ("return \"5\" != 5;", Value::Int(0)),
            ("return undefined == undefined;", Value::Int(1)),
            ("return 5 + \" PROBE\" == \"5 PROBE\";", Value::Int(1)),
            ("n = 7; n -= 1; n *= 2; n--; return n;", Value::Int(11)),
            ("s = level; s.a = 1; return s.size;", Value::Int(1)),
            ("return \"J\u{f6}rg\".size;", Value::Int(4)),
            ("return \"J\u{f6}rg\"[1] == \"\u{f6}\";", Value::Int(1)),
            (
                "n = 0; for (i = 0; i < 4; i++) { if (i == 1) continue; n += i; } return n;",
                Value::Int(5),
            ),
            (
                "switch (\"a\") { case \"a\": case \"b\": return 1; default: return 2; }",
                Value::Int(1),
            ),
            (
                "r = \"\"; switch (9) { default: r += \"d\"; case \"z\": r += \"z\"; break; }
                 return r == \"dz\";",
                Value::Int(1),
            ),
            (
                "v = (1, 2, 3) + (10, 20, 30); return (v[2], v[0], v[1] * 2);",
                Value::Vector([33.0, 11.0, 44.0]),
            ),
            ("return 2 * (1, 2, 3);", Value::Vector([2.0, 4.0, 6.0])),
        ] {
            assert_eq!(run(&format!("main() {{ {body} }}")).0, want, "{body}");
        }
    }

    /// The texts are cod_lnxded's (0x0809f5a0, 0x0809fd44, 0x080a2f28).
    #[test]
    fn a_vector_refuses_every_other_index_and_a_receiver_must_be_an_object() {
        for (body, text) in [
            ("v[3]", "vector index 3 out of range"),
            ("v[\"x\"]", "string is not a vector index"),
            ("v.size", "size cannot be applied to vector"),
        ] {
            let e = run_err(&format!("main() {{ v = (1, 2, 3); return {body}; }}"));
            assert_eq!(e.kind.to_string(), text, "{body}");
        }
        let e = run_err("main() { v = (1, 2, 3); v[0] = 5; }");
        let text = "vector components cannot be individually changed";
        assert_eq!(e.kind.to_string(), text);
        let e = run_err("main() { x = undefined; x notify(\"go\"); }");
        assert_eq!(e.kind.to_string(), "undefined is not an object");
    }

    /// `f32` rounds 16777217 to 16777216.
    #[test]
    fn two_ints_order_as_ints_past_f32_precision() {
        let (v, _) = run("main() {
            a = 16777217; b = 16777216; r = 0;
            if (a > b) r += 1;
            if (!(a <= b)) r += 2;
            if (b < a) r += 4;
            if (!(b >= a)) r += 8;
            if (a > 16777216) r += 16;
            for (i = 16777216; i < 16777217; i++) r += 32;
            x = a > b; y = b < a;
            if (a > 16777216.0) r += 512;
            return r + (x + y) * 64;
        }");
        assert_eq!(v, Value::Int(191));
    }

    /// The game differences are live (cod11-gsc-language.md 9.1.2).
    #[test]
    fn a_logical_op_skips_or_casts_its_right_side() {
        let (_, host) = run("main() { x = 0 && double(1); }");
        assert!(!host.called("double"));
        for (profile, game, left, string) in [
            (VmProfile::COD1, "1.1", 5, Some(1)),
            (VmProfile::COD1_15, "1.5", 5, Some(1)),
            (VmProfile::COD1_UO, "UO", 5, Some(1)),
            (VmProfile::COD2, "CoD2", 5, None),
            (VmProfile::COD4, "CoD4", 1, None),
        ] {
            for (expr, want) in [
                ("1 && 5", Some(1)),
                ("0 || 0.5", Some(1)),
                ("1 && 0.0", Some(0)),
                ("1 && (5 || 0)", Some(1)),
                ("5 || 0", Some(left)),
                ("(5 || 0) || 0", Some(left)),
                ("0 || \"7\"", string),
            ] {
                let src = format!("main() {{ return {expr}; }}");
                let mut vm = vm_from(&src, &profile);
                let got = call(&mut vm, &mut TestHost::default(), vec![]).ok();
                assert_eq!(got, want.map(Value::Int), "{expr} on {game}");
            }
        }
    }

    /// 1.5b reads a bracket on a struct as undefined, where the others fail
    /// (`probe_level_bracket_read`).
    #[test]
    fn a_bracket_read_on_a_struct_is_undefined_on_1_5() {
        let src = "main() { level.k = 1; return level[\"k\"]; }";
        let mut vm = vm_from(src, &VmProfile::COD1_15);
        let v = call(&mut vm, &mut TestHost::default(), vec![]).unwrap();
        assert_eq!(v, Value::Undefined);
    }

    #[test]
    fn assigning_to_an_index_of_an_undefined_entity_field_auto_vivifies_an_array() {
        let src = "main() { self.foo[0] = 5; return self.foo[0]; }";
        let mut vm = vm_from(src, &VmProfile::COD1);
        let main = vm.func_ref("test/script", "main");
        let me = Some(Target::Entity(EntId(1, 0)));
        let v = vm.call_now(&mut TestHost::default(), main, me, vec![]);
        assert_eq!(v.unwrap(), Value::Int(5));
    }

    /// tests/fixtures/semantics/retail-captures.txt, `# probe_stale_*`.
    #[test]
    fn a_dead_handle_refuses_fields_and_methods_but_still_compares() {
        let stale = EntId(1, 0);
        let reused = EntId(1, 1);
        let run_on = |src: &str, args: Vec<Value>| {
            let mut host = TestHost {
                dead: vec![stale],
                ..TestHost::default()
            };
            let r = call(&mut vm_from(src, &VmProfile::COD1), &mut host, args);
            (r.map_err(|e| e.kind), host)
        };
        let dead = |src| run_on(src, vec![Value::Entity(stale)]).0;
        assert_eq!(dead("main(e) { return e.x; }"), Err(DEAD_OBJECT));
        assert_eq!(dead("main(e) { e.x = 1; }"), Err(DEAD_OBJECT));
        assert_eq!(dead("main(e) { e.x[0] = 1; }"), Err(DEAD_OBJECT));
        let (r, host) = run_on("main(e) { e double(1); }", vec![Value::Entity(stale)]);
        assert_eq!(r, Err(DEAD_ENTITY));
        assert!(host.calls.is_empty(), "the builtin ran on a dead receiver");
        // An argument reaches the host untouched: answering `isDefined` on
        // it is the host's job, and this one reads any value as defined.
        assert_eq!(dead("main(e) { return isdefined(e); }"), Ok(Value::Int(1)));

        let cmp = |a, b| run_on("main(a, b) { return a == b; }", vec![a, b]).0;
        let (s, r) = (Value::Entity(stale), Value::Entity(reused));
        assert_eq!(cmp(s, s), Ok(Value::Int(1)));
        assert_eq!(cmp(s, r), Ok(Value::Int(0)));
    }

    #[test]
    fn a_script_call_returns_its_value_and_recursion_works() {
        let (v, _) = run(
            "main() { return fact(5); } fact(n) { if(n <= 1) return 1; return n * fact(n - 1); }",
        );
        assert_eq!(v, Value::Int(120));
    }

    #[test]
    fn a_bad_type_names_the_line_it_failed_on() {
        let e = run_err("main() {\n  x = 1;\n  double(\"no\");\n}");
        assert_eq!(e.at.line, 3);
    }

    #[test]
    fn suspending_inside_call_now_is_an_error_not_a_hang() {
        let e = run_err("main() { wait 1; }");
        assert_eq!(e.kind, ErrorKind::SuspendedInImmediateCall);
    }

    #[test]
    fn install_rejects_a_function_that_fails_the_stack_walk() {
        let mut vm = Vm::new();
        let file = vm.interner_mut().intern_folded("test/bad");
        let name = vm.interner_mut().intern_folded("main");
        let bad = crate::bytecode::Function {
            file,
            name,
            params: 0,
            locals: 0,
            code: vec![crate::bytecode::Op::Pop, crate::bytecode::Op::ReturnUndef],
            prepared: Default::default(),
            consts: Vec::new(),
            decl: Default::default(),
            at: vec![Default::default(); 2],
        };
        assert!(vm.install(vec![bad]).is_err());
    }

    #[test]
    fn install_rejects_a_duplicate_func_ref_and_installs_neither() {
        let mut vm = Vm::new();
        let file = vm.interner_mut().intern_folded("test/dup");
        let f = |vm: &mut Vm, name: &str| crate::bytecode::Function {
            file,
            name: vm.interner_mut().intern_folded(name),
            params: 0,
            locals: 0,
            code: vec![crate::bytecode::Op::ReturnUndef],
            prepared: Default::default(),
            consts: Vec::new(),
            decl: Default::default(),
            at: vec![Default::default()],
        };
        let first = f(&mut vm, "main");
        vm.install(vec![first]).unwrap();

        let other = f(&mut vm, "other");
        let dup = f(&mut vm, "main");
        let err = vm.install(vec![other, dup]).unwrap_err();
        assert!(matches!(err, InstallError::Duplicate(_)));
        assert_eq!(vm.functions().count(), 1);
    }

    /// docs/research/cod11-map-cycle.md, section 1. The two `Vm`s share no interner and no heap.
    #[test]
    fn game_carries_its_contents_into_a_fresh_vm_and_drops_entity_handles() {
        let mut a = Vm::new();
        let game = a.game_id();
        a.with_cx(|cx| {
            let k_num = ArrayKey::Str(cx.intern_exact("num"));
            let k_str = ArrayKey::Str(cx.intern_exact("str"));
            let k_ent = ArrayKey::Str(cx.intern_exact("ent"));
            let k_nest = ArrayKey::Str(cx.intern_exact("nest"));
            let s = Value::String(cx.intern_exact("kept"));
            cx.set_index(game, k_num, Value::Int(7));
            cx.set_index(game, k_str, s);
            cx.set_index(game, k_ent, Value::Entity(EntId(3, 0)));
            let inner = cx.new_array();
            let inner_key = ArrayKey::Str(cx.intern_exact("c"));
            cx.set_index(inner, inner_key, Value::Float(0.5));
            cx.set_index(game, k_nest, Value::Array(inner));
        });
        let carry = a.take_game();
        drop(a);

        let mut b = Vm::new();
        b.install_game(&carry);
        let game = b.game_id();
        b.with_cx(|cx| {
            let k = |cx: &mut Cx, s: &str| ArrayKey::Str(cx.intern_exact(s));
            let key = k(cx, "num");
            assert_eq!(cx.get_index(game, key), Value::Int(7));
            let key = k(cx, "str");
            let Value::String(text) = cx.get_index(game, key) else {
                panic!("game[\"str\"] is not a string");
            };
            assert_eq!(cx.resolve(text), "kept");
            let key = k(cx, "ent");
            assert_eq!(cx.get_index(game, key), Value::Undefined);
            let key = k(cx, "nest");
            let Value::Array(inner) = cx.get_index(game, key) else {
                panic!("game[\"nest\"] is not an array");
            };
            let key = k(cx, "c");
            assert_eq!(cx.get_index(inner, key), Value::Float(0.5));
        });
    }

    #[test]
    fn a_shared_and_cyclic_struct_carries_as_one_struct() {
        let mut a = Vm::new();
        let game = a.game_id();
        a.with_cx(|cx| {
            let s = cx.new_struct();
            let (fa, fb) = (cx.intern_folded("a"), cx.intern_folded("b"));
            cx.set_field(s, fa, Value::Struct(s));
            cx.set_field(s, fb, Value::Struct(s));
            let key = ArrayKey::Str(cx.intern_exact("s"));
            cx.set_index(game, key, Value::Struct(s));
        });
        let carry = a.take_game();
        let mut b = Vm::new();
        b.install_game(&carry);
        let game = b.game_id();
        b.with_cx(|cx| {
            let key = ArrayKey::Str(cx.intern_exact("s"));
            let s = cx.get_index(game, key);
            let (fa, fb) = (cx.intern_folded("a"), cx.intern_folded("b"));
            let Value::Struct(id) = s else {
                panic!("game[\"s\"] is {s:?}");
            };
            assert_eq!(cx.get_field(id, fa), s);
            assert_eq!(cx.get_field(id, fb), s);
        });
    }

    /// 2^40 paths, 41 arrays.
    #[test]
    fn a_doubled_deep_array_carries_in_linear_time_and_whole() {
        let mut a = Vm::new();
        let game = a.game_id();
        a.with_cx(|cx| {
            let mut inner = cx.new_array();
            cx.set_index(inner, ArrayKey::Int(0), Value::Int(7));
            for _ in 0..40 {
                let outer = cx.new_array();
                cx.set_index(outer, ArrayKey::Int(0), Value::Array(inner));
                cx.set_index(outer, ArrayKey::Int(1), Value::Array(inner));
                inner = outer;
            }
            cx.set_index(game, ArrayKey::Int(0), Value::Array(inner));
        });
        let carry = a.take_game();
        assert_eq!(carry.0.nodes.len(), 42);
        let mut b = Vm::new();
        b.install_game(&carry);
        let mut at = b.game_id();
        for k in std::iter::once(0).chain([1; 40]) {
            let Value::Array(next) = b.heap().get_index(at, ArrayKey::Int(k)) else {
                panic!("the chain ends early");
            };
            at = next;
        }
        assert_eq!(b.heap().get_index(at, ArrayKey::Int(0)), Value::Int(7));
    }

    /// Retail's arrays are values, so `a[0][0]` is undefined.
    #[test]
    fn an_array_stored_into_itself_stores_its_old_value() {
        let (v, _) = run("main() { a = []; a[0] = a; return isdefined(a[0][0]); }");
        assert_eq!(v, Value::Int(0));
        let (v, _) = run("main() { a = []; a[0] = a; return a[0].size; }");
        assert_eq!(v, Value::Int(0));
        let (v, _) = run("main() { a = []; a[0] = []; a[0][0] = a; \
             return isdefined(a[0][0][0]) * 10 + isdefined(a[0][0][0][0]); }");
        assert_eq!(v, Value::Int(10));
        let (v, _) = run(r#"main() { game["g"] = game; return isdefined(game["g"]["g"]); }"#);
        assert_eq!(v, Value::Int(0));
    }

    #[test]
    fn script_usage_walks_each_array_once() {
        let mut heap = Heap::new();
        let a = heap.new_array();
        heap.set_index(a, ArrayKey::Int(0), Value::Array(a));
        let holders = heap.array_holders();
        assert!(object_usage(&heap, &holders, &[Value::Array(a)]).is_finite());

        let mut heap = Heap::new();
        let mut inner = heap.new_array();
        for _ in 0..40 {
            let outer = heap.new_array();
            heap.set_index(outer, ArrayKey::Int(0), Value::Array(inner));
            heap.set_index(outer, ArrayKey::Int(1), Value::Array(inner));
            inner = outer;
        }
        let holders = heap.array_holders();
        let u = object_usage(&heap, &holders, &[Value::Array(inner)]);
        // Each level: 1 for the object, two elements of 1 + half the level
        // below; the empty bottom array is 1.
        let mut want = 1.0f64;
        for _ in 0..40 {
            want = 1.0 + 2.0 * (1.0 + want / 2.0);
        }
        assert_eq!(u, 1.0 + 1.0 + want);
    }
}
