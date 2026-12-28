//! Readers of the probes' log lines.

use std::collections::BTreeMap;

/// `x, y, z`, in parentheses or bare.
pub fn vec3(s: &str) -> [f32; 3] {
    let mut parts = s.trim().trim_matches(['(', ')']).split(',');
    std::array::from_fn(|_| {
        let part = parts.next().and_then(|x| x.trim().parse().ok());
        part.unwrap_or_else(|| panic!("a vector, got {s:?}"))
    })
}

/// Every `(x, y, z)` of a line, in order.
pub fn vectors(line: &str) -> Vec<[f32; 3]> {
    line.split('(')
        .skip(1)
        .filter_map(|s| {
            let inner = s.split(')').next()?;
            let v: Vec<f32> = inner
                .split(',')
                .filter_map(|t| t.trim().parse().ok())
                .collect();
            (v.len() == 3).then(|| [v[0], v[1], v[2]])
        })
        .collect()
}

/// A placement line's `getTime` and yaw.
pub struct Placed {
    pub t: i32,
    pub yaw: f32,
}

/// Client `n`'s first `<head> <time> <n> <spot> <yaw>` line.
pub fn placed<'a>(
    lines: impl IntoIterator<Item = &'a str>,
    head: &str,
    n: usize,
) -> Option<Placed> {
    lines.into_iter().find_map(|l| {
        let mut w = l.trim().strip_prefix(head)?.split_whitespace();
        let t = w.next()?.parse().ok()?;
        (w.next()?.parse() == Ok(n)).then_some(())?;
        let yaw = w.next_back()?.parse().ok()?;
        Some(Placed { t, yaw })
    })
}

/// Each `PROBE bone <time> <client> <seat> <tag> <origin>` line by time, less `offset`, and tag.
pub fn bones(log: &[String], offset: i32) -> BTreeMap<(i32, String), [f32; 3]> {
    log.iter()
        .filter_map(|l| l.trim().strip_prefix("PROBE bone "))
        .map(|rest| {
            let (head, v) = rest.split_once(" (").expect("a bone's origin");
            let t: Vec<&str> = head.split_whitespace().collect();
            let at = t[0].parse::<i32>().expect("a bone's time") - offset;
            ((at, t[3..].join(" ")), vec3(v))
        })
        .collect()
}

/// A line's `key=value` words.
pub fn kv(line: &str) -> BTreeMap<&str, &str> {
    line.split_whitespace()
        .filter_map(|w| w.split_once('='))
        .collect()
}
