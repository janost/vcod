//! The instruction loop over `bytecode::Op` (docs/research/cod4-server-frame.md 9.7;
//! `tests/bench.rs` measures it).
//!
//! `run_ops` runs the top frame over `Prepared::fast` (the fused runs) with its ip, stack depth and
//! budget in locals; a call or return leaves it for `step_ops` to change the frame stack (`Exit`).
//! Arguments are read in place off the caller's stack.

use std::rc::Rc;

use crate::atom::{Atom, Interner};
use crate::bytecode::{Function, Op};
use crate::heap::ArrayKey;
use crate::value::{FuncRef, Value, format_number};

use super::profile::{EqPairs, INDEX_MAX, NumberEq, SwitchOther, VmProfile};
use super::sched::ThreadId;
use super::{CodePos, ErrorKind, Host, QueuedSpawn, ScriptError, Target, Vm};

#[derive(Debug)]
pub(crate) struct Frame {
    /// The installed function the frame runs, resolved once.
    pub func_rc: Rc<Function>,
    pub ip: u32,
    pub locals: Vec<Value>,
    /// The first `sp` values are the operand stack, the rest stale ones of a returned frame's run.
    pub stack: Vec<Value>,
    pub sp: u32,
    pub recv: Option<Target>,
    /// Test-only: the stack length the call on top of this frame must return to. On the frame,
    /// because the call can suspend and resume in a later step.
    #[cfg(test)]
    stack_effect_check: Option<i32>,
}

impl Function {
    /// `kind` at the op `at`.
    fn error_at(&self, at: usize, kind: ErrorKind) -> ScriptError {
        ScriptError {
            file: self.file,
            func: self.name,
            at: self.at[at],
            kind,
        }
    }
}

impl Frame {
    /// `kind` at the op this frame last ran.
    pub(crate) fn error(&self, kind: ErrorKind) -> ScriptError {
        self.func_rc
            .error_at(self.ip.saturating_sub(1) as usize, kind)
    }

    pub(super) fn pos(&self) -> CodePos {
        let func = FuncRef {
            file: self.func_rc.file,
            name: self.func_rc.name,
        };
        CodePos { func, ip: self.ip }
    }

    /// Pushes onto the operand stack from outside the op loop: a call's
    /// value landing on its caller.
    pub(crate) fn push(&mut self, v: Value) {
        let sp = self.sp as usize;
        if sp < self.stack.len() {
            self.stack[sp] = v;
        } else {
            self.stack.push(v);
        }
        self.sp += 1;
    }
}

/// How [`Vm::run_ops`] left its frame.
enum Exit {
    /// A call's new frame, for the frame stack's top.
    Call(Frame),
    /// The frame returned this.
    Return(Value),
    Step(Step),
    /// The op at the frame's `ip - 1` failed.
    Err(ErrorKind),
    /// It failed at another frame's place. Boxed: the op loop pays for a large variant.
    ErrAt(Box<ScriptError>),
}

/// What a builtin queued through `Cx::spawn`, run when it returns; a field hook may queue nothing.
#[derive(Default)]
struct Spawns {
    pending: Vec<QueuedSpawn>,
    field: Vec<QueuedSpawn>,
}

/// What one step of the interpreter can produce. Interpreter-internal, same
/// as `Frame`.
pub(crate) enum Step {
    Running,
    Returned(Value),
    Suspend(Suspend),
}

pub(crate) enum Suspend {
    Wait {
        seconds: f32,
    },
    /// `waittillframeend`.
    FrameEnd,
    WaitTill {
        target: Target,
        event: Atom,
        binds: Box<[u16]>,
        /// What the notify's first arguments must equal (`waittillmatch`);
        /// empty for `waittill`.
        matches: Box<[Value]>,
    },
}

/// The first `wait` retail refuses as too long (`cod_lnxded` 0x80d7fe4): a
/// longer one would overrun the 24-bit script clock.
const MAX_WAIT_SECONDS: f32 = 16777.0;

/// The most returned frames' buffers [`Vm::recycle_frame`] keeps.
const FRAME_POOL_MAX: usize = 64;

/// The most frames in flight, those of every thread waiting on a spawn's immediate run included.
/// Retail's CoD2 VM keeps one 32-entry frame stack for all and refuses a call once 31 are in use
/// (cod2-gsc-diff.md 3.7); stock scripts reach 12.
pub(crate) const MAX_FRAMES: usize = 31;

/// The key `v` is to an array whose lowest int key is `min`; `None` is [`bad_array_key`]'s.
fn array_key(v: Value, min: i32) -> Option<ArrayKey> {
    match v {
        Value::String(a) => Some(ArrayKey::Str(a)),
        // Two ranges, so a key from 0 up costs one compare.
        Value::Int(i) if (0..=INDEX_MAX).contains(&i) || (min..0).contains(&i) => {
            Some(ArrayKey::Int(i))
        }
        _ => None,
    }
}

/// Retail's `==` tolerance: the float nearest 1e-6 (1.1d `.rodata`
/// 0x80d7b88, cod11-gsc-object-model.md 9.3.1).
const EQ_TOLERANCE: f32 = 1e-6;

/// `|a - b| < 1e-6` as retail tests two floats. [`NumberEq::Kept`] rounds the difference to 80
/// bits, as 1.1d's `fsubs` leaves it: only within half an 80-bit ulp (2^-84) of the tolerance does
/// that change the answer, a tie rounding up to it.
fn floats_equal(rule: NumberEq, a: f32, b: f32) -> bool {
    match rule {
        NumberEq::Stored => (a - b).abs() < EQ_TOLERANCE,
        NumberEq::Kept => {
            // TwoSum: `s + e` is the exact difference.
            let (x, y) = (f64::from(a), -f64::from(b));
            let s = x + y;
            let bv = s - x;
            let e = (x - (s - bv)) + (y - bv);
            let (s, e) = if s < 0.0 { (-s, -e) } else { (s, e) };
            let t = f64::from(EQ_TOLERANCE);
            // Off the tolerance, `s` sits a whole f64 ulp (2^-72) from it,
            // more than `e` and 2^-84 together can move it.
            if s != t {
                return s < t;
            }
            e < -(2f64.powi(-84))
        }
    }
}

/// Two numbers, not both ints, whose difference is NaN: a NaN operand or
/// two like infinities. Never equal; `!=` reads them per `VmProfile::nan_ne`.
fn nan_difference(a: Value, b: Value) -> bool {
    match (a, b) {
        (Value::Int(_), Value::Int(_)) => false,
        _ => matches!((a.as_f32(), b.as_f32()), (Some(x), Some(y)) if (x - y).is_nan()),
    }
}

/// What retail says of a pair an operator does not take, whichever the
/// operator (cod_lnxded 0x080a4230, 0x080a6987).
#[cold]
fn unmatching(a: Value, b: Value) -> ErrorKind {
    ErrorKind::Custom(format!(
        "pair has unmatching types '{}' and '{}'",
        a.type_name(),
        b.type_name()
    ))
}

#[cold]
fn is_not(name: &str, what: &str) -> ErrorKind {
    ErrorKind::Custom(format!("{name} is not {what}"))
}

#[cold]
fn index_out_of_range(of: &str, i: i32) -> ErrorKind {
    ErrorKind::Custom(format!("{of} index {i} out of range"))
}

#[cold]
fn bad_array_key(v: Value) -> ErrorKind {
    match v {
        Value::Int(i) => index_out_of_range("array", i),
        _ => is_not(v.type_name(), "an array index"),
    }
}

#[cold]
fn no_cast(v: Value, to: &str) -> ErrorKind {
    ErrorKind::Custom(format!("cannot cast {} to {to}", v.type_name()))
}

/// An index write on something else than an array (cod_lnxded 0x0809fd44).
#[cold]
fn not_writable(v: Value) -> ErrorKind {
    match v {
        Value::String(_) => ErrorKind::BadType("string characters cannot be individually changed"),
        Value::Vector(_) => ErrorKind::BadType("vector components cannot be individually changed"),
        _ => is_not(v.object_name(), "an array"),
    }
}

const DIVIDE_BY_0: ErrorKind = ErrorKind::BadType("divide by 0");
const EVENT_WAITTILL: ErrorKind =
    ErrorKind::BadType("first parameter of waittill must evaluate to a string");
const EVENT_NOTIFY: ErrorKind =
    ErrorKind::BadType("first parameter of notify must evaluate to a string");
// `endof` is 1.1's own spelling.
const EVENT_ENDON: ErrorKind =
    ErrorKind::BadType("first parameter of endof must evaluate to a string");

/// `a == b`: a number beside a float compares within [`floats_equal`]'s tolerance, and
/// [`EqPairs`] names the pairs of two types that are no error.
pub(crate) fn values_equal(
    interner: &Interner,
    rules: &VmProfile,
    a: Value,
    b: Value,
) -> Result<bool, ErrorKind> {
    use Value::{Array, Entity, Float, Function, Int, String, Struct, Vector};
    match (a, b) {
        (Int(x), Int(y)) => Ok(x == y),
        (Int(_) | Float(_), Int(_) | Float(_)) => Ok(floats_equal(
            rules.number_eq,
            a.as_f32().expect("a number"),
            b.as_f32().expect("a number"),
        )),
        // Atoms, so this is case-sensitive: `"ABC" == "abc"` is false.
        (String(x), String(y)) => Ok(x == y),
        (Function(_), Function(_)) if rules.eq_pairs == EqPairs::Text => Err(unmatching(a, b)),
        (Array(_), _) | (_, Array(_)) if rules.eq_pairs == EqPairs::OneType => {
            Err(unmatching(a, b))
        }
        (Entity(_) | Struct(_) | Array(_), Entity(_) | Struct(_) | Array(_)) => Ok(a == b),
        // `"5" == 5` holds, `"5.0" == 5` does not.
        (String(s), v @ (Int(_) | Float(_) | Vector(_)))
        | (v @ (Int(_) | Float(_) | Vector(_)), String(s))
            if rules.eq_pairs == EqPairs::Text =>
        {
            Ok(format_number(v, interner).is_some_and(|text| interner.resolve(s) == text))
        }
        (Vector(v), n @ (Int(_) | Float(_))) | (n @ (Int(_) | Float(_)), Vector(v))
            if rules.eq_pairs == EqPairs::Spread =>
        {
            Ok(n.as_f32().is_some_and(|n| v == [n; 3]))
        }
        _ if std::mem::discriminant(&a) == std::mem::discriminant(&b) => Ok(a == b),
        _ => Err(unmatching(a, b)),
    }
}

/// Two ints stay ints, any other numeric pair compares as floats: retail's `cmp`/`setl` and
/// `fcomps` (CoDMP.exe 1.1 0x478b98..0x478cd8, cod2_lnxded 0x807dd52).
#[derive(Clone, Copy)]
enum NumPair {
    Int(i32, i32),
    Float(f32, f32),
}

fn num_pair(a: Value, b: Value) -> Option<NumPair> {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => Some(NumPair::Int(x, y)),
        _ => Some(NumPair::Float(a.as_f32()?, b.as_f32()?)),
    }
}

/// `x op y` on a [`NumPair`].
macro_rules! pair_cmp {
    ($p:expr, $cmp:tt) => {
        match $p {
            NumPair::Int(x, y) => x $cmp y,
            NumPair::Float(x, y) => x $cmp y,
        }
    };
}

/// `a op b` for one of the four ordering comparisons. Retail has no
/// ordering outside numbers: `"a" < "b"` is fatal there (`# probe_cmp_order`).
macro_rules! numeric_cmp {
    ($a:expr, $b:expr, $cmp:tt) => {
        match num_pair($a, $b) {
            Some(p) => Ok(Value::Int(pair_cmp!(p, $cmp) as i32)),
            None => Err(unmatching($a, $b)),
        }
    };
}

/// vcod's limit; stock scripts build at most 138 bytes. The interner keeps every string for the
/// level, so `s = s + s` would reach gigabytes in about 30 turns.
pub(crate) const MAX_STRING_LEN: usize = 8192;

/// vcod's limit on a level's script variables ([`crate::heap::Heap::vars`] plus
/// [`THREAD_VARIABLES`] a live thread), unswept garbage included, for retail's fixed pool. The
/// fullest stock level reached 278,913 (cod2-gsc-diff.md 3.7).
pub(crate) const MAX_VARIABLES: u64 = 8_000_000;

/// A live thread's frame, locals and place in the scheduler take some 600 bytes, eight small
/// variables' worth.
pub(crate) const THREAD_VARIABLES: u64 = 8;

/// The same limit on the interned strings' memory ([`Interner::memory`]), unswept ones included.
pub(crate) const MAX_STRING_BYTES: usize = 256 << 20;

/// `lhs` and `rhs` joined, or a script error past [`MAX_STRING_LEN`].
fn concat(lhs: &str, rhs: &str) -> Result<String, ErrorKind> {
    if lhs.len() + rhs.len() > MAX_STRING_LEN {
        return Err(ErrorKind::BadType("string too long"));
    }
    Ok(format!("{lhs}{rhs}"))
}

/// `s` interned as a temporary string, unless the interner already holds
/// `max_bytes`.
fn intern_within(interner: &mut Interner, max_bytes: usize, s: &str) -> Result<Value, ErrorKind> {
    if interner.memory() + s.len() > max_bytes && interner.lookup_exact(s).is_none() {
        return Err(ErrorKind::TooManyVariables);
    }
    Ok(Value::String(interner.intern_temp(s)))
}

/// `a + b`; a concatenation past `max_bytes` of interned text fails.
fn eval_add(
    interner: &mut Interner,
    max_bytes: usize,
    a: Value,
    b: Value,
) -> Result<Value, ErrorKind> {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => Ok(Value::Int(x.wrapping_add(y))),
        (Value::Vector(x), Value::Vector(y)) => {
            Ok(Value::Vector([x[0] + y[0], x[1] + y[1], x[2] + y[2]]))
        }
        // `probe_concat`; by exact text, not folded, so a built display string keeps its case.
        (Value::String(x), other) => {
            let rhs = format_number(other, interner).ok_or_else(|| unmatching(a, b))?;
            let s = concat(interner.resolve(x), &rhs)?;
            intern_within(interner, max_bytes, &s)
        }
        (other, Value::String(y)) => {
            let lhs = format_number(other, interner).ok_or_else(|| unmatching(a, b))?;
            let s = concat(&lhs, interner.resolve(y))?;
            intern_within(interner, max_bytes, &s)
        }
        (a, b) => match (a.as_f32(), b.as_f32()) {
            (Some(x), Some(y)) => Ok(Value::Float(x + y)),
            _ => Err(unmatching(a, b)),
        },
    }
}

fn eval_sub(a: Value, b: Value) -> Result<Value, ErrorKind> {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => Ok(Value::Int(x.wrapping_sub(y))),
        (Value::Vector(x), Value::Vector(y)) => {
            Ok(Value::Vector([x[0] - y[0], x[1] - y[1], x[2] - y[2]]))
        }
        (a, b) => match (a.as_f32(), b.as_f32()) {
            (Some(x), Some(y)) => Ok(Value::Float(x - y)),
            _ => Err(unmatching(a, b)),
        },
    }
}

fn eval_mul(a: Value, b: Value) -> Result<Value, ErrorKind> {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => Ok(Value::Int(x.wrapping_mul(y))),
        (Value::Vector(v), s) | (s, Value::Vector(v)) => {
            let f = s.as_f32().ok_or_else(|| unmatching(a, b))?;
            Ok(Value::Vector([v[0] * f, v[1] * f, v[2] * f]))
        }
        (a, b) => match (a.as_f32(), b.as_f32()) {
            (Some(x), Some(y)) => Ok(Value::Float(x * y)),
            _ => Err(unmatching(a, b)),
        },
    }
}

/// CoD2's `*`, which takes no vector.
fn eval_mul_number(a: Value, b: Value) -> Result<Value, ErrorKind> {
    match (a, b) {
        (Value::Vector(_), _) | (_, Value::Vector(_)) => Err(unmatching(a, b)),
        _ => eval_mul(a, b),
    }
}

/// CoD4's `*` and `/`: a vector on either side casts the other side up to one, per component, a
/// zero divisor component an error; numbers as CoD2's.
fn eval_vector_op(a: Value, b: Value, div: bool) -> Result<Value, ErrorKind> {
    let as_vec = |v: Value| match v {
        Value::Vector(v) => Some(v),
        n => n.as_f32().map(|f| [f; 3]),
    };
    if matches!(a, Value::Vector(_)) || matches!(b, Value::Vector(_)) {
        let (Some(x), Some(y)) = (as_vec(a), as_vec(b)) else {
            return Err(unmatching(a, b));
        };
        if div {
            if y.contains(&0.0) {
                return Err(DIVIDE_BY_0);
            }
            return Ok(Value::Vector([x[0] / y[0], x[1] / y[1], x[2] / y[2]]));
        }
        return Ok(Value::Vector([x[0] * y[0], x[1] * y[1], x[2] * y[2]]));
    }
    if div {
        div_as_floats(a, b)
    } else {
        eval_mul(a, b)
    }
}

/// `/` on CoD2 and CoD4, where two ints divide as floats.
fn div_as_floats(a: Value, b: Value) -> Result<Value, ErrorKind> {
    let (a, b) = match (a, b) {
        (Value::Int(x), Value::Int(y)) => (Value::Float(x as f32), Value::Float(y as f32)),
        ab => ab,
    };
    eval_div(a, b)
}

fn eval_div(a: Value, b: Value) -> Result<Value, ErrorKind> {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => {
            if y == 0 {
                return Err(DIVIDE_BY_0);
            }
            Ok(Value::Int(x.wrapping_div(y)))
        }
        (a, b) => match (a.as_f32(), b.as_f32()) {
            (Some(_), Some(0.0)) => Err(DIVIDE_BY_0),
            (Some(x), Some(y)) => Ok(Value::Float(x / y)),
            _ => Err(unmatching(a, b)),
        },
    }
}

fn eval_mod(a: Value, b: Value) -> Result<Value, ErrorKind> {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => {
            if y == 0 {
                return Err(DIVIDE_BY_0);
            }
            Ok(Value::Int(x.wrapping_rem(y)))
        }
        _ => Err(unmatching(a, b)),
    }
}

/// The operators ints alone take. A shift's count wraps as x86's does.
fn int_op(a: Value, b: Value, f: impl Fn(i32, i32) -> i32) -> Result<Value, ErrorKind> {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => Ok(Value::Int(f(x, y))),
        _ => Err(unmatching(a, b)),
    }
}

/// `a op b` as CoD2's and CoD4's compilers work it out on two constants
/// (cod11-gsc-language.md 9.1.3); `op` is one they fold.
pub(crate) fn fold(
    interner: &mut Interner,
    rules: &VmProfile,
    op: Op,
    a: Value,
    b: Value,
) -> Result<Value, ErrorKind> {
    match op {
        Op::Add => eval_add(interner, usize::MAX, a, b),
        Op::Sub => eval_sub(a, b),
        Op::MulNumber => eval_mul_number(a, b),
        Op::MulVector => eval_vector_op(a, b, false),
        Op::DivVector => eval_vector_op(a, b, true),
        Op::DivFloat => div_as_floats(a, b),
        Op::Mod => eval_mod(a, b),
        Op::BitAnd => int_op(a, b, |x, y| x & y),
        Op::BitOr => int_op(a, b, |x, y| x | y),
        Op::BitXor => int_op(a, b, |x, y| x ^ y),
        Op::Shl => int_op(a, b, |x, y| x.wrapping_shl(y as u32)),
        Op::Shr => int_op(a, b, |x, y| x.wrapping_shr(y as u32)),
        Op::Eq => values_equal(interner, rules, a, b).map(|eq| Value::Int(eq as i32)),
        Op::Ne => values_equal(interner, rules, a, b).map(|eq| Value::Int(!eq as i32)),
        Op::Lt => numeric_cmp!(a, b, <),
        Op::Gt => numeric_cmp!(a, b, >),
        Op::Le => numeric_cmp!(a, b, <=),
        Op::Ge => numeric_cmp!(a, b, >=),
        _ => unreachable!("{op:?} takes no two constants"),
    }
}

/// The `(float)` cast.
fn float_of(v: Value, interner: &Interner) -> Result<f32, ErrorKind> {
    match v {
        Value::String(s) | Value::Localized(s) => {
            let text = interner.resolve(s);
            string_float(text)
                .ok_or_else(|| ErrorKind::Custom(format!("cannot cast \"{text}\" to float")))
        }
        _ => v.as_f32().ok_or_else(|| no_cast(v, "float")),
    }
}

/// The one cast to a bool. A string is the number it spells; `""` and `"a"` fail
/// (`# probe_not_string`, `# probe_truthy*`), and on CoD2 and CoD4 every string does, as a
/// localized one everywhere (`probe_undef_ops`).
pub(crate) fn bool_of(v: Value, interner: &Interner) -> Result<bool, ErrorKind> {
    match v {
        Value::String(s) if interner.string_numbers => {
            let text = interner.resolve(s);
            let n = string_int(text)
                .ok_or_else(|| ErrorKind::Custom(format!("cannot cast \"{text}\" to bool")))?;
            Ok(n != 0)
        }
        v => v.as_bool(),
    }
}

/// The engine's cast of a string to a number (cod_lnxded 1.1d 0x080a3c30, 0x080a3de0, 0x080a3fa0;
/// coduo_lnxded 0x080aa9a0, 0x080aaae2, 0x080aac34): `strtol` or `strtod`, but a 0 stands only when
/// the text, past blanks and a sign, starts `0` or `.0` (`# probe_cast_string`).
pub(crate) fn string_int(text: &str) -> Option<i32> {
    let (start, len, neg) = numeric_prefix(text, false);
    let digits = text[start..len].trim_start_matches(['+', '-']);
    // strtol saturates at a 32-bit long.
    let n = digits.bytes().fold(0i64, |n, d| {
        (n * 10 + i64::from(d - b'0')).min(i64::from(i32::MAX) + 1)
    });
    let n = if neg { -n } else { n };
    let n = n.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    (n != 0 || zero_spelled(text)).then_some(n)
}

/// [`string_int`]'s `strtod` arm.
pub(crate) fn string_float(text: &str) -> Option<f32> {
    let (start, len, _) = numeric_prefix(text, true);
    let f = text[start..len].parse::<f64>().unwrap_or(0.0) as f32;
    (f != 0.0 || zero_spelled(text)).then_some(f)
}

/// Start (past the blanks), end and sign of `text`'s longest decimal number, with `float` a
/// fraction and an exponent too; an empty run when there is none.
fn numeric_prefix(text: &str, float: bool) -> (usize, usize, bool) {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() && (b[i] == b' ' || (b'\t'..=b'\r').contains(&b[i])) {
        i += 1;
    }
    let start = i;
    let neg = b.get(i) == Some(&b'-');
    if matches!(b.get(i), Some(b'+' | b'-')) {
        i += 1;
    }
    let digits = |i: &mut usize| {
        let from = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i > from
    };
    let mut any = digits(&mut i);
    if float {
        if b.get(i) == Some(&b'.') {
            let mut j = i + 1;
            if digits(&mut j) || any {
                any = true;
                i = j;
            }
        }
        if any && matches!(b.get(i), Some(b'e' | b'E')) {
            let mut j = i + 1;
            if matches!(b.get(j), Some(b'+' | b'-')) {
                j += 1;
            }
            if digits(&mut j) {
                i = j;
            }
        }
    }
    if any {
        (start, i, neg)
    } else {
        (start, start, false)
    }
}

/// The engine's test that a cast's 0 was meant: the first character past
/// the blanks (anything under `!`) and a sign is `0`, or `.` then `0`.
fn zero_spelled(text: &str) -> bool {
    let t = text.trim_start_matches(|c: char| c < '!');
    let t = t.strip_prefix(['+', '-']).unwrap_or(t);
    t.starts_with('0') || t.starts_with(".0")
}

/// A handle whose object was freed (`# probe_stale_*`): a field read or write raises the first, a
/// method call the second.
pub(crate) const DEAD_OBJECT: ErrorKind = ErrorKind::BadType("dead entity is not an object");
pub(crate) const DEAD_ENTITY: ErrorKind = ErrorKind::BadType("dead entity is not an entity");

/// An entity or a struct: what a script calls a function on.
fn as_target(v: Value) -> Option<Target> {
    match v {
        Value::Entity(e) => Some(Target::Entity(e)),
        Value::Struct(s) => Some(Target::Struct(s)),
        _ => None,
    }
}

/// Whether an error of this op leaves 1.5b running
/// ([`VmProfile::errors_return`](super::VmProfile)); the others end the server or corrupt the
/// thread there, as the read of an array's key out of range does.
fn error_returns(op: &Op, operand: impl Fn(usize) -> Value) -> bool {
    match op {
        Op::LoadIndex => !matches!((operand(0), operand(1)), (Value::Array(_), Value::Int(_))),
        Op::LoadField(_)
        | Op::StoreField(_)
        | Op::StoreIndex
        | Op::ClearIndex
        | Op::EnsureArrayLocal(_)
        | Op::EnsureArrayField(_)
        | Op::EnsureArrayIndex
        | Op::MakeVector
        | Op::Wait => true,
        _ => false,
    }
}

fn target_to_value(t: Target) -> Value {
    match t {
        Target::Entity(e) => Value::Entity(e),
        Target::Struct(s) => Value::Struct(s),
    }
}

impl Vm {
    /// Whether `v` reads false, by [`bool_of`]: a condition, `!`, `&&` and `||`.
    fn not_of(&self, v: Value) -> Result<bool, ErrorKind> {
        bool_of(v, &self.interner).map(|b| !b)
    }

    /// Every argument array is shared with the caller's copy ([`crate::heap::Heap::share`]).
    pub(crate) fn make_frame(
        &mut self,
        func_rc: Rc<Function>,
        recv: Option<Target>,
        args: &[Value],
    ) -> Frame {
        for a in args {
            self.heap.share(*a);
        }
        let (mut locals, stack) = self.frame_pool.pop().unwrap_or_default();
        locals.resize(func_rc.locals as usize, Value::Undefined);
        let take = args.len().min(func_rc.params as usize);
        locals[..take].copy_from_slice(&args[..take]);
        Frame {
            func_rc,
            ip: 0,
            locals,
            stack,
            sp: 0,
            recv,
            #[cfg(test)]
            stack_effect_check: None,
        }
    }

    /// The pool keeps as many as the deepest call stack it has seen unwind, up to
    /// [`FRAME_POOL_MAX`].
    fn recycle_frame(&mut self, f: Frame) {
        if self.frame_pool.len() < FRAME_POOL_MAX {
            let mut locals = f.locals;
            locals.clear();
            self.frame_pool.push((locals, f.stack));
        }
    }

    /// Runs the top frame until the outermost returns, suspends, or `remaining` instructions are
    /// spent (`Step::Running`). `frames` must not be empty. `thread_id` is `None` under `call_now`,
    /// which drops endons; `notifies` takes what builtins queue, for the caller to apply.
    pub(crate) fn step_frames(
        &mut self,
        host: &mut dyn Host,
        frames: &mut Vec<Frame>,
        remaining: &mut u32,
        thread_id: Option<ThreadId>,
        notifies: &mut Vec<(Target, Atom, Vec<Value>)>,
    ) -> Result<Step, ScriptError> {
        // Retail's last switch key is a `VM_Execute` local: a step starts
        // without one, and a nested spawn's step leaves this one's alone.
        let outer = std::mem::replace(&mut self.switch_key, Value::Undefined);
        let r = loop {
            let e = match self.step_ops(host, frames, remaining, thread_id, notifies) {
                Err(e) if e.kind.recoverable() => e,
                r => break r,
            };
            let (f, below) = frames.split_last_mut().expect("an error leaves its frame");
            let at = (f.ip as usize).saturating_sub(1);
            let op = &f.func_rc.code[at];
            let (pops, pushes) = crate::bytecode::stack_effect(op);
            // The failed op's depth on entry, which every path to it
            // agrees on (`bytecode::Prepared::depths`).
            let base = f.func_rc.prepared.depths.get(at).copied().unwrap_or(f.sp);
            f.sp = f.sp.min((base as i32 - pops).max(0) as u32);
            let operand = |i: usize| f.stack[f.sp as usize + i];
            let returned = self.rules.errors_return && error_returns(op, operand);
            let by_0 = e.kind == DIVIDE_BY_0;
            if !returned {
                if !self.recover_errors {
                    break Err(e);
                }
                // Retail below `developer 1` (`Scr_Init`'s flag, coduo_lnxded 0x80aa818) runs
                // on past it (cod11-gsc-language.md, "Runtime errors below developer 1").
                self.record_error(e, true, below);
            }
            let value = match *op {
                // 1.1d and UO go on past the switch.
                Op::SwitchKey(end) if self.rules.switch_other == SwitchOther::ErrorSkips => {
                    f.ip = end;
                    continue;
                }
                // A `++` on what is no int leaves it as it was.
                Op::Inc | Op::Dec => operand(0),
                // 1.5b's bracket read leaves the key where the element goes, but on `level`, on an
                // entity and past the end of a string or a vector.
                Op::LoadIndex
                    if returned
                        && !matches!(
                            (operand(0), operand(1)),
                            (Value::Struct(_) | Value::Entity(_), _)
                                | (Value::String(_) | Value::Vector(_), Value::Int(_))
                        ) =>
                {
                    operand(1)
                }
                Op::MakeVector if returned => {
                    Value::Vector([0, 1, 2].map(|i| operand(i).as_f32().unwrap_or(0.0)))
                }
                // A division by 0 leaves the 0 of the type its answer has.
                _ if by_0 => match (op, operand(0), operand(1)) {
                    (_, Value::Vector(_), _) | (_, _, Value::Vector(_)) => Value::Vector([0.0; 3]),
                    (Op::Div | Op::Mod, Value::Int(_), Value::Int(_)) => Value::Int(0),
                    _ => Value::Float(0.0),
                },
                _ => Value::Undefined,
            };
            for _ in 0..pushes {
                f.push(value);
            }
        };
        self.switch_key = outer;
        r
    }

    /// `step_frames` without the recovery: the first error ends the call.
    fn step_ops(
        &mut self,
        host: &mut dyn Host,
        frames: &mut Vec<Frame>,
        remaining: &mut u32,
        thread_id: Option<ThreadId>,
        notifies: &mut Vec<(Target, Atom, Vec<Value>)>,
    ) -> Result<Step, ScriptError> {
        // CoD2: ended by a nested spawn's notify (`VmProfile::kill_mid_step`);
        // the thread's entry is gone, so its frames are dropped.
        if self.was_killed(thread_id) {
            return Ok(Step::Returned(Value::Undefined));
        }
        let mut spawns = Spawns::default();
        loop {
            let (fr, below) = frames.split_last_mut().expect("a frame is running");
            let exit = self.run_ops(host, fr, below, remaining, thread_id, notifies, &mut spawns);
            match exit {
                Exit::Call(frame) if self.outer_frames.len() + frames.len() >= MAX_FRAMES => {
                    self.recycle_frame(frame);
                    let f = frames.last().expect("a call leaves its caller on top");
                    return Err(f.error(ErrorKind::StackOverflow));
                }
                Exit::Call(frame) => frames.push(frame),
                Exit::Return(v) => {
                    let done = frames.pop().expect("a frame is running");
                    self.recycle_frame(done);
                    self.end_call_endons(thread_id, frames.len());
                    let Some(caller) = frames.last_mut() else {
                        return Ok(Step::Returned(v));
                    };
                    // A return into a frame whose `self` was freed ends the
                    // thread (`probe_self_free_hud`).
                    if !self.rules.removed_entities
                        && let Some(Target::Entity(e)) = caller.recv
                        && !host.is_live(e)
                    {
                        return Ok(Step::Returned(Value::Undefined));
                    }
                    caller.push(v);
                    #[cfg(test)]
                    {
                        let expected = caller.stack_effect_check.take().unwrap_or_else(|| {
                            panic!("a return into a frame with no pending call expectation")
                        });
                        assert_eq!(
                            caller.sp as i32, expected,
                            "stack_effect disagreement across a call/return pair"
                        );
                    }
                }
                Exit::Step(step) => return Ok(step),
                Exit::Err(kind) => {
                    let f = frames.last().expect("an error leaves its frame on top");
                    return Err(f.error(kind));
                }
                Exit::ErrAt(e) => return Err(*e),
            }
        }
    }

    /// `cur` itself or its copy ([`crate::heap::Heap::own`]), a new one for undefined
    /// (`probe_autoviv`). The caller stores it where it read `cur`.
    #[inline]
    fn writable_array(&mut self, cur: Value) -> Result<Value, ErrorKind> {
        match cur {
            Value::Array(id) => Ok(Value::Array(self.heap.own(id))),
            Value::Undefined => Ok(Value::Array(self.heap.new_array())),
            _ => Err(not_writable(cur)),
        }
    }

    /// Whether `thread_id` was ended by a thread a spawn ran: only a spawn
    /// runs another thread, so only after one can this one have ended.
    fn was_killed(&self, thread_id: Option<ThreadId>) -> bool {
        !self.killed.is_empty() && thread_id.is_some_and(|id| self.killed.contains(&id))
    }

    /// Runs `fr`'s ops until one calls, returns, suspends or fails, or the budget runs out. `below`
    /// are the thread's frames under it.
    fn run_ops(
        &mut self,
        host: &mut dyn Host,
        fr: &mut Frame,
        below: &[Frame],
        remaining: &mut u32,
        thread_id: Option<ThreadId>,
        notifies: &mut Vec<(Target, Atom, Vec<Value>)>,
        spawns: &mut Spawns,
    ) -> Exit {
        let Frame {
            func_rc,
            ip: frame_ip,
            locals,
            stack,
            sp: frame_sp,
            recv: frame_recv,
            #[cfg(test)]
            stack_effect_check,
            ..
        } = fr;
        let func: &Function = func_rc;
        let code = &func.code[..];
        // What runs: `code` with its runs fused (`bytecode::fuse`).
        let fast = if func.prepared.fast.len() == code.len() {
            &func.prepared.fast[..]
        } else {
            code
        };
        let locals = &mut locals[..];
        let self_recv = *frame_recv;
        let depth = below.len() + 1;
        let index_min = self.rules.index_min;
        let mut ip = *frame_ip as usize;
        let mut sp = *frame_sp as usize;
        let mut left = *remaining;
        let Spawns {
            pending: pending_spawns,
            field: field_spawns,
        } = spawns;

        // Sized for the deepest the function's code goes (`stack_depth`),
        // so a push only stores.
        let need = func.prepared.max_stack as usize;
        if stack.len() < need {
            stack.resize(need, Value::Undefined);
        }
        let stack = &mut stack[..];
        macro_rules! pop {
            () => {{
                sp -= 1;
                stack[sp]
            }};
        }
        macro_rules! push {
            ($v:expr) => {{
                stack[sp] = $v;
                sp += 1;
            }};
        }
        // Ends the run with an error raised by the op now running.
        macro_rules! fail {
            ($kind:expr) => {
                break Exit::Err($kind)
            };
        }
        macro_rules! tri {
            ($e:expr) => {
                match $e {
                    Ok(v) => v,
                    Err(kind) => fail!(kind),
                }
            };
        }
        // Whether the level is past its ceiling (`MAX_VARIABLES`); past half
        // of it, one warning names the op that allocated.
        macro_rules! over_ceiling {
            () => {
                self.near_ceiling()
                    && self.over_ceiling(|| func.error_at(ip - 1, ErrorKind::TooManyVariables))
            };
        }
        // After an op that may allocate: past the ceiling the thread ends.
        macro_rules! ceiling {
            () => {
                if over_ceiling!() {
                    fail!(ErrorKind::TooManyVariables);
                }
            };
        }
        // `a + b` for any pair but two ints or two floats. A string over the
        // ceiling fails before it is built, so the check here only warns.
        macro_rules! add {
            ($a:expr, $b:expr) => {{
                let v = tri!(eval_add(&mut self.interner, self.max_string_bytes, $a, $b));
                if matches!(v, Value::String(_)) {
                    let _ = over_ceiling!();
                }
                v
            }};
        }

        // `LoadField`'s answer for a value it reads without failing:
        // `None` for a dead entity or a value with no such field.
        macro_rules! field_of {
            ($obj:expr, $name:expr) => {{
                let name = $name;
                match $obj {
                    // `.size` of any object but an array is 1 (cod_lnxded
                    // 0x080a2f28; cod11-gsc-language.md section 9).
                    Value::Struct(_) | Value::Entity(_) if name == self.size_atom => {
                        Some(Value::Int(1))
                    }
                    Value::Struct(id) => Some(self.heap.get_field(id, name)),
                    Value::Entity(id) => self.entity_field(host, notifies, field_spawns, id, name),
                    Value::Array(id) if name == self.size_atom => {
                        Some(Value::Int(self.heap.array_len(id) as i32))
                    }
                    Value::String(a) if name == self.size_atom => {
                        Some(Value::Int(self.interner.resolve(a).chars().count() as i32))
                    }
                    _ => None,
                }
            }};
        }
        macro_rules! binary {
            ($eval:expr) => {{
                let b = pop!();
                let a = pop!();
                push!(tri!($eval(a, b)));
            }};
        }
        macro_rules! compare {
            ($cmp:tt) => {{
                let b = pop!();
                let a = pop!();
                let v = match (a, b) {
                    (Value::Float(x), Value::Float(y)) => Value::Int((x $cmp y) as i32),
                    _ => tri!(numeric_cmp!(a, b, $cmp)),
                };
                push!(v);
            }};
        }
        // The receiver and the event a `waittill`, `notify` or `endon` names,
        // checked in retail's order. Event names fold, string values do not.
        macro_rules! event {
            ($no_string:expr) => {{
                let event = pop!();
                let recv = pop!();
                let Some(target) = as_target(recv) else {
                    fail!(is_not(recv.object_name(), "an object"));
                };
                let Value::String(event) = event else {
                    fail!($no_string);
                };
                (target, self.interner.fold_atom(event))
            }};
        }
        // A fused compare and `JumpIfFalse`: `Lt`'s two floats inline, any
        // other pair through `numeric_cmp!`, as the compare ops do.
        macro_rules! cmp_jump {
            ($to:expr, $cmp:tt) => {{
                let b = pop!();
                let a = pop!();
                let r = match (a, b) {
                    (Value::Float(x), Value::Float(y)) => x $cmp y,
                    _ => tri!(numeric_cmp!(a, b, $cmp)) == Value::Int(1),
                };
                if left > 0 {
                    left -= 1;
                    ip = if r { ip + 1 } else { $to as usize };
                } else {
                    push!(Value::Int(r as i32));
                }
            }};
        }

        // Two numbers compare as `numeric_cmp!` does; any other pair runs the first op alone, so
        // the compare's error comes from it.
        macro_rules! operand_cmp_jump {
            ($b:expr, $to:expr, $cmp:tt) => {{
                let b = $b;
                match num_pair(stack[sp - 1], b) {
                    Some(p) if left >= 2 => {
                        left -= 2;
                        sp -= 1;
                        ip = if pair_cmp!(p, $cmp) {
                            ip + 2
                        } else {
                            $to as usize
                        };
                    }
                    _ => push!(b),
                }
            }};
        }

        let exit = loop {
            if left == 0 {
                break Exit::Step(Step::Running);
            }
            left -= 1;
            let at = ip;
            let op = &fast[at];
            ip += 1;
            #[cfg(test)]
            let base_sp = sp;
            #[cfg(test)]
            if let Some(&d) = func.prepared.depths.get(at) {
                assert_eq!(
                    sp, d as usize,
                    "the stack's depth at {at} is not the walk's"
                );
            }
            // A spawn ran another thread, which may have ended this one.
            let mut spawned = false;
            // What the threads this op spawned ran, out of `left`.
            #[cfg(test)]
            let mut nested_spent = 0u32;

            // Test-only: `stack_effect`'s table against what this op does. A plain call pushes its
            // value once the callee returns, so `Frame::stack_effect_check` covers it.
            #[cfg(test)]
            let (dbg_pop, dbg_push) = crate::bytecode::stack_effect(&code[at]);
            #[cfg(test)]
            let dbg_op_repr = format!("{op:?}");
            #[cfg(test)]
            let dbg_left = left;

            // A call of `target` with the stack's top `argc` values, the receiver under them. Without
            // one (`probe_self`), or without a live object on 1.5, the callee inherits `self`.
            macro_rules! call {
                ($target:expr, $argc:expr, $has_recv:expr, $threaded:expr, $errors_return:expr) => {{
                    let target = $target;
                    let Some(callee) = self.functions.get(&target).cloned() else {
                        fail!(self.no_such_function("no such function", target));
                    };
                    let base = sp - $argc as usize;
                    let args = &stack[base..sp];
                    sp = base - usize::from($has_recv);
                    let recv = if $has_recv {
                        let obj = stack[sp];
                        let loose = self.rules.loose_receivers;
                        let target = as_target(obj);
                        let dead = matches!(target,
                            Some(Target::Entity(e)) if !loose && !host.is_live(e));
                        match target {
                            Some(_) if !dead => target,
                            _ if $errors_return => self_recv,
                            _ if dead => fail!(DEAD_OBJECT),
                            _ if loose && matches!(obj, Value::Array(_)) => None,
                            _ => fail!(is_not(obj.object_name(), "an object")),
                        }
                    } else {
                        self_recv
                    };
                    if $threaded {
                        if self.outer_frames.len() + depth >= MAX_FRAMES {
                            fail!(ErrorKind::StackOverflow);
                        }
                        ceiling!();
                        let outer = self.push_outer(below, func, ip);
                        self.pool = Some(left);
                        self.spawn(host, callee, recv, args);
                        let spent = left - self.pool.take().unwrap_or(0);
                        self.outer_frames.truncate(outer);
                        left -= spent;
                        #[cfg(test)]
                        {
                            nested_spent += spent;
                        }
                        spawned = true;
                        let v = self.thread_returned.take();
                        let v = v.filter(|_| self.rules.thread_returns);
                        push!(v.unwrap_or(Value::Undefined));
                    } else {
                        #[cfg(test)]
                        {
                            *stack_effect_check = Some(base_sp as i32 - dbg_pop + dbg_push);
                        }
                        break Exit::Call(self.make_frame(callee, recv, args));
                    }
                }};
            }

            match *op {
                Op::Const(idx) => push!(func.consts[idx as usize]),
                Op::LoadLocal(slot) => push!(locals[slot as usize]),
                Op::StoreLocal(slot) => {
                    let v = pop!();
                    self.heap.share(v);
                    locals[slot as usize] = v;
                }
                Op::LoadField(name) => {
                    let obj = pop!();
                    match field_of!(obj, name) {
                        Some(v) => push!(v),
                        None if matches!(obj, Value::Entity(_)) => {
                            if !self.rules.removed_entities {
                                fail!(DEAD_OBJECT);
                            }
                            push!(Value::Undefined);
                        }
                        None if name == self.size_atom => fail!(ErrorKind::Custom(format!(
                            "size cannot be applied to {}",
                            obj.type_name()
                        ))),
                        None => fail!(is_not(obj.object_name(), "an object")),
                    }
                }
                Op::StoreField(name) => {
                    let obj = pop!();
                    let v = pop!();
                    self.heap.share(v);
                    match obj {
                        Value::Struct(id) => self.heap.set_field(id, name, v),
                        Value::Entity(id) => {
                            if !host.is_live(id) {
                                fail!(DEAD_OBJECT);
                            }
                            let mut cx = self.cx(notifies, field_spawns);
                            cx.interner.pin(v);
                            tri!(host.store_field(&mut cx, id, name, v));
                            debug_assert!(
                                field_spawns.is_empty(),
                                "Cx::spawn is only honoured from a builtin"
                            );
                        }
                        _ => fail!(is_not(obj.object_name(), "an object")),
                    }
                    ceiling!();
                }
                Op::LoadIndex => {
                    let key = pop!();
                    let obj = pop!();
                    let v = match obj {
                        Value::Array(id) => {
                            let Some(k) = array_key(key, index_min) else {
                                fail!(bad_array_key(key));
                            };
                            self.heap.get_index(id, k)
                        }
                        Value::Vector(v) => {
                            let Value::Int(i) = key else {
                                fail!(is_not(key.type_name(), "a vector index"));
                            };
                            let Some(&c) = usize::try_from(i).ok().and_then(|i| v.get(i)) else {
                                fail!(index_out_of_range("vector", i));
                            };
                            Value::Float(c)
                        }
                        // One character under an int key; past the end is fatal
                        // (`probe_string_index`, 1.1d and UO).
                        Value::String(a) => {
                            let Value::Int(i) = key else {
                                fail!(is_not(key.type_name(), "a string index"));
                            };
                            let s = self.interner.resolve(a);
                            let Some(c) = usize::try_from(i).ok().and_then(|i| s.chars().nth(i))
                            else {
                                fail!(index_out_of_range("string", i));
                            };
                            Value::String(self.interner.intern_exact(&c.to_string()))
                        }
                        Value::Struct(_) | Value::Entity(_) => {
                            fail!(is_not(obj.object_name(), "an array"))
                        }
                        _ => fail!(is_not(obj.type_name(), "an array, string, or vector")),
                    };
                    push!(v);
                }
                Op::StoreIndex => {
                    let key = pop!();
                    let obj = pop!();
                    let mut v = pop!();
                    self.heap.share(v);
                    let Value::Array(id) = obj else {
                        fail!(not_writable(obj));
                    };
                    let Some(k) = array_key(key, index_min) else {
                        fail!(bad_array_key(key));
                    };
                    // `a[0] = a`: an array is a value, so the element takes the array as it stood,
                    // not a cycle.
                    if let Value::Array(a) = v
                        && self.heap.reaches(a, id)
                    {
                        v = Value::Array(self.heap.snapshot(a));
                        self.heap.share(v);
                    }
                    self.heap.set_index(id, k, v);
                    ceiling!();
                }
                Op::OwnLocal(slot) => {
                    if let Value::Array(id) = locals[slot as usize] {
                        let own = self.heap.own(id);
                        locals[slot as usize] = Value::Array(own);
                        ceiling!();
                    }
                    push!(locals[slot as usize]);
                }
                Op::ClearIndex => {
                    let key = pop!();
                    let obj = pop!();
                    let Value::Array(id) = obj else {
                        fail!(is_not(obj.object_name(), "an array"));
                    };
                    let Some(k) = array_key(key, index_min) else {
                        fail!(bad_array_key(key));
                    };
                    self.heap.clear_index(id, k);
                }
                // An index write's target, made an array the write may change
                // and stored back where it was read.
                Op::EnsureArrayLocal(slot) => {
                    let v = tri!(self.writable_array(locals[slot as usize]));
                    locals[slot as usize] = v;
                    ceiling!();
                    push!(v);
                }
                Op::EnsureArrayField(name) => {
                    let obj = pop!();
                    let cur = match obj {
                        Value::Struct(id) => self.heap.get_field(id, name),
                        Value::Entity(id) => {
                            match self.entity_field(host, notifies, field_spawns, id, name) {
                                Some(v) => v,
                                None => fail!(DEAD_OBJECT),
                            }
                        }
                        _ => fail!(is_not(obj.object_name(), "an object")),
                    };
                    let v = tri!(self.writable_array(cur));
                    if v != cur {
                        if let Value::Struct(id) = obj {
                            self.heap.set_field(id, name, v);
                        } else if let Value::Entity(id) = obj {
                            let mut cx = self.cx(notifies, field_spawns);
                            tri!(host.store_field(&mut cx, id, name, v));
                        }
                    }
                    ceiling!();
                    push!(v);
                }
                Op::EnsureArrayIndex => {
                    let key = pop!();
                    let obj = pop!();
                    let Value::Array(outer) = obj else {
                        fail!(not_writable(obj));
                    };
                    let Some(k) = array_key(key, index_min) else {
                        fail!(bad_array_key(key));
                    };
                    let cur = self.heap.get_index(outer, k);
                    let v = tri!(self.writable_array(cur));
                    if v != cur {
                        self.heap.set_index(outer, k, v);
                    }
                    ceiling!();
                    push!(v);
                }
                Op::LoadSelf => {
                    push!(self_recv.map(target_to_value).unwrap_or(Value::Undefined))
                }
                Op::LoadLevel => push!(Value::Struct(self.level)),
                // `game` is array-typed on retail, measured
                // tests/fixtures/semantics/retail-captures.txt `# probe_game`.
                Op::LoadGame => push!(Value::Array(self.game)),
                // A struct of its own: `anim.k = 1` reads back 1 on all
                // three servers (`probe_anim_dot`).
                Op::LoadAnim => push!(Value::Struct(self.anim)),
                Op::NewArray => {
                    let id = self.heap.new_array();
                    ceiling!();
                    push!(Value::Array(id));
                }
                Op::MakeVector => {
                    let z = pop!();
                    let y = pop!();
                    let x = pop!();
                    let c = match (x.as_f32(), y.as_f32(), z.as_f32()) {
                        (Some(x), Some(y), Some(z)) => [x, y, z],
                        (None, ..) => fail!(no_cast(x, "float")),
                        (_, None, _) => fail!(no_cast(y, "float")),
                        _ => fail!(no_cast(z, "float")),
                    };
                    push!(Value::Vector(c));
                }
                Op::Call {
                    func: target,
                    argc,
                    has_recv,
                    threaded,
                } => {
                    let errors_return = self.rules.errors_return && !threaded;
                    call!(target, argc, has_recv, threaded, errors_return)
                }
                Op::CallBuiltin {
                    name,
                    argc,
                    has_recv,
                } => {
                    // The builtin reads its arguments in place, off the
                    // stack's top `argc` values, the receiver under them.
                    let base = sp - argc as usize;
                    let recv = if has_recv {
                        as_target(stack[base - 1])
                    } else {
                        None
                    };
                    if let Some(Target::Entity(id)) = recv
                        && !host.is_live(id)
                    {
                        fail!(DEAD_ENTITY);
                    }
                    let mut cx = self.cx(notifies, pending_spawns);
                    let v = tri!(super::call_builtin(
                        host,
                        &mut cx,
                        name,
                        recv,
                        &stack[base..sp]
                    ));
                    sp = base - usize::from(has_recv);
                    // `Scr_ExecEntThread` from inside a builtin: each queued thread runs to its
                    // first suspend before the caller's next op.
                    if !pending_spawns.is_empty() {
                        let (pending, field) = (&mut *pending_spawns, &mut *field_spawns);
                        let outer = self.push_outer(below, func, ip);
                        self.pool = Some(left);
                        spawned |=
                            self.run_builtin_spawns(host, func, at, notifies, pending, field);
                        let spent = left - self.pool.take().unwrap_or(0);
                        self.outer_frames.truncate(outer);
                        left -= spent;
                        #[cfg(test)]
                        {
                            nested_spent += spent;
                        }
                    }
                    ceiling!();
                    push!(v);
                }
                Op::CallPtr {
                    argc,
                    has_recv,
                    threaded,
                } => {
                    let ptr = pop!();
                    let Value::Function(target) = ptr else {
                        fail!(is_not(ptr.type_name(), "a function pointer"));
                    };
                    call!(target, argc, has_recv, threaded, false)
                }
                // Two numbers inline, as `eval_*` answers them; any other
                // pair through `eval_*`.
                Op::Add => {
                    let b = pop!();
                    let a = pop!();
                    let v = match (a, b) {
                        (Value::Int(x), Value::Int(y)) => Value::Int(x.wrapping_add(y)),
                        (Value::Float(x), Value::Float(y)) => Value::Float(x + y),
                        _ => add!(a, b),
                    };
                    push!(v);
                }
                Op::Sub => {
                    let b = pop!();
                    let a = pop!();
                    let v = match (a, b) {
                        (Value::Int(x), Value::Int(y)) => Value::Int(x.wrapping_sub(y)),
                        (Value::Float(x), Value::Float(y)) => Value::Float(x - y),
                        _ => tri!(eval_sub(a, b)),
                    };
                    push!(v);
                }
                Op::Inc | Op::Dec => {
                    sp -= 1;
                    let v = stack[sp - 1];
                    let up = matches!(op, Op::Inc);
                    let Value::Int(i) = v else {
                        fail!(ErrorKind::Custom(format!(
                            "{0} must be applied to an int (applied to {1})",
                            if up { "++" } else { "--" },
                            v.type_name()
                        )));
                    };
                    stack[sp - 1] = Value::Int(i.wrapping_add(if up { 1 } else { -1 }));
                }
                Op::Mul => {
                    let b = pop!();
                    let a = pop!();
                    let v = match (a, b) {
                        (Value::Int(x), Value::Int(y)) => Value::Int(x.wrapping_mul(y)),
                        (Value::Float(x), Value::Float(y)) => Value::Float(x * y),
                        _ => tri!(eval_mul(a, b)),
                    };
                    push!(v);
                }
                Op::Div => binary!(eval_div),
                Op::MulNumber => {
                    let b = pop!();
                    let a = pop!();
                    let v = match (a, b) {
                        (Value::Float(x), Value::Float(y)) => Value::Float(x * y),
                        _ => tri!(eval_mul_number(a, b)),
                    };
                    push!(v);
                }
                Op::MulVector => binary!(|a, b| eval_vector_op(a, b, false)),
                Op::DivVector => binary!(|a, b| eval_vector_op(a, b, true)),
                Op::DivFloat => binary!(div_as_floats),
                Op::Mod => binary!(eval_mod),
                Op::BitAnd => binary!(|a, b| int_op(a, b, |x, y| x & y)),
                Op::BitOr => binary!(|a, b| int_op(a, b, |x, y| x | y)),
                Op::BitXor => binary!(|a, b| int_op(a, b, |x, y| x ^ y)),
                Op::Shl => binary!(|a, b| int_op(a, b, |x, y| x.wrapping_shl(y as u32))),
                Op::Shr => binary!(|a, b| int_op(a, b, |x, y| x.wrapping_shr(y as u32))),
                Op::Eq => {
                    let b = pop!();
                    let a = pop!();
                    let eq = tri!(values_equal(&self.interner, &self.rules, a, b));
                    push!(Value::Int(eq as i32));
                }
                Op::Ne => {
                    let b = pop!();
                    let a = pop!();
                    let eq = tri!(values_equal(&self.interner, &self.rules, a, b));
                    let ne = !eq && (self.rules.nan_ne || !nan_difference(a, b));
                    push!(Value::Int(ne as i32));
                }
                Op::SwitchKey(_) => {
                    let v = pop!();
                    let key = match v {
                        Value::Int(n)
                            if self.rules.switch_other != SwitchOther::LastKey
                                && !(index_min..=INDEX_MAX).contains(&n) =>
                        {
                            fail!(index_out_of_range("switch", n))
                        }
                        Value::Int(_) | Value::String(_) => {
                            self.switch_key = v;
                            v
                        }
                        _ if self.rules.switch_other == SwitchOther::LastKey => self.switch_key,
                        _ => fail!(ErrorKind::Custom(format!(
                            "cannot switch on {}",
                            v.type_name()
                        ))),
                    };
                    push!(key);
                }
                Op::CaseEq => {
                    let b = pop!();
                    let a = pop!();
                    push!(Value::Int((a == b) as i32));
                }
                Op::Lt => compare!(<),
                Op::Gt => compare!(>),
                Op::Le => compare!(<=),
                Op::Ge => compare!(>=),
                Op::Not => {
                    let v = pop!();
                    push!(Value::Int(tri!(self.not_of(v)) as i32));
                }
                Op::BitNot => {
                    let v = pop!();
                    let Value::Int(i) = v else {
                        fail!(ErrorKind::Custom(format!(
                            "~ cannot be applied to \"{}\"",
                            v.type_name()
                        )))
                    };
                    push!(Value::Int(!i));
                }
                Op::CastInt => {
                    let v = pop!();
                    let i = match v {
                        Value::Int(i) => i,
                        Value::Float(f) => f as i32,
                        Value::String(s) | Value::Localized(s) => {
                            let text = self.interner.resolve(s);
                            match string_int(text) {
                                Some(i) => i,
                                None => fail!(ErrorKind::Custom(format!(
                                    "cannot cast \"{text}\" to int"
                                ))),
                            }
                        }
                        _ => fail!(no_cast(v, "int")),
                    };
                    push!(Value::Int(i));
                }
                Op::CastFloat => {
                    let v = pop!();
                    push!(Value::Float(tri!(float_of(v, &self.interner))));
                }
                Op::CastString => {
                    let v = pop!();
                    let text = match v {
                        Value::Localized(_) => None,
                        _ => format_number(v, &self.interner),
                    };
                    let Some(text) = text else {
                        fail!(no_cast(v, "string"))
                    };
                    let max = self.max_string_bytes;
                    push!(tri!(intern_within(&mut self.interner, max, &text)));
                }
                Op::CastBool => {
                    let v = pop!();
                    let not = match v {
                        Value::Int(i) => i == 0,
                        _ => tri!(self.not_of(v)),
                    };
                    push!(Value::Int(!not as i32));
                }
                Op::Jump(t) => ip = t as usize,
                Op::JumpIfFalse(t) | Op::JumpIfTrue(t) => {
                    let c = pop!();
                    let not = match c {
                        Value::Int(i) => i == 0,
                        _ => tri!(self.not_of(c)),
                    };
                    if not == matches!(op, Op::JumpIfFalse(_)) {
                        ip = t as usize;
                    }
                }
                Op::Pop => sp -= 1,
                Op::Dup => push!(stack[sp - 1]),
                Op::Return => break Exit::Return(pop!()),
                Op::ReturnUndef => break Exit::Return(Value::Undefined),
                Op::Wait => {
                    let s = pop!();
                    let seconds = match s {
                        Value::String(_) | Value::Localized(_)
                            if self.rules.dialect.cod2_family() =>
                        {
                            fail!(no_cast(s, "float"))
                        }
                        _ => tri!(float_of(s, &self.interner)),
                    };
                    // Retail's order: a negative wait (NaN included), then one the 24-bit clock
                    // cannot hold (docs/research/cod11-gsc-language.md, "The script clock").
                    if seconds.is_nan() || seconds < 0.0 {
                        fail!(ErrorKind::Custom(format!(
                            "negative wait of {} is not allowed",
                            crate::value::format_g(seconds)
                        )));
                    }
                    if seconds >= MAX_WAIT_SECONDS {
                        fail!(ErrorKind::Custom(format!(
                            "wait of {:.0} seconds is too long",
                            seconds
                        )));
                    }
                    break Exit::Step(Step::Suspend(Suspend::Wait { seconds }));
                }
                Op::WaitTillFrameEnd => {
                    break Exit::Step(Step::Suspend(Suspend::FrameEnd));
                }
                Op::WaitTill { ref binds } => {
                    let (target, event) = event!(EVENT_WAITTILL);
                    break Exit::Step(Step::Suspend(Suspend::WaitTill {
                        target,
                        event,
                        binds: binds.clone(),
                        matches: Box::new([]),
                    }));
                }
                Op::WaitTillMatch { argc } => {
                    let base = sp - argc as usize;
                    let matches: Box<[Value]> = stack[base..sp].into();
                    sp = base;
                    let (target, event) = event!(EVENT_WAITTILL);
                    break Exit::Step(Step::Suspend(Suspend::WaitTill {
                        target,
                        event,
                        binds: Box::new([]),
                        matches,
                    }));
                }
                // `notify` and `endon` take effect where they execute: an endon must be visible to
                // a notify a nested spawn fires later in the same step.
                Op::Notify { argc } => {
                    let base = sp - argc as usize;
                    sp = base;
                    let (target, event) = event!(EVENT_NOTIFY);
                    // A thread this step spawns after the notify neither dies by it nor wakes to it
                    // (`probe_endon_late`). A waiter only turns runnable; nothing runs here.
                    let args = &stack[base..base + argc as usize];
                    if let Err(e) = self.notify_from(thread_id, target, event, args, below) {
                        break Exit::ErrAt(e);
                    }
                }
                // Fused runs (`bytecode::fuse`): the fast path only when the whole run fits the
                // budget and cannot fail; else the first op alone, the rest from `at + 1`.
                Op::LoadLocal2(a, b) => {
                    push!(locals[a as usize]);
                    if left > 0 {
                        left -= 1;
                        push!(locals[b as usize]);
                        ip = at + 2;
                    }
                }
                Op::StoreLoad(a, b) => {
                    let v = pop!();
                    self.heap.share(v);
                    locals[a as usize] = v;
                    if left > 0 {
                        left -= 1;
                        push!(locals[b as usize]);
                        ip = at + 2;
                    }
                }
                Op::ReturnLocal(a) => {
                    if left > 0 {
                        left -= 1;
                        ip = at + 2;
                        break Exit::Return(locals[a as usize]);
                    }
                    push!(locals[a as usize]);
                }
                Op::LevelField(name) => {
                    if left > 0 {
                        left -= 1;
                        let v = if name == self.size_atom {
                            Value::Int(1)
                        } else {
                            self.heap.get_field(self.level, name)
                        };
                        push!(v);
                        ip = at + 2;
                    } else {
                        push!(Value::Struct(self.level));
                    }
                }
                Op::LocalField(a, name) => {
                    let obj = locals[a as usize];
                    match field_of!(obj, name) {
                        Some(v) if left > 0 => {
                            left -= 1;
                            push!(v);
                            ip = at + 2;
                        }
                        _ => push!(obj),
                    }
                }
                Op::IndexLocals(a, k) => {
                    match (locals[a as usize], array_key(locals[k as usize], index_min)) {
                        (Value::Array(id), Some(key)) if left >= 2 => {
                            left -= 2;
                            push!(self.heap.get_index(id, key));
                            ip = at + 3;
                        }
                        (obj, _) => push!(obj),
                    }
                }
                Op::IndexLocalsField(a, k, name) => {
                    let obj = locals[a as usize];
                    let v = match (obj, array_key(locals[k as usize], index_min)) {
                        (Value::Array(id), Some(key)) if left >= 3 => {
                            let elem = self.heap.get_index(id, key);
                            field_of!(elem, name)
                        }
                        _ => None,
                    };
                    match v {
                        Some(v) => {
                            left -= 3;
                            push!(v);
                            ip = at + 4;
                        }
                        None => push!(obj),
                    }
                }
                Op::LevelIndexField(f, k, name) => {
                    let v = match (
                        self.heap.get_field(self.level, f),
                        array_key(locals[k as usize], index_min),
                    ) {
                        (Value::Array(id), Some(key)) if left >= 4 => {
                            let elem = self.heap.get_index(id, key);
                            field_of!(elem, name)
                        }
                        _ => None,
                    };
                    match v {
                        Some(v) => {
                            left -= 4;
                            push!(v);
                            ip = at + 5;
                        }
                        None => push!(Value::Struct(self.level)),
                    }
                }
                Op::LtJumpIfFalse(to) => cmp_jump!(to, <),
                Op::GtJumpIfFalse(to) => cmp_jump!(to, >),
                Op::LeJumpIfFalse(to) => cmp_jump!(to, <=),
                Op::GeJumpIfFalse(to) => cmp_jump!(to, >=),
                Op::LtLocalJumpIfFalse(b, to) => operand_cmp_jump!(locals[b as usize], to, <),
                Op::GtLocalJumpIfFalse(b, to) => operand_cmp_jump!(locals[b as usize], to, >),
                Op::LtConstJumpIfFalse(c, to) => {
                    operand_cmp_jump!(func.consts[c as usize], to, <)
                }
                Op::GtConstJumpIfFalse(c, to) => {
                    operand_cmp_jump!(func.consts[c as usize], to, >)
                }
                Op::StoreLoad2(a, b, c) => {
                    let v = pop!();
                    self.heap.share(v);
                    locals[a as usize] = v;
                    if left >= 2 {
                        left -= 2;
                        push!(locals[b as usize]);
                        push!(locals[c as usize]);
                        ip = at + 3;
                    }
                }
                Op::IndexLocal(k) => {
                    match (stack[sp - 1], array_key(locals[k as usize], index_min)) {
                        (Value::Array(id), Some(key)) if left > 0 => {
                            left -= 1;
                            stack[sp - 1] = self.heap.get_index(id, key);
                            ip = at + 2;
                        }
                        _ => push!(locals[k as usize]),
                    }
                }
                Op::AddStore(a) => {
                    let y = pop!();
                    let x = pop!();
                    let v = match (x, y) {
                        (Value::Int(x), Value::Int(y)) => Value::Int(x.wrapping_add(y)),
                        (Value::Float(x), Value::Float(y)) => Value::Float(x + y),
                        _ => add!(x, y),
                    };
                    if left > 0 {
                        left -= 1;
                        self.heap.share(v);
                        locals[a as usize] = v;
                        ip = at + 2;
                    } else {
                        push!(v);
                    }
                }
                // `JumpIfFalse`'s reading of the left side, which a string
                // only fails as `not_of` does.
                Op::AndJump(to) | Op::OrJump(to) => {
                    let c = stack[sp - 1];
                    let not = match c {
                        Value::Int(i) => Some(i == 0),
                        _ => self.not_of(c).ok(),
                    };
                    let jump = match (op, not) {
                        (Op::AndJump(_), Some(not)) => Some(not),
                        (_, Some(not)) => Some(!not),
                        (_, None) => None,
                    };
                    match jump {
                        Some(true) if left >= 1 => {
                            left -= 1;
                            ip = to as usize;
                        }
                        Some(false) if left >= 2 => {
                            left -= 2;
                            sp -= 1;
                            ip = at + 3;
                        }
                        _ => push!(c),
                    }
                }
                Op::StepLtSize {
                    i,
                    c,
                    a,
                    body,
                    exit,
                    extra,
                } => {
                    let x = locals[i as usize];
                    let sum = match (x, func.consts[c as usize]) {
                        (Value::Int(x), Value::Int(y)) => Some(Value::Int(x.wrapping_add(y))),
                        (Value::Float(x), Value::Float(y)) => Some(Value::Float(x + y)),
                        _ => None,
                    };
                    match (sum, locals[a as usize]) {
                        // `AddConst`'s store, then `LtSizeJumpIfFalse` on it.
                        (Some(v), Value::Array(id)) if left >= u32::from(extra) => {
                            left -= u32::from(extra);
                            locals[i as usize] = v;
                            let n = Value::Int(self.heap.array_len(id) as i32);
                            let p = num_pair(v, n).expect("a number");
                            ip = if pair_cmp!(p, <) { body } else { exit } as usize;
                        }
                        _ => push!(x),
                    }
                }
                Op::LtLevelSizeJumpIfFalse { i, f, to } => {
                    let x = locals[i as usize];
                    match (x, self.heap.get_field(self.level, f)) {
                        (Value::Int(_) | Value::Float(_), Value::Array(id)) if left >= 5 => {
                            left -= 5;
                            let n = Value::Int(self.heap.array_len(id) as i32);
                            let p = num_pair(x, n).expect("a number");
                            ip = if pair_cmp!(p, <) { at + 6 } else { to as usize };
                        }
                        _ => push!(x),
                    }
                }
                Op::LtLocalConstJumpIfFalse { a, c, to } => {
                    let x = locals[a as usize];
                    match num_pair(x, func.consts[c as usize]) {
                        Some(p) if left >= 3 => {
                            left -= 3;
                            ip = if pair_cmp!(p, <) { at + 4 } else { to as usize };
                        }
                        _ => push!(x),
                    }
                }
                Op::SubLocals(a, b) => {
                    let x = locals[a as usize];
                    match eval_sub(x, locals[b as usize]) {
                        Ok(v) if left >= 2 => {
                            left -= 2;
                            push!(v);
                            ip = at + 3;
                        }
                        _ => push!(x),
                    }
                }
                Op::LtSizeJumpIfFalse { i, a, to } => {
                    let x = locals[i as usize];
                    match (x, locals[a as usize]) {
                        // `LoadField size`'s `Int`, then `Lt` through
                        // `numeric_cmp!`.
                        (Value::Int(_) | Value::Float(_), Value::Array(id)) if left >= 4 => {
                            left -= 4;
                            let n = Value::Int(self.heap.array_len(id) as i32);
                            let p = num_pair(x, n).expect("a number");
                            ip = if pair_cmp!(p, <) { at + 5 } else { to as usize };
                        }
                        _ => push!(x),
                    }
                }
                Op::AddConst { dst, src, c, to } => {
                    let x = locals[src as usize];
                    let sum = match (x, func.consts[c as usize]) {
                        (Value::Int(x), Value::Int(y)) => Some(Value::Int(x.wrapping_add(y))),
                        (Value::Float(x), Value::Float(y)) => Some(Value::Float(x + y)),
                        _ => None,
                    };
                    let run = if to.is_some() { 4 } else { 3 };
                    match sum {
                        // A number: `StoreLocal`'s `share` has nothing to do.
                        Some(v) if left >= run => {
                            left -= run;
                            locals[dst as usize] = v;
                            ip = match to {
                                Some(t) => t as usize,
                                None => at + 4,
                            };
                        }
                        _ => push!(x),
                    }
                }
                Op::EndOn => {
                    let (target, event) = event!(EVENT_ENDON);
                    // Under `call_now` there is no thread to register against.
                    if let Some(id) = thread_id
                        && let Some(idx) = self.thread_index(id)
                    {
                        self.threads[idx].endons.push((target, event, depth));
                        self.notify_index
                            .endons
                            .entry((target, event))
                            .or_default()
                            .push(id);
                        self.notify_index_pushed();
                    }
                }
            }

            // A fused op ran as many of `code`'s ops as it took budget.
            #[cfg(test)]
            {
                let ran = 1 + (dbg_left - left - nested_spent) as usize;
                // Along the run's path: a `Jump` inside it goes on at its
                // target.
                let (mut pc, mut effect) = (at, 0);
                for _ in 0..ran {
                    let (pop, push) = crate::bytecode::stack_effect(&code[pc]);
                    effect += push - pop;
                    pc = match code[pc] {
                        Op::Jump(t) => t as usize,
                        _ => pc + 1,
                    };
                }
                assert_eq!(
                    sp as i32,
                    base_sp as i32 + effect,
                    "stack_effect disagreement at {dbg_op_repr} (before {base_sp}, {ran} ops)"
                );
            }

            if spawned && self.was_killed(thread_id) {
                break Exit::Step(Step::Returned(Value::Undefined));
            }
        };
        *frame_ip = ip as u32;
        *frame_sp = sp as u32;
        *remaining = left;
        exit
    }

    /// An entity's field, `None` for a dead entity, through a `Cx` whose
    /// spawns go nowhere (see [`Spawns`]).
    #[inline(never)]
    fn entity_field(
        &mut self,
        host: &mut dyn Host,
        notifies: &mut Vec<(Target, Atom, Vec<Value>)>,
        field_spawns: &mut Vec<QueuedSpawn>,
        id: crate::value::EntId,
        name: Atom,
    ) -> Option<Value> {
        let mut cx = self.cx(notifies, field_spawns);
        let v = host.get_live_field(&mut cx, id, name);
        if let Some(v) = v {
            cx.heap.reach(v);
        }
        debug_assert!(
            field_spawns.is_empty(),
            "Cx::spawn is only honoured from a builtin"
        );
        v
    }

    /// Puts the running thread's frames, `below` and `func` at `ip` on top, under the thread it is
    /// about to run. Returns the length to cut `outer_frames` back to.
    fn push_outer(&mut self, below: &[Frame], func: &Function, ip: usize) -> usize {
        let outer = self.outer_frames.len();
        self.outer_frames.extend(below.iter().map(Frame::pos));
        self.outer_frames.push(CodePos {
            func: FuncRef {
                file: func.file,
                name: func.name,
            },
            ip: ip as u32,
        });
        outer
    }

    /// Runs the threads a builtin queued, each to its first suspend; whether any ran. `func` and
    /// `at` name the call, for an unknown function's error.
    #[inline(never)]
    fn run_builtin_spawns(
        &mut self,
        host: &mut dyn Host,
        func: &Function,
        at: usize,
        notifies: &mut Vec<(Target, Atom, Vec<Value>)>,
        pending_spawns: &mut Vec<QueuedSpawn>,
        field_spawns: &mut Vec<QueuedSpawn>,
    ) -> bool {
        let mut spawned = false;
        let mut queue = std::collections::VecDeque::from(std::mem::take(pending_spawns));
        while let Some(queued) = queue.pop_front() {
            let target = queued.func;
            match self.functions.get(&target).cloned() {
                Some(_) if self.outer_frames.len() >= MAX_FRAMES => {
                    self.record_spawn_error(func.error_at(at, ErrorKind::StackOverflow));
                }
                Some(f) => {
                    self.reach_all(queued.recv, &queued.args);
                    self.spawn(host, f, queued.recv, &queued.args);
                    spawned = true;
                }
                None => {
                    let kind = self.no_such_function("spawn of unknown function", target);
                    self.record_spawn_error(func.error_at(at, kind));
                }
            }
            if let Some(token) = queued.then {
                let mut cx = self.cx(notifies, field_spawns);
                host.spawn_returned(&mut cx, token);
                // The engine code after one `Scr_ExecEntThread` may start the next: those go ahead
                // of the rest of the queue.
                for next in field_spawns.drain(..).rev() {
                    queue.push_front(next);
                }
            }
        }
        spawned
    }

    /// [`Self::record_error`] for a thread a builtin queued that did not start: the call's own frame
    /// is already the last of `outer_frames`.
    fn record_spawn_error(&mut self, e: ScriptError) {
        let caller = self.outer_frames.pop();
        self.record_error(e, false, &[]);
        self.outer_frames.extend(caller);
    }

    fn no_such_function(&self, what: &str, target: FuncRef) -> ErrorKind {
        ErrorKind::Custom(format!(
            "{what} {}::{}",
            self.interner.resolve(target.file),
            self.interner.resolve(target.name)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vm::profile::VmProfile;
    use crate::vm::tests::{TestHost, call, vm_from};

    /// Runs `main` under `profile`, below developer 1 with `recover`, and
    /// renders what it returns.
    fn run_as(src: &str, profile: &VmProfile, recover: bool) -> Result<String, ErrorKind> {
        let mut vm = vm_from(src, profile);
        vm.set_recover_errors(recover);
        let v = call(&mut vm, &mut TestHost::default(), vec![]).map_err(|e| e.kind)?;
        Ok(match v {
            Value::String(a) => vm.interner().resolve(a).to_string(),
            n => format_number(n, vm.interner()).expect("a string or a number"),
        })
    }

    const SW: &str = r#"
sw(v)
{
    r = "none";
    switch (v)
    {
    case 1:
        r = "one";
        break;
    case 2:
        r = "two";
        break;
    case "a":
        r = "a";
        break;
    default:
        r = "default";
        break;
    }
    return r;
}
"#;

    /// 1.5b's `switch` on another type takes the step's last key, and before
    /// one matches nothing.
    #[test]
    fn a_float_switch_takes_the_last_key_on_1_5() {
        let last = format!(
            "main() {{ return sw(1.0) + sw(1) + sw(5.0) + sw(2) + sw((1, 2, 3)) + sw(level.unset); }}{SW}"
        );
        assert_eq!(
            run_as(&last, &VmProfile::COD1_15, false).as_deref(),
            Ok("defaultoneonetwotwotwo")
        );
    }

    /// Below developer 1 a switch on a bad key is skipped on 1.1d and UO and
    /// matches no case on CoD2 and CoD4 (`probe_switch` at `developer 0`).
    #[test]
    fn below_developer_1_a_bad_switch_skips_or_matches_none() {
        let src =
            format!("main() {{ return sw(1.5) + sw(level.unset) + sw(8388608) + sw(2); }}{SW}");
        for (p, want) in [
            (VmProfile::COD1, "nonenonenonetwo"),
            (VmProfile::COD1_UO, "nonenonenonetwo"),
            (VmProfile::COD2, "defaultdefaultdefaulttwo"),
            (VmProfile::COD4, "defaultdefaultdefaulttwo"),
        ] {
            assert_eq!(run_as(&src, &p, true).as_deref(), Ok(want), "{p:?}");
        }
    }

    /// Against the same script with `Prepared::fast` left empty.
    #[test]
    fn fused_runs_answer_as_their_ops_at_every_budget() {
        let src = r#"
main()
{
    a = [];
    for ( i = 0; i < 4; i++ )
        a[i] = i * 2;
    c = [];
    for ( f = 0.5; f < a.size; f += 1.0 )
        c[c.size] = f;
    a[a.size] = c[1];
    j = 0;
    j += 0.5;
    level.x = 3;
    b[0] = level;
    m["k"] = 7;
    k = "k";
    t = 0;
    for ( i = 0; i < a.size; i++ )
    {
        x = a[i];
        y = b[0].x;
        z = m[k];
        if ( x > 2 )
            t += double( z );
        if ( x <= 1.5 )
            t += level.x;
        if ( y >= 3 )
            t += pick( x, y );
    }
    record( t, x, y, z );
    w = 3;
    while ( w >= 0 )
        w -= 1;
    level.arr = a;
    n = "s" + w;
    for ( i = 0; i < 6; i++ )
    {
        e = level.arr[i];
        q = e + 1;
        if ( e < 3 && q > 1 || e > 5 )
            t += 1;
        if ( e > 2 )
            t += e;
        if ( q < t )
            t += 1;
        if ( isdefined( e ) || n )
            t += 2;
    }
    level.arr2 = b;
    for ( i = 0; i < 3; i++ )
    {
        g = level.arr2[i].x;
        record( g );
    }
    g = 1;
    for ( i = 0; i < level.arr.size; i++ )
    {
        if ( i > 100 )
            g = 0;
        d = i - g;
        if ( d < 3 )
            continue;
        g += d;
    }
    record( g, d );
    for ( k = 0.5; k < c.size; k += 1 )
        t += k;
    record( t, k );
    if ( i < "x" )
        t += 100;
    u = m[nope];
    t += b[0].nope.size;
    return t + j + w;
}

pick( p, q )
{
    r = p;
    s = q;
    if ( r < s )
        return r;
    return s;
}
"#;
        let outcome = |budget: u32, fused: bool, recover: bool| {
            let mut vm = vm_from(src, &VmProfile::COD1);
            if !fused {
                for f in vm.functions.values_mut() {
                    Rc::get_mut(f).unwrap().prepared.fast.clear();
                }
            }
            vm.set_budget(budget);
            vm.set_recover_errors(recover);
            let mut host = TestHost::default();
            let r = call(&mut vm, &mut host, vec![]);
            let x = vm.interner.intern_folded("x");
            format!(
                "{r:?} {:?} {:?}",
                host.calls,
                vm.heap.get_field(vm.level, x)
            )
        };
        let mut finished = false;
        for budget in 1..2000 {
            for recover in [false, true] {
                let want = outcome(budget, false, recover);
                assert_eq!(outcome(budget, true, recover), want, "budget {budget}");
                finished |= recover && !want.contains("Budget");
            }
            if finished {
                break;
            }
        }
        assert!(finished, "the script ran out of budget throughout");
    }
}
