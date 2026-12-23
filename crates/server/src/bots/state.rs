//! A bot's navigation state at one tick, as one token a fixture line holds:
//! what a bot scenario restores where a census bot's stall window began
//! (`Server::test_bot_state`, `Server::test_bot_restore`; docs/dev/testing.md,
//! "Bot scenarios").

use super::{Bot, Goal};
use crate::nav::FollowerState;
use std::fmt;

/// The follower's plan and clocks, the brain's goal and its stall and
/// unstick clocks. Node numbers hold on the graph [`Self::nodes`] counts.
#[derive(Clone, Debug, PartialEq)]
pub struct BotState {
    pub nodes: usize,
    /// The kind of goal the follower last walked toward (`to`, `roam`,
    /// `away`, `hold`), and its point: a `to` goal's own, else the plan's
    /// destination node.
    pub goal: (String, Option<[f32; 3]>),
    /// The body's view yaw, degrees.
    pub yaw: f32,
    /// The body's exact origin, its velocity and the weapon in hand.
    pub body: ([f32; 3], [f32; 3], u8),
    pub follower: FollowerState,
    /// `Bot::stall_origin`, `stall_reach` (squared) and `stall_ticks`.
    pub stall: ([f32; 3], f32, u32),
    /// `Bot::unstick_ticks`, `unstick_at` and `unstick_tries`.
    pub unstick: (u32, [f32; 3], u32),
    /// `Bot::heading` and `heading_ticks`.
    pub heading: (f32, u32),
    pub rng: u64,
}

impl BotState {
    pub(crate) fn of(bot: &Bot, f: &crate::nav::Follower, g: &crate::nav::NavGraph) -> BotState {
        let dest = f.state().dest.map(|n| g.nodes[n as usize].to_array());
        let goal = match f.last_goal() {
            Some(Goal::To(p)) => ("to", Some(p)),
            Some(Goal::Roam) => ("roam", dest),
            Some(Goal::Away(_)) => ("away", dest),
            Some(Goal::Clear(_)) => ("clear", dest),
            Some(Goal::Hold) | None => ("hold", dest),
        };
        BotState {
            nodes: g.nodes.len(),
            goal: (goal.0.into(), goal.1),
            yaw: 0.0,
            body: ([0.0; 3], [0.0; 3], 0),
            follower: f.state(),
            stall: (bot.stall_origin, bot.stall_reach, bot.stall_ticks),
            unstick: (bot.unstick_ticks, bot.unstick_at, bot.unstick_tries),
            heading: (bot.heading, bot.heading_ticks),
            rng: bot.rng,
        }
    }

    /// Why the state does not fit a graph of `nodes` nodes: taken on
    /// another graph, or naming a node past it. A graph change makes a
    /// fixture's state stale, not wrong (docs/dev/testing.md, "Bot
    /// scenarios").
    pub fn fits(&self, nodes: usize) -> Result<(), String> {
        if nodes != self.nodes {
            return Err(format!(
                "the graph holds {nodes} nodes, the state {}",
                self.nodes
            ));
        }
        let f = &self.follower;
        let edges = f.avoid.iter().chain(&f.dead).flat_map(|e| [e.0, e.1]);
        match f
            .dest
            .into_iter()
            .chain(f.path.iter().copied())
            .chain(edges)
            .find(|&n| n as usize >= nodes)
        {
            Some(n) => Err(format!("node {n} past the graph's {nodes}")),
            None => Ok(()),
        }
    }

    /// Writes the brain's clocks and generator back into `bot`.
    pub(crate) fn restore(&self, bot: &mut Bot) {
        (bot.stall_origin, bot.stall_reach, bot.stall_ticks) = self.stall;
        (bot.unstick_ticks, bot.unstick_at, bot.unstick_tries) = self.unstick;
        (bot.heading, bot.heading_ticks) = self.heading;
        bot.rng = self.rng;
    }
}

fn v3(p: [f32; 3]) -> String {
    format!("{},{},{}", p[0], p[1], p[2])
}

fn edges(e: &[(u32, u32, u32)]) -> String {
    if e.is_empty() {
        return "-".into();
    }
    let e: Vec<String> = e.iter().map(|(a, b, t)| format!("{a}.{b}.{t}")).collect();
    e.join("/")
}

/// `nodes:N;goal:<kind>:x,y,z;yaw:D;body:x,y,z:vx,vy,vz:weapon;clock:N;dest:N;path:a.b..;next:N;best:F;
/// idle:N;rest:N;avoid:a.b.until/..;dead:..;stall:x,y,z:reach:ticks;
/// unstick:ticks:x,y,z:tries;heading:deg:ticks;rng:hex`, `-` for none, all
/// one word.
impl fmt::Display for BotState {
    fn fmt(&self, out: &mut fmt::Formatter) -> fmt::Result {
        let f = &self.follower;
        let opt = |s: Option<String>| s.unwrap_or_else(|| "-".into());
        let path = if f.path.is_empty() {
            "-".into()
        } else {
            let p: Vec<String> = f.path.iter().map(u32::to_string).collect();
            p.join(".")
        };
        write!(
            out,
            "nodes:{};goal:{}:{};yaw:{};body:{}:{}:{};clock:{};dest:{};path:{path};next:{};best:{};idle:{};rest:{};avoid:{};dead:{};stall:{}:{}:{};unstick:{}:{}:{};heading:{}:{};rng:{:x}",
            self.nodes,
            self.goal.0,
            opt(self.goal.1.map(v3)),
            self.yaw,
            v3(self.body.0),
            v3(self.body.1),
            self.body.2,
            f.clock,
            opt(f.dest.map(|d| d.to_string())),
            f.next,
            f.best,
            f.idle,
            f.rest,
            edges(&f.avoid),
            edges(&f.dead),
            v3(self.stall.0),
            self.stall.1,
            self.stall.2,
            self.unstick.0,
            v3(self.unstick.1),
            self.unstick.2,
            self.heading.0,
            self.heading.1,
            self.rng,
        )
    }
}

fn num<T: std::str::FromStr>(v: &str) -> Result<T, String> {
    v.parse().map_err(|_| format!("bad number {v:?}"))
}

fn vec3(v: &str) -> Result<[f32; 3], String> {
    let p: Vec<f32> = v.split(',').map(num).collect::<Result<_, _>>()?;
    p.try_into().map_err(|_| format!("{v:?} is not x,y,z"))
}

fn parse_edges(v: &str) -> Result<Vec<(u32, u32, u32)>, String> {
    if v == "-" {
        return Ok(Vec::new());
    }
    v.split('/')
        .map(
            |e| match e.split('.').map(num).collect::<Result<Vec<u32>, _>>()?[..] {
                [a, b, t] => Ok((a, b, t)),
                _ => Err(format!("edge {e:?} is not from.to.until")),
            },
        )
        .collect()
}

/// `n` `:`-separated fields of `v`.
fn fields<const N: usize>(k: &str, v: &str) -> Result<[String; N], String> {
    let parts: Vec<String> = v.split(':').map(str::to_string).collect();
    parts
        .try_into()
        .map_err(|_| format!("{k}:{v:?} wants {N} fields"))
}

impl std::str::FromStr for BotState {
    type Err = String;

    fn from_str(text: &str) -> Result<BotState, String> {
        let mut s = BotState {
            nodes: 0,
            goal: ("hold".into(), None),
            yaw: 0.0,
            body: ([0.0; 3], [0.0; 3], 0),
            follower: FollowerState::default(),
            stall: ([0.0; 3], 0.0, 0),
            unstick: (0, [f32::INFINITY; 3], 0),
            heading: (0.0, 0),
            rng: 0,
        };
        let mut seen = Vec::new();
        for part in text.split(';') {
            let (k, v) = part
                .split_once(':')
                .ok_or(format!("{part:?} is not key:value"))?;
            let f = &mut s.follower;
            match k {
                "nodes" => s.nodes = num(v)?,
                "goal" => {
                    let [kind, p] = fields(k, v)?;
                    if !["to", "roam", "away", "clear", "hold"].contains(&kind.as_str()) {
                        return Err(format!("goal kind {kind:?}"));
                    }
                    s.goal = (kind, if p == "-" { None } else { Some(vec3(&p)?) });
                }
                "yaw" => s.yaw = num(v)?,
                "body" => {
                    let [o, vel, w] = fields(k, v)?;
                    s.body = (vec3(&o)?, vec3(&vel)?, num(&w)?);
                }
                "clock" => f.clock = num(v)?,
                "dest" => f.dest = if v == "-" { None } else { Some(num(v)?) },
                "path" if v == "-" => f.path.clear(),
                "path" => f.path = v.split('.').map(num).collect::<Result<_, _>>()?,
                "next" => f.next = num(v)?,
                "best" => f.best = num(v)?,
                "idle" => f.idle = num(v)?,
                "rest" => f.rest = num(v)?,
                "avoid" => f.avoid = parse_edges(v)?,
                "dead" => f.dead = parse_edges(v)?,
                "stall" => {
                    let [o, r, t] = fields(k, v)?;
                    s.stall = (vec3(&o)?, num(&r)?, num(&t)?);
                }
                "unstick" => {
                    let [t, at, n] = fields(k, v)?;
                    s.unstick = (num(&t)?, vec3(&at)?, num(&n)?);
                }
                "heading" => {
                    let [h, t] = fields(k, v)?;
                    s.heading = (num(&h)?, num(&t)?);
                }
                "rng" => s.rng = u64::from_str_radix(v, 16).map_err(|_| format!("rng {v:?}"))?,
                _ => return Err(format!("unknown state key {k:?}")),
            }
            seen.push(k);
        }
        for k in [
            "nodes", "goal", "body", "clock", "path", "stall", "unstick", "rng",
        ] {
            if !seen.contains(&k) {
                return Err(format!("state needs {k}:"));
            }
        }
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> BotState {
        BotState {
            nodes: 9120,
            goal: ("to".into(), Some([2173.0, 418.5, -32.0])),
            yaw: -139.25,
            body: ([2300.125, 491.0, -63.875], [120.5, -3.25, 0.0], 9),
            follower: FollowerState {
                clock: 7400,
                dest: Some(17),
                path: vec![3, 9, 17],
                next: 1,
                best: f32::INFINITY,
                idle: 4,
                rest: 0,
                avoid: vec![(3, 9, 7600), (9, 17, 7700)],
                dead: Vec::new(),
            },
            stall: ([2300.125, 491.0, -63.875], 1024.5, 12),
            unstick: (0, [f32::INFINITY; 3], 2),
            heading: (271.0, 33),
            rng: 0xdead_beef_0123,
        }
    }

    /// The text a stall line prints reads back as the same state.
    #[test]
    fn text_round_trips() {
        for kind in ["to", "roam", "away", "clear", "hold"] {
            let mut s = sample();
            s.goal.0 = kind.into();
            let text = s.to_string();
            assert!(!text.contains([' ', '#']), "{text}");
            assert_eq!(text.parse::<BotState>(), Ok(s));
        }
    }

    /// A state taken on another graph, or naming a node past this one, is
    /// stale.
    #[test]
    fn a_state_off_the_graph_is_stale() {
        let mut s = sample();
        assert_eq!(s.fits(9120), Ok(()));
        assert_eq!(
            s.fits(9121),
            Err("the graph holds 9121 nodes, the state 9120".into())
        );
        s.follower.avoid.push((9120, 3, 7800));
        assert_eq!(s.fits(9120), Err("node 9120 past the graph's 9120".into()));
    }
}
