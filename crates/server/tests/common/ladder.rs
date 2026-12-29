//! The ladder captures' `!cmd` and `!snap` lines.

use super::vec3;
use glam::Vec3;
use std::collections::BTreeMap;
use vcod_common::net::msg::{NULL_USERCMD, UserCmd};

#[derive(Clone, Debug)]
pub struct Snap {
    pub ct: i32,
    pub origin: Vec3,
    pub velocity: Vec3,
    pub ground: u32,
    pub pm_flags: i32,
    pub da: [i32; 3],
    pub weapon: u8,
    /// The view angles, in the turn captures.
    pub view: Option<[f32; 3]>,
    /// `vLadderVec`, in the captures that log it.
    pub lv: Option<Vec3>,
}

pub enum Line {
    Phase(String),
    Cmd(UserCmd),
    Snap(Snap),
}

pub fn parse_fixture(text: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    for line in text.lines() {
        if let Some(p) = line
            .strip_prefix("[phase ")
            .and_then(|p| p.strip_suffix(']'))
        {
            lines.push(Line::Phase(p.to_string()));
            continue;
        }
        let Some((kind, rest)) = line.split_once(' ') else {
            continue;
        };
        let kv: BTreeMap<&str, &str> = rest
            .split_whitespace()
            .filter_map(|kv| kv.split_once('='))
            .collect();
        let int = |k: &str| -> i32 { kv[k].parse().unwrap_or_else(|_| panic!("{k} in {line}")) };
        let ints = |k: &str| -> [i32; 3] {
            let v: Vec<i32> = kv[k].split(',').map(|x| x.parse().unwrap()).collect();
            [v[0], v[1], v[2]]
        };
        match kind {
            "!cmd" => lines.push(Line::Cmd(UserCmd {
                server_time: int("st"),
                buttons: int("buttons") as u8,
                wbuttons: int("wbuttons") as u8,
                weapon: int("weapon") as u8,
                angles: ints("angles"),
                forward: int("forward") as i8,
                right: int("right") as i8,
                up: int("up") as i8,
                ..NULL_USERCMD
            })),
            "!snap" => lines.push(Line::Snap(Snap {
                ct: int("ct"),
                origin: Vec3::from(vec3(kv["origin"])),
                velocity: Vec3::from(vec3(kv["vel"])),
                ground: int("ground") as u32,
                pm_flags: int("pm_flags"),
                da: ints("da"),
                weapon: int("weapon") as u8,
                view: kv.get("view").map(|v| vec3(v)),
                lv: kv.get("lv").map(|v| Vec3::from(vec3(v))),
            })),
            _ => {}
        }
    }
    lines
}
