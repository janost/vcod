use std::collections::BTreeMap;
use vcod_common::net::{NetClient, NetEvent};

use super::*;

/// One line of a `--save-mapchange` / `--save-roundrestart` fixture, and the
/// same thing recorded off our own [`NetClient`]: what a client saw on the
/// wire either side of a map change or a round restart.
#[derive(Debug, Clone, PartialEq)]
pub struct NetchanEvent {
    /// Retail's is the probe's own clock, ours the frame grid; both count
    /// from the first line of their run.
    pub ms: i64,
    /// A trace's snapshot `serverTime`; on one of our out-of-band lines the
    /// newest snapshot's when it arrived; `None` on every other line.
    pub server_time: Option<i32>,
    pub kind: NetchanKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum NetchanKind {
    Gamestate {
        server_id: i32,
        mapname: String,
    },
    /// The serverCommand verbatim, `d` and `n` included.
    Cmd(String),
    /// Command word and body, newlines escaped as the fixture writes them.
    Oob(String),
    /// The four playerstate fields both gates read. The fixture's trace line
    /// carries eleven; the rest move every frame a client walks and would
    /// make a settled stretch unreadable.
    Trace {
        pm_type: i32,
        eflags: i32,
        health: i32,
        weapon: i32,
        /// The non-zero clips as `index:rounds`, comma-joined, `-` for none:
        /// the capture's own rendering.
        ammoclip: String,
    },
}

impl NetchanEvent {
    pub fn cmd(&self) -> Option<&str> {
        match &self.kind {
            NetchanKind::Cmd(t) => Some(t),
            _ => None,
        }
    }
    pub fn trace(&self) -> Option<&NetchanKind> {
        matches!(self.kind, NetchanKind::Trace { .. }).then_some(&self.kind)
    }
    pub fn pm_type(&self) -> Option<i32> {
        match self.kind {
            NetchanKind::Trace { pm_type, .. } => Some(pm_type),
            _ => None,
        }
    }
    pub fn eflags(&self) -> Option<i32> {
        match self.kind {
            NetchanKind::Trace { eflags, .. } => Some(eflags),
            _ => None,
        }
    }
}

/// Parses a `fixtures/netchan/*.txt` capture, one event a line, sorted by `(ms,
/// gamestate < cmd < oob < trace)`, the order [`record_netchan`] appends in.
/// Comments, `role` and `!observed` are skipped.
pub fn parse_netchan_fixture(text: &str) -> Vec<NetchanEvent> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim_end();
        // `key=value` up to the first space, except `text=`, which runs to
        // end of line and may hold spaces of its own.
        fn kv(rest: &str) -> BTreeMap<&str, &str> {
            rest.split_whitespace()
                .filter_map(|t| t.split_once('='))
                .collect()
        }
        fn tail(rest: &str, key: &str) -> String {
            rest.split_once(key)
                .map_or(String::new(), |(_, v)| v.into())
        }
        fn ms(rest: &str) -> i64 {
            kv(rest)["ms"].parse().expect("an ms on every line")
        }
        if let Some(rest) = line.strip_prefix("!gamestate ") {
            let m = kv(rest);
            out.push(NetchanEvent {
                ms: ms(rest),
                server_time: None,
                kind: NetchanKind::Gamestate {
                    server_id: m["serverId"].parse().unwrap(),
                    mapname: m["mapname"].to_string(),
                },
            });
        } else if let Some(rest) = line.strip_prefix("!cmd ") {
            out.push(NetchanEvent {
                ms: ms(rest),
                server_time: None,
                kind: NetchanKind::Cmd(tail(rest, "text=")),
            });
        } else if let Some(rest) = line.strip_prefix("!oob ") {
            out.push(NetchanEvent {
                ms: ms(rest),
                server_time: None,
                kind: NetchanKind::Oob(tail(rest, "text=")),
            });
        } else if let Some(rest) = line.strip_prefix("!trace ") {
            let m = kv(rest);
            let i = |k: &str| m[k].parse::<i32>().unwrap();
            out.push(NetchanEvent {
                ms: ms(rest),
                server_time: Some(i("serverTime")),
                kind: NetchanKind::Trace {
                    pm_type: i("pm_type"),
                    eflags: i("eFlags"),
                    health: i("health"),
                    weapon: i("weapon"),
                    ammoclip: m["ammoclip"].to_string(),
                },
            });
        }
    }
    out
}

/// Appends this frame's wire to `out` in the order the fixtures sort one `ms`
/// into. The trace is unconditional, where a capture keeps only snapshots whose
/// watched fields moved: both sides go through [`collapse_traces`].
pub fn record_netchan(
    cl: &mut NetClient<ClientEnd>,
    events: &[NetEvent],
    now_ms: i64,
    out: &mut Vec<NetchanEvent>,
) {
    let mut push = |kind, server_time| {
        out.push(NetchanEvent {
            ms: now_ms,
            server_time,
            kind,
        })
    };
    for e in events {
        if *e == NetEvent::GamestateReady {
            push(
                NetchanKind::Gamestate {
                    server_id: cl.server_id(),
                    mapname: vcod_common::net::info_value_for_key(cl.configstring(0), "mapname")
                        .unwrap_or_default()
                        .to_string(),
                },
                None,
            );
        }
    }
    // Verbatim, off the reliable ring: `d` and `n` never reach `NetEvent`,
    // and `d` is what carries the restart's new `sv_serverid`.
    for text in cl.take_server_commands() {
        push(NetchanKind::Cmd(text), None);
    }
    for e in events {
        if let NetEvent::OutOfBand(text) = e {
            push(
                NetchanKind::Oob(text.replace('\n', "\\n")),
                cl.snapshots().newest().map(|s| s.server_time.raw()),
            );
        }
    }
    if let Some(s) = cl.snapshots().newest() {
        let p = &vcod_common::net::protocol::PROTOCOL_V1;
        let clips: Vec<String> = (0..64)
            .filter(|&i| s.ps.clip(i) != 0)
            .map(|i| format!("{i}:{}", s.ps.clip(i)))
            .collect();
        push(
            NetchanKind::Trace {
                pm_type: s.ps.field_i32(p, "pm_type"),
                eflags: s.ps.field_i32(p, "eFlags"),
                health: s.ps.health(),
                weapon: s.ps.field_i32(p, "weapon"),
                ammoclip: if clips.is_empty() {
                    "-".to_string()
                } else {
                    clips.join(",")
                },
            },
            Some(s.server_time.raw()),
        );
    }
}

/// Drops every trace whose four fields repeat the previous one: a capture has a
/// heartbeat a second, ours a trace a frame.
pub fn collapse_traces(events: &[NetchanEvent]) -> Vec<NetchanEvent> {
    let mut out: Vec<NetchanEvent> = Vec::new();
    let mut last: Option<NetchanKind> = None;
    for e in events {
        if let NetchanKind::Trace { .. } = e.kind {
            if last.as_ref() == Some(&e.kind) {
                continue;
            }
            last = Some(e.kind.clone());
        }
        out.push(e.clone());
    }
    out
}
