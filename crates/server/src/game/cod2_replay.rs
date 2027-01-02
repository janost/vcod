//! What the CoD2 level tests share: the parser of move_probe's captures, the probe level, the
//! cmd loop, and a driven level with its join.

use std::collections::BTreeMap;
use std::rc::Rc;

use glam::Vec3;
use vcod_cod2::net::delta::{CLIENT_FIELDS, ENTITY_FIELDS, field_index};
use vcod_cod2::net::fields::{CLIENT_STATE_FIELDS, ENTITY_STATE_FIELDS, PLAYER_STATE_FIELDS};
use vcod_cod2::net::{PlayerState2, UserCmd2};
use vcod_cod2::pmove::PlayerState;
use vcod_common::pk3::Pk3Fs;

use crate::game::cod2::Cod2Level;
use crate::game::script::MenuRef;

pub(super) type Ents = BTreeMap<u32, [u32; ENTITY_FIELDS]>;
/// The roster by client number (`r` lines; empty in captures made before
/// move_probe logged it).
pub(super) type Roster = BTreeMap<u32, [u32; CLIENT_FIELDS]>;

pub(super) struct Snap {
    pub(super) time: i32,
    pub(super) ps: PlayerState2,
    pub(super) ents: Ents,
    pub(super) clients: Roster,
}

#[derive(Default)]
pub(super) struct Side {
    pub(super) cmds: Vec<UserCmd2>,
    /// Each cmd's first packet, by that packet's newest cmd time: the
    /// order the server ran them in, as near as the log tells.
    pub(super) sent: Vec<i32>,
    pub(super) snaps: Vec<Snap>,
}

impl Side {
    /// Retail's draw at each of his deaths (`Cod2HostState::death_pins`).
    pub(super) fn death_anims(&self) -> std::collections::VecDeque<i32> {
        let dead = |s: &Snap| word(&s.ps, "pm_type") >= 6;
        let deaths = (self.snaps.windows(2)).filter(|w| !dead(&w[0]) && dead(&w[1]));
        deaths
            .map(|w| word(&w[1].ps, "legsAnim") as i32 & !vcod_cod2::pmove::anim::ANIM_TOGGLEBIT)
            .collect()
    }

    pub(super) fn at(&self, time: i32) -> Option<&Snap> {
        self.snaps.iter().find(|s| s.time == time)
    }

    /// The playerstate the end frame at `time` ran with. A frame with no snapshot read no packet
    /// before the next one, so it takes that one's (cod2-player-anims.md 7). `None` before the
    /// first snapshot.
    pub(super) fn ran_at(&self, time: i32) -> Option<&Snap> {
        if self.snaps.first()?.time > time {
            return None;
        }
        self.snaps.iter().find(|s| s.time >= time)
    }

    /// The send time of the packet that first carried the cmd at `time`.
    pub(super) fn sent_at(&self, time: i32) -> i32 {
        self.cmds
            .iter()
            .position(|c| c.server_time == time)
            .and_then(|k| self.sent.get(k).copied())
            .unwrap_or(time)
    }

    /// The cmds past `done` whose packets were sent by `sent`, each with
    /// its packet's send time: whole packets, as the server runs them.
    pub(super) fn packets_by(&self, done: i32, sent: i32) -> Vec<(i32, UserCmd2)> {
        self.cmds
            .iter()
            .enumerate()
            .map(|(k, c)| (self.sent.get(k).copied().unwrap_or(c.server_time), *c))
            .filter(|(s, c)| c.server_time > done && *s <= sent)
            .collect()
    }
}

pub(super) struct Capture {
    pub(super) map: String,
    pub(super) cvars: Vec<(String, String)>,
    pub(super) probes: Vec<String>,
    pub(super) side: Side,
    /// Server commands, with their packet's snapshot's time.
    pub(super) commands: Vec<(i32, String)>,
    /// The server's `srand()` and `rand()` calls in order, when traced:
    /// (`srand`, `level.time`, the call site, the seed or the value).
    pub(super) rand: Vec<(bool, i32, u32, u32)>,
}

pub(super) fn parse(text: &str) -> Capture {
    let mut cap = Capture {
        map: String::new(),
        cvars: Vec::new(),
        probes: Vec::new(),
        side: Side::default(),
        commands: Vec::new(),
        rand: Vec::new(),
    };
    let mut ps = PlayerState2::default();
    let mut ents = Ents::new();
    let mut clients = Roster::new();
    for line in text.lines() {
        if let Some(p) = line.split_once("PROBE ").filter(|_| line.starts_with('#')) {
            cap.probes.push(p.1.to_string());
            continue;
        }
        if let Some(rest) = line.strip_prefix("# cmd ") {
            let (t, text) = rest.split_once(' ').unwrap();
            cap.commands.push((t.parse().unwrap(), text.to_string()));
            continue;
        }
        let mut w = line.split_whitespace();
        match w.next() {
            Some("#") => match w.next() {
                Some("map") => cap.map = w.next().unwrap().to_string(),
                Some("made") => {
                    let rest = line.trim_end_matches(')');
                    let words: Vec<&str> = rest.split_whitespace().collect();
                    for k in 0..words.len() {
                        // The script's spot: `<script> <map> <x> <y> <z> <yaw>`.
                        if words[k].ends_with("run_probe_cod2.sh") && k + 6 < words.len() {
                            for (n, v) in ["probe_x", "probe_y", "probe_z", "probe_yaw"]
                                .iter()
                                .zip(&words[k + 3..k + 7])
                            {
                                cap.cvars.push((n.to_string(), v.to_string()));
                            }
                        }
                        if words[k] == "+set" && k + 2 < words.len() {
                            cap.cvars
                                .push((words[k + 1].to_string(), words[k + 2].to_string()));
                        }
                    }
                }
                Some(k @ ("srand" | "rand")) => {
                    let mut n = || w.next().unwrap();
                    let time = n().parse().unwrap();
                    let site = u32::from_str_radix(n(), 16).unwrap();
                    cap.rand
                        .push((k == "srand", time, site, n().parse().unwrap()));
                }
                _ => {}
            },
            Some("c") => {
                let n: Vec<i64> = w
                    .enumerate()
                    .map(|(k, t)| {
                        if k == 1 {
                            i64::from_str_radix(t, 16).unwrap()
                        } else {
                            t.parse().unwrap()
                        }
                    })
                    .collect();
                cap.side.cmds.push(UserCmd2 {
                    server_time: n[0] as i32,
                    buttons: n[1] as i32,
                    weapon: n[2] as u8,
                    off_hand_index: n[3] as u8,
                    angles: [n[4] as i32, n[5] as i32, n[6] as i32],
                    forward_move: n[7] as i8,
                    right_move: n[8] as i8,
                });
            }
            Some("p") => {
                let at = cap.side.cmds.last().map_or(0, |c| c.server_time);
                let n = cap.side.cmds.len();
                cap.side.sent.resize(n, at);
            }
            Some("s") => {
                let _msg = w.next();
                let time = w.next().unwrap().parse().unwrap();
                for kv in w {
                    let (k, v) = kv.split_once('=').unwrap();
                    let v = u32::from_str_radix(v, 16).unwrap();
                    // `S[i]`, `A[i]`, `C[i]`: the stats, reserve and clip.
                    let slot = |k: &str| k[2..k.len() - 1].parse::<usize>().unwrap();
                    match k.as_bytes()[0] {
                        b'S' if k.starts_with("S[") => ps.stats[slot(k)] = v as i32,
                        b'A' if k.starts_with("A[") => ps.ammo[slot(k)] = v as i32,
                        b'C' if k.starts_with("C[") => ps.ammoclip[slot(k)] = v as i32,
                        _ => ps.f[field_index(&PLAYER_STATE_FIELDS, k)] = v,
                    }
                }
                cap.side.snaps.push(Snap {
                    time,
                    ps: ps.clone(),
                    ents: ents.clone(),
                    clients: clients.clone(),
                });
            }
            Some("e") => {
                let n: u32 = w.next().unwrap().parse().unwrap();
                let e = ents.entry(n).or_insert([0; ENTITY_FIELDS]);
                for kv in w {
                    let (k, v) = kv.split_once('=').unwrap();
                    e[field_index(&ENTITY_STATE_FIELDS, k)] = u32::from_str_radix(v, 16).unwrap();
                }
                cap.side.snaps.last_mut().unwrap().ents = ents.clone();
            }
            Some("e-") => {
                let n: u32 = w.next().unwrap().parse().unwrap();
                ents.remove(&n);
                cap.side.snaps.last_mut().unwrap().ents = ents.clone();
            }
            Some("r") => {
                let n: u32 = w.next().unwrap().parse().unwrap();
                let c = clients.entry(n).or_insert([0; CLIENT_FIELDS]);
                for kv in w {
                    let (k, v) = kv.split_once('=').unwrap();
                    c[field_index(&CLIENT_STATE_FIELDS, k)] = u32::from_str_radix(v, 16).unwrap();
                }
                cap.side.snaps.last_mut().unwrap().clients = clients.clone();
            }
            Some("r-") => {
                let n: u32 = w.next().unwrap().parse().unwrap();
                clients.remove(&n);
                cap.side.snaps.last_mut().unwrap().clients = clients.clone();
            }
            _ => {}
        }
    }
    cap
}

pub(super) fn word(ps: &PlayerState2, name: &str) -> u32 {
    ps.f[field_index(&PLAYER_STATE_FIELDS, name)]
}

pub(super) fn eword(e: &[u32; ENTITY_FIELDS], name: &str) -> u32 {
    e[field_index(&ENTITY_STATE_FIELDS, name)]
}

/// Each `(x, y, z)` of a log line.
pub(super) fn vectors(line: &str) -> Vec<Vec3> {
    line.split('(')
        .skip(1)
        .map(|v| {
            let n: Vec<f32> = v
                .split(')')
                .next()
                .unwrap()
                .split(',')
                .map(|x| x.trim().parse().unwrap())
                .collect();
            Vec3::new(n[0], n[1], n[2])
        })
        .collect()
}

/// A `PROBE damage` / `PROBE killed` line split into its words and its
/// vectors.
pub(super) fn probe_parts(line: &str) -> (Vec<String>, Vec<Vec3>) {
    let mut words = Vec::new();
    let mut vecs = Vec::new();
    let mut rest = line;
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix('(') {
            let (inner, after) = r.split_once(')').unwrap();
            let v: Vec<f32> = inner
                .split(',')
                .map(|t| t.trim().parse().unwrap())
                .collect();
            vecs.push(Vec3::new(v[0], v[1], v[2]));
            rest = after.trim_start();
        } else {
            let (w, after) = rest.split_once(' ').unwrap_or((rest, ""));
            words.push(w.to_string());
            rest = after.trim_start();
        }
    }
    (words, vecs)
}

/// The `PM_Weapon` timers retail's snapshot carries, onto `p`'s state.
pub(super) fn weapon_from_wire(p: &mut crate::game::cod2::Cod2Player, w: &PlayerState2) {
    let short = |n: &str| word(w, n) as u16 as i16 as i32;
    p.ws.state = word(w, "weaponstate") as i32;
    p.ws.weapon_time = short("weaponTime");
    p.ws.weapon_delay = short("weaponDelay");
    p.ws.grenade_time_left = short("grenadeTimeLeft");
    p.ws.weap_anim = word(w, "weapAnim") as i32;
    p.ws.pos_frac = f32::from_bits(word(w, "fWeaponPosFrac"));
    p.ps.weapon_state = p.ws.state;
}

/// `map` under the probe gametype `name`, whose source is `gsc`, with `developer 1` and `sets`.
pub(super) fn load_probe<S: AsRef<str>>(
    fs: Rc<Pk3Fs>,
    map: &str,
    name: &str,
    gsc: impl Into<String>,
    sets: &[(S, S)],
    t0: i32,
) -> Cod2Level {
    let mut cvars = crate::cvars::Cvars::new();
    cvars.set("developer", "1");
    for (k, v) in sets {
        cvars.set(k.as_ref(), v.as_ref());
    }
    let script = (format!("maps/mp/gametypes/{name}"), gsc.into());
    Cod2Level::load_with_script(fs, map, name, script, cvars, t0)
        .unwrap_or_else(|e| panic!("load {name}: {e:#}"))
}

/// Puts retail's playerstate of `snap` on `slot` and returns its `commandTime`, the last cmd
/// already run.
pub(super) fn take_snapshot(level: &mut Cod2Level, slot: usize, side: &Side, snap: &Snap) -> i32 {
    let p = level.players[slot].as_mut().expect("both connected");
    p.ps = PlayerState::from_wire(&snap.ps);
    weapon_from_wire(p, &snap.ps);
    let done = p.ps.command_time;
    if let Some(c) = side.cmds.iter().rev().find(|c| c.server_time <= done) {
        p.oldcmd = *c;
    }
    done
}

/// Each client's cmds past `done` up to its snapshot's `commandTime`, the clients interleaved by
/// send time: which packet came first is not logged. A client's slot is its index; one without a
/// snapshot runs none.
pub(super) fn run_cmds(
    level: &mut Cod2Level,
    sides: &[&Side],
    snaps: &[Option<&Snap>],
    done: &mut [i32],
) {
    let mut due: Vec<(i32, usize, UserCmd2)> = Vec::new();
    for (slot, snap) in snaps.iter().enumerate() {
        let Some(snap) = snap else { continue };
        let ct = word(&snap.ps, "commandTime") as i32;
        let side = sides[slot];
        for (k, c) in side.cmds.iter().enumerate() {
            if c.server_time > done[slot] && c.server_time <= ct {
                let sent = side.sent.get(k).copied().unwrap_or(c.server_time);
                due.push((sent, slot, *c));
            }
        }
        done[slot] = done[slot].max(ct);
    }
    due.sort_by_key(|&(sent, slot, c)| (sent, slot, c.server_time));
    let mut packet = None;
    for (sent, slot, c) in &due {
        // Each packet resets the skeleton cache.
        if packet != Some((*sent, *slot)) {
            packet = Some((*sent, *slot));
            level.packet();
        }
        level.client_think(*slot, c);
    }
}

/// The first rifle of a stock weapon menu.
fn rifle(menu: &str) -> &'static str {
    match menu {
        "weapon_american" => "m1garand_mp",
        "weapon_british" => "enfield_mp",
        "weapon_russian" => "mosin_nagant_mp",
        _ => "kar98k_mp",
    }
}

/// A level and its clock, driven one 50 ms frame at a time with a cmd per
/// joined client per frame.
pub(crate) struct Drive {
    pub level: Cod2Level,
    pub now: i32,
    pub slots: usize,
    /// Each slot's forward move.
    pub forward: [i8; 2],
    /// Slots turn slowly, so that two run different ways; else each holds its `aim`.
    pub turning: bool,
    /// Each slot's view (pitch, yaw) in degrees.
    pub aim: [[f32; 2]; 2],
    pub buttons: [i32; 2],
    /// The weapon each client asks for: the last he had up, which stays his
    /// pick while the gun is away.
    pick: [u8; 2],
}

impl Drive {
    pub fn load(fs: Rc<Pk3Fs>, map: &str, gametype: &str, set: &[(&str, &str)]) -> Drive {
        // Without `developer 1` in `set`, the server's default: a runtime error ends only its
        // instruction (still listed in `aborts`), as retail's does.
        let mut cvars = crate::cvars::Cvars::new();
        for (k, v) in set {
            cvars.set(k, v);
        }
        let level = Cod2Level::load(fs, map, gametype, cvars, 0)
            .unwrap_or_else(|e| panic!("{map} {gametype}: {e:#}"));
        Drive {
            level,
            now: 0,
            slots: 0,
            forward: [0; 2],
            turning: true,
            aim: [[0.0; 2]; 2],
            buttons: [0; 2],
            pick: [0; 2],
        }
    }

    pub fn frame(&mut self) {
        self.now += 50;
        for slot in 0..self.slots {
            let Some(p) = self.level.players[slot].as_ref() else {
                continue;
            };
            let mut angles = [0; 3];
            if self.turning {
                angles[1] = (self.now * 8 + slot as i32 * 20000) & 0xffff;
            } else {
                for (k, a) in angles.iter_mut().take(2).enumerate() {
                    let short = ((self.aim[slot][k] * 65536.0 / 360.0) as i32) & 0xffff;
                    *a = (short - p.ps.delta_angles[k]) & 0xffff;
                }
            }
            let up = self.level.rt.host.clients[slot].weapons.current;
            if up != 0 {
                self.pick[slot] = up;
            }
            let cmd = UserCmd2 {
                server_time: self.now,
                buttons: self.buttons[slot],
                weapon: self.pick[slot],
                off_hand_index: self.level.rt.host.cod2().clients[slot].offhand,
                angles,
                forward_move: self.forward[slot],
                ..Default::default()
            };
            self.level.client_think(slot, &cmd);
        }
        self.level.run_frame(self.now);
    }

    pub fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame();
        }
    }

    pub fn field(&mut self, slot: usize, name: &str) -> String {
        self.level.rt.client_field(slot, name).unwrap_or_default()
    }

    /// The menus the level precached (configstrings from 1246).
    fn menus(&self) -> Vec<String> {
        let cs = self.level.rt.configstrings();
        (1246..1246 + 32)
            .map(|i| cs[i].clone())
            .filter(|s| !s.is_empty())
            .collect()
    }

    /// Each `(name, team)` connects and begins, answers the team menu and takes the first rifle
    /// of its side's weapon menu. A client with no team stays a spectator.
    pub fn join(&mut self, clients: &[(&str, Option<&str>)]) {
        self.slots = clients.len();
        for (slot, (name, _)) in clients.iter().enumerate() {
            self.level.connect(slot, name);
        }
        self.frame();
        for slot in 0..clients.len() {
            self.level.begin(slot);
        }
        self.frame();
        let menus = self.menus();
        let team_menu = menus
            .iter()
            .find(|m| m.starts_with("team_"))
            .expect("a team menu");
        for (slot, (_, team)) in clients.iter().enumerate() {
            if let Some(team) = team {
                self.level
                    .rt
                    .menu_response(slot, &MenuRef::Name(team_menu.clone()), team);
            }
        }
        self.frames(4);
        // The allies' weapon menu, then the axis'.
        let sides: Vec<&String> = menus.iter().filter(|m| m.starts_with("weapon_")).collect();
        for (slot, (_, team)) in clients.iter().enumerate() {
            let Some(team) = *team else { continue };
            let axis = team == "axis" || self.field(slot, "sessionteam") == "axis";
            let menu = sides[usize::from(axis)];
            self.level
                .rt
                .menu_response(slot, &MenuRef::Name(menu.clone()), rifle(menu));
        }
        self.frames(4);
    }
}
