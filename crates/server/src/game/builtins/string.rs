//! The string functions CoD2 added and CoD4 kept (cod2-gsc-diff.md 1.5).

use super::args::string;
use super::{Recv, Ret};
use crate::game::host::GameHost;
use vcod_gsc::{Cx, ErrorKind, Value};

pub fn is_string(_: &mut GameHost, _: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    Ok(Value::Int(
        matches!(a.first(), Some(Value::String(_))) as i32
    ))
}

pub fn to_lower(_: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let s = string(cx, a.first(), "toLower takes a string")?.to_ascii_lowercase();
    Ok(Value::String(cx.intern_exact(&s)))
}

/// `strTok(s, delimiters)`: the runs between any of the delimiter
/// characters, empty runs dropped.
pub fn str_tok(_: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let s = string(cx, a.first(), "strTok takes two strings")?.into_owned();
    let d = string(cx, a.get(1), "strTok takes two strings")?.into_owned();
    let out = cx.new_array();
    for (i, t) in s
        .split(|c| d.contains(c))
        .filter(|t| !t.is_empty())
        .enumerate()
    {
        let v = Value::String(cx.intern_exact(t));
        cx.set_index(out, vcod_gsc::ArrayKey::Int(i as i32), v);
    }
    Ok(Value::Array(out))
}

pub fn is_substr(_: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let s = string(cx, a.first(), "isSubStr takes two strings")?;
    let sub = string(cx, a.get(1), "isSubStr takes two strings")?;
    Ok(Value::Int(s.contains(&*sub) as i32))
}

/// `getSubStr(s, start[, end])`: bytes `start..end`, clamped to the string.
pub fn get_substr(_: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let s = string(cx, a.first(), "getSubStr takes a string")?;
    let idx = |v: Option<&Value>, default: usize| match v {
        None => Ok(default),
        Some(&Value::Int(i)) => Ok(i.max(0) as usize),
        _ => Err(ErrorKind::BadType("getSubStr takes int bounds")),
    };
    let (start, end) = (idx(a.get(1), 0)?, idx(a.get(2), usize::MAX)?);
    let text = vcod_common::text::byte_slice(&s, start, end).to_string();
    Ok(Value::String(cx.intern_exact(&text)))
}
