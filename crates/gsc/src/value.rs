//! Script values. gsc is dynamically typed; every slot holds one of these.

use crate::atom::{Atom, Interner};
use crate::vm::ErrorKind;

/// A host object: `.0` is its slot number, `.1` the generation the host
/// stamped the slot with when it handed this handle out. A host bumps a
/// slot's generation when it frees the object, so a handle kept past the
/// free never equals, and never reaches, whatever takes the slot next; it
/// only equals copies of itself, which is what retail's dead entity does
/// (tests/fixtures/semantics/retail-captures.txt, `# probe_stale_handle`).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct EntId(pub u32, pub u32);
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct StructId(pub u32);
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ArrayId(pub u32);

/// A script function, identified by its interned canonical file path and
/// name. Both halves are folded, so `MAIN` and `main` are one function.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct FuncRef {
    pub file: Atom,
    pub name: Atom,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Value {
    Undefined,
    Int(i32),
    Float(f32),
    String(Atom),
    /// `&"KEY"`, resolved by the client, opaque here.
    Localized(Atom),
    Vector([f32; 3]),
    Entity(EntId),
    Struct(StructId),
    Array(ArrayId),
    Function(FuncRef),
    /// `%anim_name`. Parsed and carried; the MP scripts never read one back.
    Anim(Atom),
}

impl Value {
    /// The type as retail's errors name it (the table at cod_lnxded
    /// 0x80e3180, CoDMP.exe 1.1 0x5757c8, cod2_lnxded 0x817d960).
    pub fn type_name(self) -> &'static str {
        match self {
            Value::Undefined => "undefined",
            Value::Int(_) => "int",
            Value::Float(_) => "float",
            Value::String(_) => "string",
            Value::Localized(_) => "localized string",
            Value::Vector(_) => "vector",
            Value::Entity(_) | Value::Struct(_) | Value::Array(_) => "object",
            Value::Function(_) => "function",
            Value::Anim(_) => "animation",
        }
    }

    /// [`Self::type_name`], but an object by what it is, as retail's
    /// `%s is not an array` and `%s is not an object` name it.
    pub fn object_name(self) -> &'static str {
        match self {
            Value::Entity(_) => "entity",
            Value::Struct(_) => "struct",
            Value::Array(_) => "array",
            v => v.type_name(),
        }
    }

    /// A number's boolean reading. The interpreter reads a numeric string
    /// itself (`interp::not_of`).
    pub fn as_bool(self) -> Result<bool, ErrorKind> {
        match self {
            Value::Int(i) => Ok(i != 0),
            Value::Float(f) => Ok(f != 0.0),
            v => Err(ErrorKind::Custom(format!(
                "cannot cast {} to bool",
                v.type_name()
            ))),
        }
    }
}

/// How a value reads when concatenated onto a string or compared against
/// one. Measured against retail in
/// tests/fixtures/semantics/retail-captures.txt (`# probe_concat`,
/// `# probe_concat_vec`); CoD2's vector form is its `SL_GetStringForVector`
/// (lnxded 0x8079f00, `(%g, %g, %g)`), which the combat captures' `PROBE`
/// lines print (cod2-gsc-diff.md). `None` for a value retail refuses to render,
/// which the caller turns into an error.
pub fn format_number(v: Value, interner: &Interner) -> Option<String> {
    match v {
        Value::Int(i) => Some(i.to_string()),
        Value::Float(f) => Some(format_g(f)),
        Value::String(a) | Value::Localized(a) => Some(interner.resolve(a).to_string()),
        Value::Vector(v) if interner.vectors_g => Some(format!(
            "({}, {}, {})",
            format_g(v[0]),
            format_g(v[1]),
            format_g(v[2])
        )),
        Value::Vector(v) => Some(format!("({:.2}, {:.2}, {:.2})", v[0], v[1], v[2])),
        _ => None,
    }
}

/// C's `%g` with the default precision of 6, the exponent form included:
/// `1e-05`, `1.23457e+06` (`probe_concat_exp`). The mantissa rounds to six
/// significant digits before the exponent is chosen, so 999999.5 is `1e+06`.
pub fn format_g(f: f32) -> String {
    if !f.is_finite() {
        return format!("{f}");
    }
    if f == 0.0 {
        return "0".to_string();
    }
    // Retail formats the float widened to a double; `{:e}` at precision 5
    // gives `%e`'s rounding, and its exponent is the one `%g` tests.
    let d = f as f64;
    let e = format!("{d:.5e}");
    let (mantissa, exp) = e.split_once('e').expect("{:e} always has an exponent");
    let exp: i32 = exp.parse().expect("{:e} exponent is an integer");
    let trim = |s: &str| {
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            s.to_string()
        }
    };
    if !(-4..6).contains(&exp) {
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{}e{sign}{:02}", trim(mantissa), exp.abs())
    } else {
        trim(&format!("{:.*}", (5 - exp) as usize, d))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Retail gives a boolean reading to numbers and nothing else; every
    /// other type is a fatal `cannot cast X to bool`
    /// (tests/fixtures/semantics/retail-captures.txt, the `# probe_truthy*`
    /// groups).
    #[test]
    fn only_numbers_have_a_boolean_reading() {
        assert_eq!(Value::Int(0).as_bool(), Ok(false));
        assert_eq!(Value::Int(1).as_bool(), Ok(true));
        assert_eq!(Value::Int(-1).as_bool(), Ok(true));
        assert_eq!(Value::Float(0.0).as_bool(), Ok(false));
        // IEEE `-0.0 == 0.0`, so negative zero is false too.
        assert_eq!(Value::Float(-0.0).as_bool(), Ok(false));
        assert_eq!(Value::Float(0.5).as_bool(), Ok(true));
        // NAN compares unequal to everything, including 0.0, so it reads true.
        assert_eq!(Value::Float(f32::NAN).as_bool(), Ok(true));

        let mut i = Interner::default();
        assert!(Value::String(i.intern_exact("")).as_bool().is_err());
        assert!(Value::String(i.intern_exact("a")).as_bool().is_err());
        assert!(Value::Undefined.as_bool().is_err());
        assert!(Value::Vector([0.0, 0.0, 0.0]).as_bool().is_err());
        assert!(Value::Vector([1.0, 0.0, 0.0]).as_bool().is_err());
        assert!(Value::Entity(EntId(0, 0)).as_bool().is_err());
    }

    /// Every value in tests/fixtures/semantics/retail-captures.txt's
    /// `# probe_concat` and `# probe_concat_vec` groups.
    #[test]
    fn numbers_render_the_way_retail_renders_them() {
        let i = Interner::default();
        let g = |v| format_number(v, &i).unwrap();
        assert_eq!(g(Value::Int(5)), "5");
        assert_eq!(g(Value::Int(-5)), "-5");
        assert_eq!(g(Value::Int(1000000)), "1000000");
        assert_eq!(g(Value::Float(0.5)), "0.5");
        assert_eq!(g(Value::Float(2.0)), "2");
        assert_eq!(g(Value::Float(0.8)), "0.8");
        assert_eq!(g(Value::Float(1.0 / 3.0)), "0.333333");
        assert_eq!(g(Value::Vector([1.0, 2.0, 3.0])), "(1.00, 2.00, 3.00)");
        assert_eq!(format_number(Value::Undefined, &i), None);
    }

    /// The edges either side of the measured values: six significant
    /// digits, a dropped trailing point, and the sign carried through.
    #[test]
    fn format_g_rounds_to_six_significant_digits() {
        let i = Interner::default();
        let g = |v| format_number(v, &i).unwrap();
        assert_eq!(g(Value::Float(0.0)), "0");
        assert_eq!(g(Value::Float(-0.5)), "-0.5");
        assert_eq!(g(Value::Float(123456.7)), "123457");
        assert_eq!(g(Value::Float(1.5)), "1.5");
        assert_eq!(g(Value::Float(0.00001)), "1e-05");
        assert_eq!(g(Value::Float(1234567.0)), "1.23457e+06");
        assert_eq!(g(Value::Float(999999.0)), "999999");
        assert_eq!(g(Value::Float(0.0001)), "0.0001");
    }
}
