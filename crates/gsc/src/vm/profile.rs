//! What one game's VM does differently: the compiler's dialect and the scheduling rules
//! (`Vm::apply_profile`). The host chooses; the VM only reads the flags.

use crate::Dialect;

/// `|a - b| < 1e-6` as floats, the difference rounded one of two ways
/// (cod11-gsc-object-model.md 9.3.1). A NaN difference is never equal; [`VmProfile::nan_ne`] says
/// what `!=` reads then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumberEq {
    /// The difference stays on the x87 stack at 80 bits (1.1d).
    Kept,
    /// The difference is stored as a float first (1.5b, UO, CoD2, CoD4).
    Stored,
}

/// Which pairs `==` and `!=` take beside two values of one type and an int beside a float, live
/// (`probe_undef_ops` 117 to 167); any other raises `pair has unmatching types`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EqPairs {
    /// A string beside a number or a vector compares as text; two functions are an error (the CoD1
    /// games).
    Text,
    /// No more, and an array beside no value, itself included (CoD2).
    OneType,
    /// A number beside a vector stands for each component (CoD4).
    Spread,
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
    /// A thread an `endon` ends during a nested spawn stops at once (cod2-protocol.md 16.6); else
    /// it runs on to its next suspend (cod11-gsc-language.md section 10).
    pub kill_mid_step: bool,
    /// `x = thread f()` reads what `f` returned without suspending (cod2-protocol.md 15.7), else
    /// undefined (1.1 not measured).
    pub thread_returns: bool,
    /// A `wait` counts whole server frames, its seconds times 20 rounded half up, at least one but
    /// for `wait 0` (cod4-gsc.md 4); else milliseconds.
    pub frame_waits: bool,
    /// An `endon` belongs to the call that ran it: a return drops it, and its notify ends that call
    /// alone (cod4-gsc.md 4.2); else it ends the thread.
    pub endons_end_with_call: bool,
    /// The script error function warns and returns, so an op on a wrong type raises nothing and
    /// goes on at any `developer`, where its server survives that (`probe_undef_ops`,
    /// cod11-gsc-language.md 9.1.2).
    pub errors_return: bool,
    /// A script function runs on a freed entity and on an array (here with no `self`); else each
    /// `is not an object` (`probe_undef_ops`).
    pub loose_receivers: bool,
    /// A freed entity is script's `removed entity`: its fields read undefined and raise nothing,
    /// and its own threads run on; else the read raises and the threads end. Retail CoD2 does it
    /// too, vcod's does not yet (cod4-gsc.md 11.1).
    pub removed_entities: bool,
    /// How `==`, `!=` and `waittillmatch` round the difference of two numbers
    /// (live, `probe_eq_tol`).
    pub number_eq: NumberEq,
    /// The pairs `==`, `!=` and `waittillmatch` take.
    pub eq_pairs: EqPairs,
    /// `!=` holds when the difference of two numbers is NaN, as `!(a == b)`
    /// does; else it is an ordered `|a - b| >= 1e-6` (live, `probe_nan`).
    pub nan_ne: bool,
    /// A `switch` on a float, a vector or undefined (live, `probe_switch`).
    pub switch_other: SwitchOther,
    /// The lowest int an array key and a `switch` take, up to [`INDEX_MAX`]; one outside raises
    /// `array index %d out of range` (`switch index`, which then goes as [`Self::switch_other`]
    /// does; 1.5b's `switch` checks none).
    pub index_min: i32,
}

/// The highest int an array key and a `switch` take on every build.
pub const INDEX_MAX: i32 = 0x7f_ffff;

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
        errors_return: false,
        loose_receivers: false,
        removed_entities: false,
        number_eq: NumberEq::Kept,
        eq_pairs: EqPairs::Text,
        nan_ne: false,
        switch_other: SwitchOther::ErrorSkips,
        index_min: -0x7e_0000,
    };

    /// CoD 1.5: 1.1's rules but for its script errors, its `==` and its
    /// `switch` on another type.
    pub const COD1_15: VmProfile = VmProfile {
        errors_return: true,
        number_eq: NumberEq::Stored,
        switch_other: SwitchOther::LastKey,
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
        errors_return: false,
        loose_receivers: true,
        removed_entities: false,
        number_eq: NumberEq::Stored,
        eq_pairs: EqPairs::OneType,
        nan_ne: true,
        switch_other: SwitchOther::ErrorNoMatch,
        index_min: -0x7e_0002,
    };

    /// CoD2's rules until a retail probe says otherwise (docs/research/cod4-gsc.md 4), but for the
    /// frame-counted `wait`, the call-scoped `endon`, `removed entity` and a vector's `==`.
    pub const COD4: VmProfile = VmProfile {
        dialect: Dialect::Cod4,
        frame_waits: true,
        endons_end_with_call: true,
        removed_entities: true,
        eq_pairs: EqPairs::Spread,
        index_min: -0x7e_8000,
        ..VmProfile::COD2
    };
}

impl super::Vm {
    /// Sets every rule `p` names. The dialect is the loader's, not the VM's.
    pub fn apply_profile(&mut self, p: &VmProfile) {
        self.interner.vectors_g = p.vectors_g;
        self.interner.string_numbers = !p.dialect.cod2_family();
        self.rules = *p;
    }
}
