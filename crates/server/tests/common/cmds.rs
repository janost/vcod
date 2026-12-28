/// A snapshot's time, view and `delta_angles`, as [`ProbeHold::seen`] keeps it.
pub type SeenSnap = (i32, [f32; 3], [i32; 3]);

/// A cmd's buttons, `wbuttons` and `up`.
pub type CmdInput = (u8, u8, i8);

/// A cmd's forward and right move.
pub type CmdMove = (i8, i8);

/// A sent cmd: its `serverTime` and what its `CMDS` line says of it.
struct Sent {
    st: i32,
    /// An `in=<k>:<buttons>:<wbuttons>:<up>`, carried by the cmds after it.
    input: Option<CmdInput>,
    /// A `mv=<k>:<forward>:<right>`, carried by the cmds after it.
    mv: Option<CmdMove>,
    /// The probe's wall clock at the send in microseconds (`w=`, the first
    /// absolute and the steps after it).
    wall_us: Option<u64>,
    /// Its message's netchan sequence (`q=`, as `w=`).
    seq: Option<u32>,
    /// The time of the snapshot it was the first cmd sent on (`snap=<k>:<t>`).
    snap: Option<i32>,
}

/// One client's `CMDS` lines (the net probe's `--probe-fall` and `--probe-uo-weapon` stdout).
pub struct Cmds {
    /// In the order they went out.
    sent: Vec<Sent>,
    ran: Vec<(i32, i32)>,
    /// The `serverTime` of its `SPAWNED` line.
    spawned: Option<i32>,
}

impl Cmds {
    /// The lines prefixed `who` only.
    pub fn parse(text: &str, who: &str) -> Cmds {
        let mut out = Cmds {
            sent: Vec::new(),
            ran: Vec::new(),
            spawned: None,
        };
        for l in text.lines() {
            let Some(l) = l.strip_prefix(who).map(str::trim_start) else {
                continue;
            };
            if let Some(r) = l.strip_prefix("SPAWNED t=") {
                let t = r.split_whitespace().next().and_then(|t| t.parse().ok());
                out.spawned = out.spawned.or(t);
            }
            let Some(rest) = l.strip_prefix("CMDS st=") else {
                continue;
            };
            out.line(rest);
        }
        out.ran.sort_unstable();
        out
    }

    fn line(&mut self, rest: &str) {
        let mut f = rest.split_whitespace();
        let start = f.next().and_then(|t| t.parse::<i32>().ok());
        let base = self.sent.len();
        let cmd = |st| Sent {
            st,
            input: None,
            mv: None,
            wall_us: None,
            seq: None,
            snap: None,
        };
        self.sent.push(cmd(start.expect("a CMDS start")));
        let (mut ins, mut mvs, mut walls, mut seqs, mut snaps) = (None, None, None, None, None);
        for tok in f {
            match tok.split_once('=') {
                Some(("d", v)) => {
                    for d in v.split(',').filter(|d| !d.is_empty()) {
                        let st = self.sent.last().unwrap().st;
                        self.sent
                            .push(cmd(st + d.parse::<i32>().expect("a CMDS step")));
                    }
                }
                Some(("in", v)) => ins = Some(v),
                Some(("mv", v)) => mvs = Some(v),
                Some(("w", v)) => walls = Some(v),
                Some(("q", v)) => seqs = Some(v),
                Some(("snap", v)) => snaps = Some(v),
                Some(("ct", v)) => self.ran.extend(v.split(',').map(|e| {
                    let (t, ct) = e.split_once(':').expect("a ct= pair");
                    (
                        t.parse().expect("a snapshot time"),
                        ct.parse().expect("a commandTime"),
                    )
                })),
                _ => {}
            }
        }
        let cmds = &mut self.sent[base..];
        let nums =
            |e: &str| -> Vec<i32> { e.split(':').map(|x| x.parse().expect("an input")).collect() };
        for v in ins.iter().flat_map(|l| l.split(',')).map(nums) {
            if let Some(c) = cmds.get_mut(v[0] as usize) {
                c.input = Some((v[1] as u8, v[2] as u8, v[3] as i8));
            }
        }
        for v in mvs.iter().flat_map(|l| l.split(',')).map(nums) {
            if let Some(c) = cmds.get_mut(v[0] as usize) {
                c.mv = Some((v[1] as i8, v[2] as i8));
            }
        }
        let mut at = 0u64;
        for (c, d) in cmds.iter_mut().zip(walls.iter().flat_map(|w| w.split(','))) {
            at += d.parse::<u64>().expect("a w= step");
            c.wall_us = Some(at);
        }
        let mut at = 0u32;
        for (c, d) in cmds.iter_mut().zip(seqs.iter().flat_map(|q| q.split(','))) {
            at = at.wrapping_add(d.parse().expect("a q= step"));
            c.seq = Some(at);
        }
        for e in snaps.iter().flat_map(|s| s.split(',')) {
            let Some((k, t)) = e.split_once(':') else {
                continue;
            };
            if let (Ok(k), Ok(t)) = (k.parse::<usize>(), t.parse())
                && let Some(c) = cmds.get_mut(k)
            {
                c.snap = Some(t);
            }
        }
    }

    /// The cmds the server runs: one no newer than one sent before it is skipped
    /// (`SV_UserMove`), and the net probe does send those.
    fn run(&self) -> impl Iterator<Item = &Sent> {
        let mut newest = i32::MIN;
        self.sent.iter().filter(move |c| {
            let runs = c.st > newest;
            newest = newest.max(c.st);
            runs
        })
    }

    pub fn times(&self) -> Vec<i32> {
        self.run().map(|c| c.st).collect()
    }

    /// The input changes, keyed by the `serverTime` of the first cmd the server runs with each.
    pub fn inputs(&self) -> Vec<(i32, CmdInput)> {
        let mut out: Vec<(i32, CmdInput)> = Vec::new();
        if self.sent.iter().all(|c| c.input.is_none()) {
            return out;
        }
        // A skipped cmd's `in=` still carries to the ones after it.
        let (mut input, mut newest) = ((0, 0, 0), i32::MIN);
        for c in &self.sent {
            input = c.input.unwrap_or(input);
            if c.st > newest {
                newest = c.st;
                if out.last().is_none_or(|l| l.1 != input) {
                    out.push((c.st, input));
                }
            }
        }
        out
    }

    /// The move changes, keyed as [`Cmds::inputs`]. Empty for a capture from before the probe
    /// logged `mv=`.
    pub fn moves(&self) -> Vec<(i32, CmdMove)> {
        let mut out: Vec<(i32, CmdMove)> = Vec::new();
        let (mut mv, mut newest) = (None, i32::MIN);
        for c in &self.sent {
            mv = c.mv.or(mv);
            if c.st > newest {
                newest = c.st;
                if let Some(m) = mv.filter(|m| out.last().is_none_or(|l| l.1 != *m)) {
                    out.push((c.st, m));
                }
            }
        }
        out
    }

    /// Each run cmd and its wall clock, which orders two probes' packets on one host as the
    /// server read them. Empty without `w=`.
    pub fn walls(&self) -> Vec<(i32, u64)> {
        if self.sent.iter().any(|c| c.wall_us.is_none()) {
            return Vec::new();
        }
        self.run().map(|c| (c.st, c.wall_us.unwrap())).collect()
    }

    /// Each run cmd and its time on the probe's script clock in ms, the wall clock from the first
    /// cmd sent on the `SPAWNED` snapshot. A step that opens on a repeated `serverTime` opens on
    /// the server a cmd later (coduo-vehicles.md 11.6.1). Empty without `w=` or `SPAWNED`.
    pub fn script_ms(&self) -> Vec<(i32, u64)> {
        let walls = self.walls();
        let (Some(spawned), false) = (self.spawned, walls.is_empty()) else {
            return Vec::new();
        };
        let first = self.sent.iter().find(|c| c.snap == Some(spawned));
        let t0 = first.expect("the SPAWNED snapshot in a snap= list").wall_us;
        let t0 = t0.expect("a w= per cmd");
        walls
            .into_iter()
            .map(|(t, w)| (t, w.saturating_sub(t0) / 1000))
            .collect()
    }

    /// The `ct=<serverTime>:<commandTime>` pairs, sorted by time.
    pub fn ran(&self) -> Vec<(i32, i32)> {
        self.ran.clone()
    }
}

/// Every cmd the server ran of the clients `who`, as `(index into who, serverTime)`, in the
/// order retail read their packets: the `RECV` lines (docs/dev/retail.md, "Receive order")
/// matched to the `q=` sequences. Dropped (`o<s>`) and stale cmds never ran.
pub fn cmds_read(text: &str, who: &[&str]) -> Vec<(usize, i32)> {
    /// How many unread cmds a match may skip, the packets lost before it.
    const LOST: usize = 8;
    // A client with a cmd that has no `q=` matches nothing.
    let sent: Vec<Vec<(i32, u32)>> = who
        .iter()
        .map(|w| {
            let cmds = Cmds::parse(text, w).sent;
            cmds.iter()
                .map(|c| c.seq.map(|q| (c.st, q)))
                .collect::<Option<_>>()
                .unwrap_or_default()
        })
        .collect();
    let tokens: Vec<&str> = text
        .lines()
        .filter_map(|l| l.strip_prefix("RECV "))
        .flat_map(|l| l.split(','))
        .collect();
    if tokens.is_empty() || sent.iter().any(Vec::is_empty) {
        return Vec::new();
    }
    let n = who.len();
    let (mut next, mut live, mut newest) = (vec![0; n], vec![false; n], vec![i32::MIN; n]);
    let mut out = Vec::new();
    // The entry the last print pushed, which an `o<s>` after it takes back.
    let mut last: Option<(usize, i32)> = None;
    for tok in tokens {
        if let Some(slot) = tok.strip_prefix('c') {
            let slot: usize = slot.parse().expect("a connect slot");
            if slot < n {
                live[slot] = true;
            }
            continue;
        }
        if tok.starts_with('o') {
            if let Some((k, prev)) = last.take() {
                assert_eq!(out.pop(), Some((k, newest[k])), "a dropped packet's cmd");
                newest[k] = prev;
            }
            continue;
        }
        if tok.starts_with('d') {
            continue;
        }
        let s: u32 = tok.parse().expect("a RECV sequence");
        let hits: Vec<(usize, usize)> = (0..n)
            .filter(|&k| live[k])
            .filter_map(|k| {
                let end = (next[k] + LOST).min(sent[k].len());
                (next[k]..end).find(|&j| sent[k][j].1 == s).map(|j| (k, j))
            })
            .collect();
        assert!(hits.len() < 2, "RECV {s} matches two clients: {hits:?}");
        last = None;
        if let Some(&(k, j)) = hits.first() {
            next[k] = j + 1;
            let t = sent[k][j].0;
            if t > newest[k] {
                last = Some((k, newest[k]));
                newest[k] = t;
                out.push((k, t));
            }
        }
    }
    out
}
