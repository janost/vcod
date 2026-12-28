//! The parsed shape of a script file. Names stay as source text here;
//! interning happens during compilation.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BinOp {
    Add,
    Sub,
    /// `x++` and `x--`, the right side 1. Integer only.
    Inc,
    Dec,
    Mul,
    Div,
    Mod,
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
    And,
    Or,
    /// Binary `&`, `|` and `^`. Integer only.
    BitAnd,
    BitOr,
    BitXor,
    /// `<<` and `>>`. Integer only.
    Shl,
    Shr,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cast {
    Bool,
    Int,
    Float,
    String,
}

impl Cast {
    pub const ALL: [Cast; 4] = [Cast::Bool, Cast::Int, Cast::Float, Cast::String];

    /// The cast as the source spells it.
    pub fn token(self) -> &'static str {
        match self {
            Cast::Bool => "(bool)",
            Cast::Int => "(int)",
            Cast::Float => "(float)",
            Cast::String => "(string)",
        }
    }
}

/// A token's place in its file: 1-based line, 0-based byte column.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
pub struct Pos {
    pub line: u32,
    pub col: u32,
}

/// What a call names. `Name` is resolved at compile time against the file's
/// own functions first, then the builtin table, which is the engine's rule.
#[derive(Clone, PartialEq, Debug)]
pub enum CallTarget {
    Name(String),
    Path { file: String, name: String },
    Deref(Box<Expr>),
}

/// `at` is where retail's caret goes for the value (cod11-gsc-language.md 9.1.1): a field's name, a
/// binary operator, the right side of `&&` and `||`, a call's name (a path's first segment, a
/// `[[ ]]` pointer's closing name), else the first token.
#[derive(Clone, PartialEq, Debug)]
pub struct Expr {
    pub at: Pos,
    pub kind: ExprKind,
}

#[derive(Clone, PartialEq, Debug)]
pub enum ExprKind {
    Undefined,
    Int(i32),
    Float(f32),
    Str(String),
    Localized(String),
    Anim(String),
    /// Bare `#animtree`, no parens: the tree name set by an earlier
    /// `#using_animtree("name");` in this file, read back in expression
    /// position, e.g. `self UseAnimTree(#animtree);`.
    AnimtreeRef,
    VectorLit(Box<Expr>, Box<Expr>, Box<Expr>),
    EmptyArray,
    Local(String),
    SelfRef,
    LevelRef,
    GameRef,
    AnimRef,
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    /// A function pointer value. `file` is empty for a bare `::name`
    /// pointer, resolved against this file's own functions first, same
    /// rule as `CallTarget::Name`.
    FuncRef {
        file: String,
        name: String,
    },
    Call {
        recv: Option<Box<Expr>>,
        target: CallTarget,
        args: Vec<Expr>,
        threaded: bool,
    },
    Bin(BinOp, Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    /// `~x`. Integer only.
    BitNot(Box<Expr>),
    Cast(Cast, Box<Expr>),
}

/// `default` keeps its place among the arms: a subject that matches nothing enters there and falls
/// through as from a `case`.
#[derive(Clone, PartialEq, Debug)]
pub enum ArmLabel {
    Case(Expr),
    Default,
}

#[derive(Clone, PartialEq, Debug)]
pub struct SwitchArm {
    /// The `case` or `default`.
    pub at: Pos,
    pub label: ArmLabel,
    /// Empty when this case falls through to the next.
    pub body: Vec<Stmt>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Stmt {
    /// The first token's, where a frame waiting in a `wait` points.
    pub at: Pos,
    pub kind: StmtKind,
}

#[derive(Clone, PartialEq, Debug)]
pub enum StmtKind {
    Expr(Expr),
    /// `target = value`. `target` is a `Local`, `Field` or `Index`.
    Assign {
        target: Expr,
        value: Expr,
    },
    If {
        cond: Expr,
        then: Vec<Stmt>,
        otherwise: Option<Vec<Stmt>>,
    },
    While {
        cond: Expr,
        body: Vec<Stmt>,
    },
    /// `do { ... } while (cond);`. One occurrence in the whole corpus,
    /// `animscripts/predict.gsc`, and it still has to parse.
    DoWhile {
        body: Vec<Stmt>,
        cond: Expr,
    },
    For {
        init: Option<Box<Stmt>>,
        cond: Option<Expr>,
        step: Option<Box<Stmt>>,
        body: Vec<Stmt>,
    },
    /// Arms in source order; `default` is one of them (`ArmLabel::Default`),
    /// not a separate field, because its lexical position matters.
    Switch {
        subject: Expr,
        /// What stands before the first label: compiled and never run, on CoD1 alone.
        lead: Vec<Stmt>,
        arms: Vec<SwitchArm>,
    },
    Return(Option<Expr>),
    Break,
    Continue,
    /// `wait <expr>;`, seconds.
    Wait(Expr),
    /// `waittillframeend;`, CoD2 only: resumes after every thread due this
    /// frame (cod2-gsc-diff.md 3.2).
    WaitTillFrameEnd,
}

#[derive(Clone, PartialEq, Debug)]
pub struct FuncDef {
    pub name: String,
    pub params: Vec<String>,
    pub body: Vec<Stmt>,
    pub at: Pos,
}

/// `#include path;`, CoD2 only. `path` is canonical (`crate::canonical`).
#[derive(Clone, PartialEq, Debug)]
pub struct Include {
    pub path: String,
    pub at: Pos,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct File {
    pub animtrees: Vec<String>,
    pub includes: Vec<Include>,
    pub funcs: Vec<FuncDef>,
}
