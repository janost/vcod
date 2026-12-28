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

/// A line's `key=value` words.
pub fn kv(line: &str) -> BTreeMap<&str, &str> {
    line.split_whitespace()
        .filter_map(|w| w.split_once('='))
        .collect()
}
