//! What one game's VM does differently: the compiler's dialect and the
//! scheduling rules the host sets once a level loads (`Vm::apply_profile`).
//! The host owns the choice; the VM only reads the flags.

use crate::Dialect;

/// How `==` and `!=` test two numbers: `|a - b| < 1e-6` as floats, the
/// difference rounded one of two ways (cod11-gsc-object-model.md 9.3.1).
/// A NaN difference is never equal; [`VmProfile::nan_ne`] says what `!=`
/// reads then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumberEq {
    /// The difference stays on the x87 stack at 80 bits (1.1d).
    Kept,
    /// The difference is stored as a float first (1.5b, UO, CoD2, CoD4).
    Stored,
}

/// What a `switch` on a value other than an int or a string does
/// (cod11-gsc-object-model.md 9.3.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchOther {
    /// `cannot switch on <type>`; below developer 1 the switch is skipped
    /// whole (1.1d, UO).
    ErrorSkips,
    /// `cannot switch on <type>`; below developer 1 no case matches, so
    /// `default` runs (CoD2, CoD4).
    ErrorNoMatch,
    /// No error: the switch takes the key of the thread step's last
    /// switch, and before one matches no case (1.5b).
    LastKey,
}

/// One game's VM rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VmProfile {
    /// The compiler front end the level's scripts go through.
    pub dialect: Dialect,
    /// A vector prints with `g` formatting (`Interner::vectors_g`).
    pub vectors_g: bool,
    /// The waiter whose `waittill` parked last resumes first; else they
    /// resume in start order. Live on mp_toujane (cod2-protocol.md 15.5).
    pub newest_waiter_first: bool,
    /// A thread an `endon` ends while it waits on a nested spawn runs no
    /// further instruction (retail's stock tdm, cod2-protocol.md 16.6); else
    /// it runs on to its next suspend (cod11-gsc-language.md section 10).
    pub kill_mid_step: bool,
    /// `x = thread f()` reads what `f` returned when it ran to its end
    /// without suspending (live on 1.3, cod2-protocol.md 15.7), else
    /// undefined (1.1 not measured).
    pub thread_returns: bool,
    /// A `wait` counts whole server frames, its seconds times 20 rounded half
    /// up, one at least but for `wait 0` (live on 1.7, cod4-gsc.md 4); else
    /// milliseconds.
    pub frame_waits: bool,
    /// An `endon` belongs to the call that ran it: a return drops it, and its
    /// notify ends that call alone, the caller running on (cod4-gsc.md 4.2);
    /// else it ends the thread.
    pub endons_end_with_call: bool,
    /// A bracket read on a struct reads undefined instead of failing (live,
    /// `probe_level_bracket_read`, cod11-gsc-language.md "Why: the compiler
    /// types the bare globals").
    pub struct_index_reads_undefined: bool,
    /// How `==`, `!=` and `waittillmatch` round the difference of two numbers
    /// (live, `probe_eq_tol`).
    pub number_eq: NumberEq,
    /// `!=` holds when the difference of two numbers is NaN, as `!(a == b)`
    /// does; else it is an ordered `|a - b| >= 1e-6` (live, `probe_nan`).
    pub nan_ne: bool,
    /// A `switch` on a float, a vector or undefined (live, `probe_switch`).
    pub switch_other: SwitchOther,
    /// The lowest int a `switch` takes; the highest is [`SWITCH_INDEX_MAX`].
    /// An int outside raises `switch index %d out of range`, and then goes as
    /// [`Self::switch_other`] does. `None`: no check (1.5b).
    pub switch_index_min: Option<i32>,
}

/// The highest int key a `switch` takes on every build that checks.
pub const SWITCH_INDEX_MAX: i32 = 0x7f_ffff;

impl VmProfile {
    /// CoD 1.1.
    pub const COD1: VmProfile = VmProfile {
        dialect: Dialect::Cod1,
        vectors_g: false,
        newest_waiter_first: false,
        kill_mid_step: false,
        thread_returns: false,
        frame_waits: false,
        endons_end_with_call: false,
        struct_index_reads_undefined: false,
        number_eq: NumberEq::Kept,
        nan_ne: false,
        switch_other: SwitchOther::ErrorSkips,
        switch_index_min: Some(-0x7e_0000),
    };

    /// CoD 1.5: 1.1's rules but for its bracket read on a struct, its `==`
    /// and its `switch` on another type.
    pub const COD1_15: VmProfile = VmProfile {
        struct_index_reads_undefined: true,
        number_eq: NumberEq::Stored,
        switch_other: SwitchOther::LastKey,
        switch_index_min: None,
        ..VmProfile::COD1
    };

    /// United Offensive 1.51: 1.1's rules but for its `==`.
    pub const COD1_UO: VmProfile = VmProfile {
        number_eq: NumberEq::Stored,
        ..VmProfile::COD1
    };

    /// CoD2 1.3 (docs/research/cod2-gsc-diff.md).
    pub const COD2: VmProfile = VmProfile {
        dialect: Dialect::Cod2,
        vectors_g: true,
        newest_waiter_first: true,
        kill_mid_step: true,
        thread_returns: true,
        frame_waits: false,
        endons_end_with_call: false,
        struct_index_reads_undefined: false,
        number_eq: NumberEq::Stored,
        nan_ne: true,
        switch_other: SwitchOther::ErrorNoMatch,
        switch_index_min: Some(-0x7e_0002),
    };

    /// CoD4 1.7: CoD2's rules until a retail probe says otherwise
    /// (docs/research/cod4-gsc.md 4), but for its frame-counted `wait` and
    /// its call-scoped `endon`.
    pub const COD4: VmProfile = VmProfile {
        dialect: Dialect::Cod4,
        frame_waits: true,
        endons_end_with_call: true,
        switch_index_min: Some(-0x7e_8000),
        ..VmProfile::COD2
    };
}

impl super::Vm {
    /// Sets every rule `p` names. The dialect is the loader's, not the VM's.
    pub fn apply_profile(&mut self, p: &VmProfile) {
        self.interner.vectors_g = p.vectors_g;
        self.rules = *p;
    }
}
