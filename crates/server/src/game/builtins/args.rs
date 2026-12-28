//! Argument readers every builtin family shares, and the do-nothing
//! handler. Each takes the usage text its error carries; which builtin
//! truncates a float and which refuses one stays with the caller.

use std::borrow::Cow;

use glam::Vec3;
use vcod_gsc::{Cx, ErrorKind, Value};

use super::{Recv, Ret};
use crate::game::host::GameHost;

pub fn as_vector(v: &Value) -> Option<Vec3> {
    match *v {
        Value::Vector(v) => Some(Vec3::from(v)),
        _ => None,
    }
}

/// [`Cx::as_float`], or `BadType(usage)`.
pub fn float(cx: &Cx, v: Option<&Value>, usage: &'static str) -> Result<f32, ErrorKind> {
    v.and_then(|v| cx.as_float(*v))
        .ok_or(ErrorKind::BadType(usage))
}

/// A number widened to f64 without passing through f32: a large int keeps
/// every bit.
pub fn double(cx: &Cx, v: Option<&Value>, usage: &'static str) -> Result<f64, ErrorKind> {
    match v {
        Some(&Value::Int(i)) => Ok(f64::from(i)),
        _ => float(cx, v, usage).map(f64::from),
    }
}

/// [`Cx::as_int`], or `BadType(usage)`.
pub fn int(cx: &Cx, v: Option<&Value>, usage: &'static str) -> Result<i32, ErrorKind> {
    v.and_then(|v| cx.as_int(*v))
        .ok_or(ErrorKind::BadType(usage))
}

pub fn vector(v: Option<&Value>, usage: &'static str) -> Result<Vec3, ErrorKind> {
    v.and_then(as_vector).ok_or(ErrorKind::BadType(usage))
}

/// [`Cx::as_string`], or `BadType(usage)`.
pub fn string<'a>(
    cx: &'a Cx,
    v: Option<&Value>,
    usage: &'static str,
) -> Result<Cow<'a, str>, ErrorKind> {
    v.and_then(|v| cx.as_string(*v))
        .ok_or(ErrorKind::BadType(usage))
}

/// [`string`] that takes a localized string too.
pub fn string_or_localized(
    cx: &Cx,
    v: Option<&Value>,
    usage: &'static str,
) -> Result<String, ErrorKind> {
    v.and_then(|v| cx.format_number(*v))
        .ok_or(ErrorKind::BadType(usage))
}

/// A builtin with nothing for the server to do; each table row says why.
pub fn noop(_: &mut GameHost, _: &mut Cx, _: Recv, _: &[Value]) -> Ret {
    Ok(Value::Undefined)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `probe_string_args` has the strings that CoD1 takes. CoD2 and CoD4 refuse each
    /// (`type %s is not a float`).
    #[test]
    fn arguments_read_as_scr_get_float_int_and_string() {
        use crate::game::profile::{COD1_11, COD2, COD4};
        let mut vm = vcod_gsc::Vm::new();
        for (game, takes) in [(&COD1_11, true), (&COD2, false), (&COD4, false)] {
            vm.apply_profile(&game.vm);
            vm.with_cx(|cx| {
                assert_eq!(cx.as_float(Value::Int(3)), Some(3.0));
                assert_eq!(cx.as_int(Value::Float(-2.9)), Some(-2));
                assert_eq!(cx.as_int(Value::Undefined), None);
                let whole = Some(&Value::Int(16_777_217));
                assert_eq!(double(cx, whole, "u"), Ok(16_777_217.0));
                assert_eq!(float(cx, None, "u"), Err(ErrorKind::BadType("u")));
                let two = Value::String(cx.intern_exact("2.5"));
                assert_eq!(cx.as_float(two), takes.then_some(2.5), "{:?}", game.game);
                assert_eq!(cx.as_int(two), takes.then_some(2), "{:?}", game.game);
                assert_eq!(
                    cx.as_bool(two).ok(),
                    takes.then_some(true),
                    "{:?}",
                    game.game
                );
                assert_eq!(cx.as_string(Value::Float(2.5)).as_deref(), Some("2.5"));
                let key = Value::Localized(cx.intern_exact("KEY"));
                assert_eq!(
                    (cx.as_string(key), cx.as_string(Value::Undefined)),
                    (None, None)
                );
                let word = Value::String(cx.intern_exact("abc"));
                assert_eq!((cx.as_float(word), cx.as_int(word)), (None, None));
            });
        }
    }
}
