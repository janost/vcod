use std::cell::RefCell;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use vcod_common::net::msg::{NULL_USERCMD, UserCmd};

use super::*;

pub struct Step {
    pub label: String,
    pub base: UserCmd,
    pub pulse_buttons: u8,
    pub pulse_wbuttons: u8,
    pub pulses: u32,
    pub pulse_period_ms: i64,
    pub hold_ms: i64,
    pub walks: bool,
    pub wait_ready: bool,
    /// `cmd.weapon` of the step: a byte that differs from `ps.weapon` is a
    /// request to holster (cod11-combat.md 1.8). A capture without the key gets
    /// the joined weapon's CS 7 index.
    pub weapon: u8,
    /// Bits held down for the first `press_ms` of the step rather than
    /// tapped: a grenade is cooked by holding the trigger and thrown by the
    /// release, which the tap machinery above cannot express.
    pub press_buttons: u8,
    pub press_ms: i64,
    /// A `cmd.weapon` the step asks for `switch_ms` into itself, and on every
    /// cmd after: the pickup half reads the byte again when the putaway ends
    /// (cod11-combat.md 1.8).
    pub switch_weapon: u8,
    pub switch_ms: i64,
    /// Retail's per-snapshot trace: (weaponstate, weapAnim, torsoAnim,
    /// eventSequence, events).
    pub trace: Vec<Trace>,
    /// The playerstate the step ended at, as the field lines after its traces
    /// carry it. Only the fields a gate names are compared; a transient is
    /// not in here at all, since a settled sample cannot hold one.
    pub settled: BTreeMap<String, i32>,
    /// Where the body goes before the step runs, origin and yaw; `None` leaves
    /// it. A gate sets it to retail's settled spot after a walk, whose end is
    /// not reproducible.
    pub place: Option<([f32; 3], f32)>,
    /// Every cmd retail's step sent once its clock ran (`!cmds`), `None` on
    /// a capture taken before the line existed.
    pub cmds: Option<CmdLog>,
    /// A step without a log holds its input until our newest snapshot reads
    /// this `serverTime`, for a gate that reads the level clock (the idle
    /// sway). `None` waits for the weapon.
    pub open_at: Option<i32>,
}

/// A step's `!cmds` line: the newest snapshot's `serverTime` when the
/// step's clock started, each cmd's `serverTime`, and the `buttons` and
/// `wbuttons` of each cmd whose bits differ from the step's base.
pub struct CmdLog {
    pub start: i32,
    pub stamps: Vec<i32>,
    pub bits: BTreeMap<usize, (u8, u8)>,
    /// The weapon byte from each cmd on which it changes, the first
    /// against the step's `weapon`; `None` on a capture whose line carries
    /// no `w=`, which replays the step's switch on its own clock instead.
    pub weapons: Option<BTreeMap<usize, u8>>,
    /// The absolute pitch and yaw shorts from each cmd on which they change,
    /// the first always; `None` where the capture's line carries no `a=`, whose
    /// cmds hold the step's base view.
    pub views: Option<BTreeMap<usize, [i32; 2]>>,
    /// `forward`, `right` and `up` from each cmd on which they change, the
    /// first always; `None` on a capture whose line carries no `m=`, whose
    /// cmds hold the step's base.
    pub moves: Option<BTreeMap<usize, [i8; 3]>>,
}

impl CmdLog {
    /// The weapon byte retail's cmd `i` carried, if the log has the column.
    fn weapon(&self, i: usize, step: &Step) -> Option<u8> {
        let w = self.weapons.as_ref()?;
        Some(w.range(..=i).next_back().map_or(step.weapon, |(_, b)| *b))
    }

    /// The absolute pitch and yaw retail's cmd `i` carried, if the log has
    /// the column.
    fn view(&self, i: usize) -> Option<[i32; 2]> {
        Some(*self.views.as_ref()?.range(..=i).next_back()?.1)
    }

    /// Sets cmd `i`'s view and movement: the logged ones where the log has
    /// them, else the step's base.
    fn aim(&self, i: usize, cmd: &mut UserCmd) {
        if let Some([pitch, yaw]) = self.view(i) {
            cmd.angles[0] = pitch;
            cmd.angles[1] = yaw;
        }
        if let Some((_, &[f, r, u])) = self.moves.as_ref().and_then(|m| m.range(..=i).next_back()) {
            (cmd.forward, cmd.right, cmd.up) = (f, r, u);
        }
    }
}

impl Step {
    /// The origin and yaw retail's playerstate settled at by the step's end,
    /// if its field lines carry them.
    pub fn settled_place(&self) -> Option<([f32; 3], f32)> {
        let f = |k: &str| self.settled.get(k).map(|v| f32::from_bits(*v as u32));
        Some((
            [f("origin[0]")?, f("origin[1]")?, f("origin[2]")?],
            f("viewangles[1]")?,
        ))
    }
}

#[derive(Clone, Copy)]
pub struct Trace {
    /// ms into the step; retail's is the probe's clock, ours the frame grid.
    pub ms: i64,
    pub weaponstate: i32,
    pub weap_anim: i32,
    pub torso_anim: i32,
    /// `None` on a capture taken before the trace carried the column.
    pub legs_anim: Option<i32>,
    pub event_sequence: i32,
    pub events: [i32; 4],
    /// `eventParms[i]`; `None` on a capture whose trace lines carry no such
    /// column, which is every one taken so far.
    pub event_parms: Option<[i32; 4]>,
    /// `fWeaponPosFrac` and `aimSpreadScale`; `None` on a capture taken
    /// before the trace carried them.
    pub pos_frac: Option<f32>,
    pub spread: Option<f32>,
    /// `grenadeTimeLeft` and `weaponDelay`; `None` on a capture taken before
    /// the trace carried them.
    pub grenade_time_left: Option<i32>,
    pub weapon_delay: Option<i32>,
    /// `ps.viewangles`, degrees, wire convention; `None` on a capture taken
    /// before the trace carried the three columns.
    pub viewangles: Option<[f32; 3]>,
    /// `pm_flags` (0x20 is the gated ADS bit) and `groundEntityNum`, which gate
    /// the sight ramp; `None` on an older capture. Printed beside a sight miss,
    /// never compared.
    pub pm_flags: Option<i32>,
    pub ground_entity: Option<i32>,
    /// The snapshot's `serverTime` and `ps.commandTime`; `None` on a capture
    /// taken before the trace carried them.
    pub server_time: Option<i32>,
    pub command_time: Option<i32>,
}

pub fn parse_fixture(text: &str, default_weapon: u8) -> Vec<Step> {
    let mut steps: Vec<Step> = Vec::new();
    for line in text.lines() {
        let line = line.trim_end();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if let Some(label) = line
            .strip_prefix("[step ")
            .and_then(|l| l.strip_suffix(']'))
        {
            steps.push(Step {
                label: label.into(),
                base: NULL_USERCMD,
                pulse_buttons: 0,
                pulse_wbuttons: 0,
                pulses: 0,
                pulse_period_ms: 0,
                hold_ms: 0,
                walks: false,
                wait_ready: false,
                weapon: default_weapon,
                press_buttons: 0,
                press_ms: 0,
                switch_weapon: 0,
                switch_ms: 0,
                trace: Vec::new(),
                settled: BTreeMap::new(),
                place: None,
                cmds: None,
                open_at: None,
            });
            continue;
        }
        let step = steps.last_mut().expect("a line before any [step]");
        let kv = |rest: &str| -> BTreeMap<String, String> {
            rest.split_whitespace()
                .filter_map(|t| t.split_once('='))
                .map(|(k, v)| (k.into(), v.into()))
                .collect()
        };
        if let Some(rest) = line.strip_prefix("!input ") {
            let m = kv(rest);
            let i = |k: &str| m[k].parse::<i64>().unwrap();
            step.base.buttons = i("buttons") as u8;
            step.base.wbuttons = i("wbuttons") as u8;
            step.base.up = i("up") as i8;
            step.base.forward = i("forward") as i8;
            step.base.right = i("right") as i8;
            step.base.angles[1] = i("yaw") as i32;
            // The `throw_down` step aims 45 degrees below the horizon; every
            // capture taken before the column existed left it level.
            if let Some(p) = m.get("pitch") {
                step.base.angles[0] = p.parse::<i64>().unwrap() as i32;
            }
            for (key, into) in [
                ("press_buttons", &mut step.press_buttons),
                ("switch_weapon", &mut step.switch_weapon),
            ] {
                if let Some(v) = m.get(key) {
                    *into = v.parse::<u8>().unwrap();
                }
            }
            for (key, into) in [
                ("press_ms", &mut step.press_ms),
                ("switch_ms", &mut step.switch_ms),
            ] {
                if let Some(v) = m.get(key) {
                    *into = v.parse::<i64>().unwrap();
                }
            }
            step.pulse_buttons = i("pulse_buttons") as u8;
            step.pulse_wbuttons = i("pulse_wbuttons") as u8;
            step.pulses = i("pulses") as u32;
            step.pulse_period_ms = i("pulse_period_ms");
            step.hold_ms = i("hold_ms");
            step.walks = i("walks") != 0;
            step.wait_ready = i("wait_ready") != 0;
            if let Some(w) = m.get("weapon") {
                step.weapon = w.parse::<u8>().unwrap();
            }
        } else if let Some(rest) = line.strip_prefix("!cmds ") {
            let m = kv(rest);
            let mut st: i32 = m["st"].parse().unwrap();
            let mut stamps = vec![st];
            for d in m["d"].split(',').filter(|d| !d.is_empty()) {
                st += d.parse::<i32>().unwrap();
                stamps.push(st);
            }
            let bits = m
                .get("in")
                .map(|v| v.as_str())
                .unwrap_or("")
                .split(',')
                .filter(|c| !c.is_empty())
                .map(|c| {
                    let (i, b) = c.split_once(':').unwrap();
                    let (b, w) = b.split_once('/').unwrap();
                    (i.parse().unwrap(), (b.parse().unwrap(), w.parse().unwrap()))
                })
                .collect();
            let weapons = m.get("w").map(|v| {
                v.split(',')
                    .filter(|c| !c.is_empty())
                    .map(|c| {
                        let (i, w) = c.split_once(':').unwrap();
                        (i.parse().unwrap(), w.parse().unwrap())
                    })
                    .collect()
            });
            let views = m.get("a").map(|v| {
                v.split(',')
                    .filter(|c| !c.is_empty())
                    .map(|c| {
                        let (i, a) = c.split_once(':').unwrap();
                        let (p, y) = a.split_once('/').unwrap();
                        (i.parse().unwrap(), [p.parse().unwrap(), y.parse().unwrap()])
                    })
                    .collect()
            });
            let moves = m.get("m").map(|v| {
                v.split(',')
                    .filter(|c| !c.is_empty())
                    .map(|c| {
                        let (i, a) = c.split_once(':').unwrap();
                        let mut it = a.split('/').map(|x| x.parse::<i8>().unwrap());
                        let mv = [0; 3].map(|_| it.next().unwrap());
                        (i.parse().unwrap(), mv)
                    })
                    .collect()
            });
            step.cmds = Some(CmdLog {
                start: m["start"].parse().unwrap(),
                stamps,
                bits,
                weapons,
                views,
                moves,
            });
        } else if let Some(rest) = line.strip_prefix("!trace ") {
            let m = kv(rest);
            let i = |k: &str| m[k].parse::<i32>().unwrap();
            let f = |k: &str| m.get(k).map(|v| v.parse::<f32>().unwrap());
            step.trace.push(Trace {
                ms: m["ms"].parse::<i64>().unwrap(),
                weaponstate: i("weaponstate"),
                weap_anim: i("weapAnim"),
                torso_anim: i("torsoAnim"),
                legs_anim: m.get("legsAnim").map(|v| v.parse().unwrap()),
                event_sequence: i("eventSequence"),
                events: [
                    i("events[0]"),
                    i("events[1]"),
                    i("events[2]"),
                    i("events[3]"),
                ],
                event_parms: m.contains_key("eventParms[0]").then(|| {
                    [
                        i("eventParms[0]"),
                        i("eventParms[1]"),
                        i("eventParms[2]"),
                        i("eventParms[3]"),
                    ]
                }),
                pos_frac: f("fWeaponPosFrac"),
                spread: f("aimSpreadScale"),
                grenade_time_left: m.get("grenadeTimeLeft").map(|v| v.parse().unwrap()),
                weapon_delay: m.get("weaponDelay").map(|v| v.parse().unwrap()),
                viewangles: m.contains_key("viewangles[0]").then(|| {
                    [
                        f("viewangles[0]").unwrap(),
                        f("viewangles[1]").unwrap(),
                        f("viewangles[2]").unwrap(),
                    ]
                }),
                pm_flags: m.get("pm_flags").map(|v| v.parse().unwrap()),
                ground_entity: m.get("groundEntityNum").map(|v| v.parse().unwrap()),
                server_time: m.get("serverTime").map(|v| v.parse().unwrap()),
                command_time: m.get("commandTime").map(|v| v.parse().unwrap()),
            });
        } else if !line.starts_with('!') {
            // The settled field lines: `<name> <i32>`, the playerstate the
            // step ended at.
            if let Some((k, v)) = line.split_once(' ')
                && let Ok(v) = v.trim().parse::<i32>()
            {
                step.settled.insert(k.to_string(), v);
            }
        }
        // `!observed` is not compared here.
    }
    steps
}

/// When each of a step's taps goes down, in ms from its start: one usercmd
/// long, at the first cmd at or after the capture's tap. No cmd grid divides
/// the pulse evenly, so sampling the bit would drop taps.
fn taps(step: &Step) -> Vec<i64> {
    (0..i64::from(step.pulses))
        .map(|k| (k * step.pulse_period_ms + CMD_MS - 1) / CMD_MS * CMD_MS)
        .collect()
}

/// The weapon byte a cmd carries: the step's switch once asked for, else the
/// step's own, and our `ps.weapon` where the capture has a 0. That 0 says the
/// probe held nothing; replayed, it would be a request to holster.
fn weapon_byte(step: &Step, t: i64, ours_now: u8) -> u8 {
    if step.switch_weapon != 0 && t >= step.switch_ms {
        step.switch_weapon
    } else if step.weapon != 0 {
        step.weapon
    } else {
        ours_now
    }
}

/// One snapshot of a replayed step: the playerstate the client decoded and
/// the entities that came with it. A gate over the weapon channel reads the
/// first, one over the missiles reads the second.
pub struct Sample {
    pub ms: i64,
    pub server_time: i32,
    pub ps: vcod_common::net::msg::PlayerState,
    pub entities: std::collections::BTreeMap<u32, vcod_common::net::msg::EntityState>,
    /// How many blasts the server left for the radius damage pass on the
    /// tick this snapshot came from.
    pub explosions: usize,
}

/// Replays a capture's steps against our server, one sample a snapshot a step.
/// `place` puts the client where the capture's header says it stood: where a
/// grenade lands needs the same geometry.
pub fn replay(
    map: &str,
    gametype: &str,
    steps: &[Step],
    join: (&str, &str),
    fs: vcod_common::pk3::Pk3Fs,
    place: Option<([f32; 3], f32)>,
) -> Vec<Vec<Sample>> {
    replay_as(
        &vcod_common::net::protocol::PROTOCOL_V1,
        map,
        gametype,
        steps,
        join,
        fs,
        place,
    )
}

/// [`replay`] on a server speaking `proto`.
pub fn replay_as(
    proto: &'static vcod_common::net::protocol::Cod1Wire,
    map: &str,
    gametype: &str,
    steps: &[Step],
    join: (&str, &str),
    fs: vcod_common::pk3::Pk3Fs,
    place: Option<([f32; 3], f32)>,
) -> Vec<Vec<Sample>> {
    let (mut sv, mut now) = Boot {
        proto: Some(proto),
        ..Boot::new(map, gametype)
    }
    .start(fs);
    let q = std::rc::Rc::new(RefCell::new(Queues::default()));
    let (mut cl, _join) = self::join(&mut sv, &q, &mut now, join.0, join.1);
    // `!input yaw` is relative to the header's facing, an exact short printed as degrees:
    // round it. `place_client` truncates, so it gets the short's midpoint.
    let short_of = |yaw: f32| (yaw * 65536.0 / 360.0).round() as i32 & 0xffff;
    let mut yaw_short = 0;
    let put = |sv: &mut vcod_server::Server,
               cl: &mut vcod_common::net::NetClient<ClientEnd>,
               now: &mut Instant,
               (origin, yaw): ([f32; 3], f32)| {
        let short = short_of(yaw);
        sv.place_client(0, origin, (short as f32 + 0.5) * 360.0 / 65536.0);
        // `place_client`'s delta puts the view at `yaw` under a raw 0. Rebased off the snapshot
        // before it, the view would turn twice and open UO's cone (cod11-combat.md 2.1).
        for _ in 0..4 {
            *now += Duration::from_millis(FRAME_MS as u64);
            cl.pump_at(*now);
            let settle = UserCmd {
                server_time: cl.server_clock_ms(),
                ..holding(cl)
            };
            cl.send_cmds(&[settle]);
            self::step(sv, &q, cl, *now);
        }
    };
    if let Some(place) = place {
        put(&mut sv, &mut cl, &mut now, place);
        yaw_short = short_of(place.1);
    }
    let p = proto;
    let mut out = Vec::new();
    // Cmds a logged step sent past the next step's start, with their
    // retail stamps; they run in the next step's first frames.
    let mut carry: Vec<(i32, UserCmd)> = Vec::new();
    // The logged step before's clock offset, which the next one keeps.
    let mut shift_carried: Option<i32> = None;
    for (si, step) in steps.iter().enumerate() {
        if let Some(place) = step.place {
            put(&mut sv, &mut cl, &mut now, place);
            yaw_short = short_of(place.1);
        }
        let mut samples = Vec::new();
        // A byte that differs from `ps.weapon` is a holster request: send the
        // probe's own.
        let mut base = step.base;
        base.weapon = step.weapon;
        base.angles[1] = base.angles[1].wrapping_add(yaw_short);
        let held = |cl: &vcod_common::net::NetClient<ClientEnd>| -> u8 {
            cl.snapshots()
                .newest()
                .map_or(0, |s| s.ps.field_i32(p, "weapon") as u8)
        };
        if step.weapon == 0 {
            base.weapon = held(&cl);
        }
        // A logged step's wait is in its log.
        if step.wait_ready && step.cmds.is_none() && step.open_at.is_none() {
            for i in 0..100 {
                now += Duration::from_millis(FRAME_MS as u64);
                cl.send_frame(&base);
                self::step(&mut sv, &q, &mut cl, now);
                let ready = cl
                    .snapshots()
                    .newest()
                    .is_some_and(|s| s.ps.field_i32(p, "weaponstate") == 0);
                if i * FRAME_MS >= WAIT_FLOOR_MS && ready {
                    break;
                }
            }
        }
        if let Some(at) = step.open_at.filter(|_| step.cmds.is_none()) {
            let mut budget = Budget::until(&cl, at);
            while cl
                .snapshots()
                .newest()
                .is_some_and(|s| s.server_time.raw() < at)
            {
                budget.frame(&cl);
                now += Duration::from_millis(FRAME_MS as u64);
                cl.send_frame(&base);
                self::step(&mut sv, &q, &mut cl, now);
            }
        }
        // Retail's first sample came with the first tap in flight: without this
        // one a shot on the first frame falls outside every window.
        if let Some(s) = cl.snapshots().newest() {
            samples.push(sample_of(s, 0, sv.pending_explosions().len()));
        }
        // Logged cmds go out at retail's stamps on our clock, each frame's up to the `commandTime`
        // of its retail snapshot. What a step logged past its last snapshot runs in the next one.
        if let Some(log) = &step.cmds {
            let open = cl.snapshots().newest().map_or(0, |s| s.server_time.raw());
            let shift = shift_carried.unwrap_or(open - log.start);
            let first = log.stamps[0];
            let hands_on = steps.get(si + 1).is_some_and(|s| s.cmds.is_some());
            let end = step.trace.iter().filter_map(|t| t.server_time).max();
            // Cmds sent before the step's clock started are only named by its traces'
            // `commandTime`s: without them the first cmd's msec spans the gap.
            if carry.is_empty() {
                let ours_ct = cl
                    .snapshots()
                    .newest()
                    .map_or(i32::MIN, |s| s.ps.field_i32(p, "commandTime"));
                let early: std::collections::BTreeSet<i32> = step
                    .trace
                    .iter()
                    .filter_map(|t| t.command_time)
                    .filter(|&ct| ct < first && ct > ours_ct - shift)
                    .collect();
                for ct in early {
                    let mut cmd = base;
                    // A walk stands still until its clock runs
                    // (`CombatProbe::cmd`).
                    if step.walks {
                        (cmd.buttons, cmd.wbuttons) = (0, 0);
                        (cmd.forward, cmd.right, cmd.up) = (0, 0, 0);
                    }
                    cmd.weapon = weapon_byte(step, 0, held(&cl));
                    carry.push((ct, cmd));
                }
            }
            let mut next = 0;
            let mut frame = open;
            let more = |frame: i32, next: usize| {
                end.is_some_and(|e| frame - shift < e) || (!hands_on && next < log.stamps.len())
            };
            while more(frame, next) {
                frame += FRAME_MS as i32;
                let ran = step
                    .trace
                    .iter()
                    .find(|t| t.server_time == Some(frame - shift))
                    .and_then(|t| t.command_time)
                    .unwrap_or(frame - shift - 1);
                let ours_now = held(&cl);
                let da = cl.snapshots().newest().map_or([0; 3], |s| {
                    [0, 1, 2].map(|i| s.ps.field_i32(p, &format!("delta_angles[{i}]")))
                });
                let mut batch: Vec<(i32, UserCmd)> = Vec::new();
                while carry.first().is_some_and(|c| c.0 <= ran) {
                    batch.push(carry.remove(0));
                }
                while next < log.stamps.len() && log.stamps[next] <= ran {
                    let st = log.stamps[next];
                    let mut cmd = base;
                    cmd.weapon = log
                        .weapon(next, step)
                        .unwrap_or_else(|| weapon_byte(step, i64::from(st - first), ours_now));
                    (cmd.buttons, cmd.wbuttons) = log
                        .bits
                        .get(&next)
                        .copied()
                        .unwrap_or((base.buttons, base.wbuttons));
                    log.aim(next, &mut cmd);
                    batch.push((st, cmd));
                    next += 1;
                }
                let wire: Vec<UserCmd> = batch
                    .into_iter()
                    .map(|(st, mut cmd)| {
                        cmd.server_time = st + shift;
                        cmd.angles = [0, 1, 2].map(|i| (cmd.angles[i] - da[i]) & 0xffff);
                        cmd
                    })
                    .collect();
                now += Duration::from_millis(FRAME_MS as u64);
                cl.pump_at(now);
                cl.send_cmds(&wire);
                self::step(&mut sv, &q, &mut cl, now);
                let blasts = sv.pending_explosions().len();
                if let Some(s) = cl.snapshots().newest() {
                    samples.push(sample_of(s, i64::from(frame - open), blasts));
                }
            }
            // What retail's step sent past the next one's start, on the
            // next step's clock, which runs on this shift.
            let ours_now = held(&cl);
            for k in next..log.stamps.len() {
                let st = log.stamps[k];
                let mut cmd = base;
                cmd.weapon = log
                    .weapon(k, step)
                    .unwrap_or_else(|| weapon_byte(step, i64::from(st - first), ours_now));
                (cmd.buttons, cmd.wbuttons) = log
                    .bits
                    .get(&k)
                    .copied()
                    .unwrap_or((base.buttons, base.wbuttons));
                log.aim(k, &mut cmd);
                carry.push((st, cmd));
            }
            shift_carried = hands_on.then_some(shift);
            // Each sample pairs with retail's of the same frame and takes its
            // `ms`; one retail traced in another step is dropped.
            let retail: BTreeMap<i32, i64> = step
                .trace
                .iter()
                .filter_map(|t| Some((t.server_time?, t.ms)))
                .collect();
            if !retail.is_empty() {
                samples.retain_mut(|s| {
                    retail
                        .get(&(s.server_time - shift))
                        .map(|&ms| s.ms = ms)
                        .is_some()
                });
            }
            out.push(samples);
            continue;
        }
        carry.clear();
        shift_carried = None;
        let frames = (step.hold_ms / FRAME_MS).max(1);
        let taps = taps(step);
        for i in 0..frames {
            let ours_now = held(&cl);
            for half in 0..2 {
                let t = i * FRAME_MS + half * CMD_MS;
                let mut cmd = base;
                cmd.weapon = weapon_byte(step, t, ours_now);
                if t < step.press_ms {
                    cmd.buttons |= step.press_buttons;
                }
                if taps.contains(&t) {
                    cmd.buttons |= step.pulse_buttons;
                    cmd.wbuttons |= step.pulse_wbuttons;
                }
                now += Duration::from_millis(CMD_MS as u64);
                cl.pump_at(now);
                cl.send_frame(&cmd);
            }
            self::step(&mut sv, &q, &mut cl, now);
            let blasts = sv.pending_explosions().len();
            if let Some(s) = cl.snapshots().newest() {
                samples.push(sample_of(s, (i + 1) * FRAME_MS, blasts));
            }
        }
        out.push(samples);
    }
    out
}

fn sample_of(s: &vcod_common::net::snapshot::Snapshot, ms: i64, explosions: usize) -> Sample {
    Sample {
        ms,
        server_time: s.server_time.raw(),
        ps: s.ps.clone(),
        entities: s.entities.clone(),
        explosions,
    }
}

/// Every `# key value` clause of this key in a fixture's header. Callers insist
/// on exactly one: the header is prose too, and a second line that opens with
/// the word would decide silently.
pub fn header_values<'a>(text: &'a str, key: &str) -> Vec<&'a str> {
    text.lines()
        .take_while(|l| l.starts_with('#'))
        .flat_map(|l| l.trim_start_matches('#').split(','))
        .map(str::trim)
        .filter_map(|clause| clause.strip_prefix(key)?.strip_prefix(' '))
        .map(|v| v.trim_end_matches('.'))
        .collect()
}

/// The one clause with this key, or a panic naming `path` and what it found.
pub fn header_value<'a>(text: &'a str, key: &str, path: &str) -> &'a str {
    let found = header_values(text, key);
    assert_eq!(
        found.len(),
        1,
        "{path}: the header has {} clauses opening with {key:?}, expected 1: {found:?}",
        found.len()
    );
    found[0]
}

/// Every `key=value` on a capture's `# grenade` header line, and `None` for
/// a capture that has none. Not [`header_value`]: that splits a clause on
/// commas, and this line's `origin=` carries two of them.
pub fn grenade_header(text: &str) -> Option<BTreeMap<String, String>> {
    let line = text.lines().find(|l| l.starts_with("# grenade "))?;
    Some(
        line.trim_start_matches("# grenade ")
            .split_whitespace()
            .filter_map(|t| t.split_once('='))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    )
}

pub fn header_vec3(header: &BTreeMap<String, String>, key: &str) -> [f32; 3] {
    let mut out = [0.0; 3];
    let raw = header
        .get(key)
        .unwrap_or_else(|| panic!("the `# grenade` header carries no {key}"));
    for (i, v) in raw.split(',').enumerate().take(3) {
        out[i] = v.parse().expect("a number in the grenade header");
    }
    out
}

/// Where a capture's script stood and looked when it started, off its `# spawn`
/// line or the older grenade header. `None` with neither.
pub fn captured_place(text: &str) -> Option<([f32; 3], f32)> {
    let h = kv_header(text, "# spawn ").or_else(|| grenade_header(text))?;
    Some((header_vec3(&h, "origin"), header_vec3(&h, "viewangles")[1]))
}

/// A `# <tag> k=v k=v` header line as a map.
pub(super) fn kv_header(text: &str, tag: &str) -> Option<BTreeMap<String, String>> {
    let line = text.lines().find(|l| l.starts_with(tag))?;
    Some(
        line[tag.len()..]
            .split_whitespace()
            .filter_map(|t| t.split_once('='))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    )
}

/// The team and weapon the retail playerstate capture was taken with, so a
/// test that drives the stock menus asks for the same two things the gate
/// does rather than carrying its own copy of them.
pub fn captured_join(map: &str, gametype: &str) -> (String, String) {
    let path = format!("tests/fixtures/playerstate/{map}-{gametype}.txt");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    (
        header_value(&text, "joined", &path).to_string(),
        header_value(&text, "weapon", &path).to_string(),
    )
}
