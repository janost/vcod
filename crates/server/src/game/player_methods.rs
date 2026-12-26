//! A game's table of what each script method does to the player it is
//! called on: the runner `cod2_methods` and `cod4::methods` share. A name
//! with a handler that writes what no level reads runs clean everywhere
//! else, so each row asks the playerstate, the body or the commands a
//! client is sent.

use std::collections::BTreeSet;

use vcod_gsc::Value;

use crate::game::script::ScriptRuntime;

/// A level with clients 0 and 1 playing.
pub(crate) trait Players {
    fn rt(&mut self) -> &mut ScriptRuntime;
    /// One frame, client 0 holding `keys`.
    fn frame(&mut self, keys: i32);
}

/// What a row's `see` reads once its line has run.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Want {
    /// This, and something else before.
    Is(i32),
    /// This much more than before.
    By(i32),
    /// Not what it was.
    Moves,
}

/// `method`: the gsc `line` that calls it on client 0, the keys he holds,
/// and what `see` reads after a frame.
pub(crate) struct Row<L> {
    pub method: &'static str,
    pub line: &'static str,
    pub keys: i32,
    pub see: fn(&mut L) -> i32,
    pub want: Want,
}

/// The table's rows: `method [keys]: "line" => see, want;`, no keys for none.
macro_rules! rows {
    ($($method:ident $([$keys:expr])?: $line:literal => $see:expr, $want:expr;)*) => {
        &[$($crate::game::player_methods::Row {
            method: stringify!($method),
            line: $line,
            keys: 0 $(+ $keys as i32)?,
            see: $see,
            want: $want,
        }),*]
    };
}
pub(crate) use rows;

/// The value a row's line left in `level.r`, for a method that answers.
pub(crate) fn answer(l: &mut impl Players) -> i32 {
    match l.rt().level_field("r") {
        Value::Int(i) => i,
        v => panic!("level.r reads {v:?}"),
    }
}

/// How far `view` stands off a prone body's (torso pitch, yaw), in degrees as `yaw * 1000 +
/// pitch`; 0 when the script read another view.
pub(crate) fn off_body(script: Value, view: [f32; 3], body: [f32; 2]) -> i32 {
    let off = |k: usize| {
        vcod_common::x87::angle_subtract(view[k], body[k])
            .abs()
            .round() as i32
    };
    if script == Value::Vector(view) {
        off(1) * 1000 + off(0)
    } else {
        0
    }
}

/// The commands queued for client 0 that start with `prefix`.
pub(crate) fn sent(l: &mut impl Players, prefix: &str) -> i32 {
    let to = crate::game::commands::one(0);
    let sent = &l.rt().host.client_commands;
    (sent.iter())
        .filter(|(who, text)| *who == to && text.starts_with(prefix))
        .count() as i32
}

/// Runs `setup`, then each row in order on one level; every row that reads
/// something else than it wants is in the failure.
pub(crate) fn run<L: Players>(l: &mut L, setup: &str, rows: &[Row<L>]) {
    let body = |i: usize, line: &str| format!("row_{i}() {{ {line} }}\n");
    let src: String = (rows.iter().enumerate())
        .map(|(i, r)| body(i, r.line))
        .collect();
    l.rt().install_for_test(&(body(rows.len(), setup) + &src));
    let start = |l: &mut L, i: usize| {
        let me = l.rt().client_entity(0).expect("client 0");
        l.rt().start_thread_for_test(me, &format!("row_{i}"));
    };
    start(l, rows.len());
    l.frame(0);
    let mut wrong = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        l.rt().set_level_field_for_test("r", Value::Int(-1));
        if row.keys != 0 {
            (0..20).for_each(|_| l.frame(row.keys));
        }
        let before = (row.see)(l);
        start(l, i);
        l.frame(row.keys);
        let after = (row.see)(l);
        let right = match row.want {
            Want::Is(v) => before != v && after == v,
            Want::By(d) => after - before == d,
            Want::Moves => after != before,
        };
        if !right {
            let (m, w) = (row.method, row.want);
            wrong.push(format!(
                "{m}: {before} then {after}, want {w:?}: {}",
                row.line
            ));
        }
        if row.keys != 0 {
            (0..40).for_each(|_| l.frame(0));
        }
    }
    let aborts = l.rt().aborts();
    assert!(
        wrong.is_empty() && aborts.is_empty(),
        "{} rows wrong:\n{}\n{} script errors:\n{}",
        wrong.len(),
        wrong.join("\n"),
        aborts.len(),
        aborts.join("\n")
    );
}

/// Every method in `calls` has a row or a reason in `left_out` (names by
/// spaces, then why), and no reason is stale.
pub(crate) fn assert_covered<L>(
    calls: &BTreeSet<String>,
    rows: &[Row<L>],
    left_out: &[(&str, &str)],
) {
    let rows: BTreeSet<&str> = rows.iter().map(|r| r.method).collect();
    let left: BTreeSet<&str> = (left_out.iter())
        .flat_map(|(names, _)| names.split_whitespace())
        .collect();
    let calls: BTreeSet<&str> = calls.iter().map(String::as_str).collect();
    let missing: Vec<_> = (calls.iter())
        .filter(|n| !rows.contains(*n) && !left.contains(*n))
        .collect();
    assert!(missing.is_empty(), "no row and no reason: {missing:?}");
    let stale: Vec<_> = (left.iter())
        .filter(|n| rows.contains(*n) || !calls.contains(*n))
        .collect();
    assert!(stale.is_empty(), "a row, or no call, for {stale:?}");
}
