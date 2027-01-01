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

/// The times retail sent and ours `missed` between the first and the last of `seen`, which both
/// sides sent.
pub fn holes(seen: &[i32], missed: &[i32]) -> Vec<i32> {
    let (Some(first), Some(last)) = (seen.iter().min(), seen.iter().max()) else {
        panic!("nothing of retail's is on ours");
    };
    let inside = |t: &&i32| (*first..=*last).contains(*t);
    missed.iter().filter(inside).copied().collect()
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

/// One phase of a probe's server half: its start, then `N` vectors a frame.
#[derive(Debug)]
pub struct Phase<const N: usize> {
    pub start: Option<i32>,
    pub frames: Vec<[[f32; 3]; N]>,
}

/// The `PROBE f <phase> <time> ...` and `PROBE at <phase> <time>` lines by phase.
pub fn phases<'a, const N: usize>(
    lines: impl Iterator<Item = &'a str>,
) -> BTreeMap<String, Phase<N>> {
    let mut out = BTreeMap::new();
    let new = || Phase {
        start: None,
        frames: Vec::new(),
    };
    for line in lines.filter(|l| !l.starts_with('#')) {
        let Some(rest) = line.find("PROBE ").map(|i| &line[i + 6..]) else {
            continue;
        };
        match rest.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["f", phase, t, ..] => {
                let v = vectors(rest);
                let p = out.entry(phase.to_string()).or_insert_with(new);
                p.start.get_or_insert(t.parse().unwrap());
                p.frames.push(std::array::from_fn(|i| v[i]));
            }
            ["at", phase, t] => {
                out.entry(phase.to_string()).or_insert_with(new).start = Some(t.parse().unwrap());
            }
            _ => {}
        }
    }
    out
}

/// A line's `key=value` words.
pub fn kv(line: &str) -> BTreeMap<&str, &str> {
    line.split_whitespace()
        .filter_map(|w| w.split_once('='))
        .collect()
}
