use std::collections::BTreeMap;

/// A snapshot's time, view and `delta_angles`, as [`ProbeHold::seen`] keeps it.
pub type SeenSnap = (i32, [f32; 3], [i32; 3]);

/// A cmd's buttons, `wbuttons` and `up`.
pub type CmdInput = (u8, u8, i8);

/// A cmd's forward and right move.
pub type CmdMove = (i8, i8);

/// A cmd of [`cmds_sent`]: its `serverTime`, the input an
/// `in=<k>:<buttons>:<wbuttons>:<up>` set on it and the move a
/// `mv=<k>:<forward>:<right>` set on it, each carried by the cmds after it.
type Sent = (i32, Option<CmdInput>, Option<CmdMove>);

/// Each cmd of a client's `CMDS` lines, those prefixed `who` only, in the
/// order it went out.
fn cmds_sent(text: &str, who: &str) -> Vec<Sent> {
    let mut out = Vec::new();
    for l in text.lines() {
        let Some(rest) = l
            .strip_prefix(who)
            .and_then(|r| r.trim_start().strip_prefix("CMDS st="))
        else {
            continue;
        };
        let mut f = rest.split_whitespace();
        let mut times = vec![
            f.next()
                .and_then(|t| t.parse::<i32>().ok())
                .expect("a CMDS start"),
        ];
        let mut ins = BTreeMap::new();
        let mut mvs = BTreeMap::new();
        for tok in f {
            if let Some(d) = tok.strip_prefix("d=") {
                for d in d.split(',').filter(|d| !d.is_empty()) {
                    times.push(times.last().unwrap() + d.parse::<i32>().expect("a CMDS step"));
                }
            } else if let Some(i) = tok.strip_prefix("in=") {
                for e in i.split(',') {
                    let v: Vec<i32> = e.split(':').map(|x| x.parse().expect("an input")).collect();
                    ins.insert(v[0] as usize, (v[1] as u8, v[2] as u8, v[3] as i8));
                }
            } else if let Some(m) = tok.strip_prefix("mv=") {
                for e in m.split(',') {
                    let v: Vec<i32> = e.split(':').map(|x| x.parse().expect("a move")).collect();
                    mvs.insert(v[0] as usize, (v[1] as i8, v[2] as i8));
                }
            }
        }
        out.extend(
            times
                .iter()
                .enumerate()
                .map(|(k, &t)| (t, ins.get(&k).copied(), mvs.get(&k).copied())),
        );
    }
    out
}

/// The cmds of [`cmds_sent`] the server runs: one no newer than one sent before
/// it is skipped (`SV_UserMove`), and the net probe does send those.
fn cmds_run(text: &str, who: &str) -> Vec<(i32, CmdInput)> {
    let (mut out, mut input, mut newest) = (Vec::new(), (0, 0, 0), i32::MIN);
    for (t, set, _) in cmds_sent(text, who) {
        input = set.unwrap_or(input);
        if t > newest {
            newest = t;
            out.push((t, input));
        }
    }
    out
}

/// The input changes of a client's `CMDS` lines, keyed by the `serverTime`
/// of the first cmd the server runs with each ([`cmds_run`]).
pub fn cmds_inputs(text: &str, who: &str) -> Vec<(i32, CmdInput)> {
    let mut out = Vec::new();
    let mut last = None;
    let changed = cmds_sent(text, who).iter().any(|c| c.1.is_some());
    for (t, input) in cmds_run(text, who) {
        if changed && last != Some(input) {
            out.push((t, input));
            last = Some(input);
        }
    }
    out
}

/// The move changes of a client's `CMDS` lines (`mv=`), keyed by the
/// `serverTime` of the first cmd the server runs with each. Empty for a
/// capture from before the probe logged `mv=`.
pub fn cmds_moves(text: &str, who: &str) -> Vec<(i32, CmdMove)> {
    let (mut out, mut mv, mut newest) = (Vec::new(), None, i32::MIN);
    for (t, _, set) in cmds_sent(text, who) {
        mv = set.or(mv);
        if t > newest {
            newest = t;
            if let Some(m) = mv.filter(|m| out.last().is_none_or(|l: &(i32, CmdMove)| l.1 != *m)) {
                out.push((t, m));
            }
        }
    }
    out
}

/// The cmd times of a client's `CMDS` lines (the net probe's
/// `--probe-fall` and `--probe-uo-weapon` stdout) the server runs
/// ([`cmds_run`]), each line a first `serverTime` and the steps after it.
pub fn cmds_times(text: &str, who: &str) -> Vec<i32> {
    cmds_run(text, who).into_iter().map(|c| c.0).collect()
}

/// The probe's wall clock at each cmd's send in microseconds, in
/// [`cmds_sent`]'s order (`w=`, the first absolute and the steps after it).
/// Empty without `w=`.
fn sent_walls(text: &str, who: &str) -> Vec<u64> {
    let mut walls = Vec::new();
    for l in text.lines() {
        let Some(rest) = l
            .strip_prefix(who)
            .and_then(|r| r.trim_start().strip_prefix("CMDS st="))
        else {
            continue;
        };
        let Some(w) = rest.split_whitespace().find_map(|t| t.strip_prefix("w=")) else {
            return Vec::new();
        };
        let mut at = 0u64;
        for (k, d) in w.split(',').enumerate() {
            let d: u64 = d.parse().expect("a w= step");
            at = if k == 0 { d } else { at + d };
            walls.push(at);
        }
    }
    if !walls.is_empty() {
        assert_eq!(
            cmds_sent(text, who).len(),
            walls.len(),
            "{who}: a w= per cmd"
        );
    }
    walls
}

/// Each cmd of [`cmds_run`] and its wall clock ([`sent_walls`]), which orders
/// two probes' packets on one host as the server read them. Empty without `w=`.
pub fn cmds_walls(text: &str, who: &str) -> Vec<(i32, u64)> {
    let walls = sent_walls(text, who);
    let mut newest = i32::MIN;
    let mut out = Vec::new();
    for ((t, ..), w) in cmds_sent(text, who).into_iter().zip(walls) {
        if t > newest {
            newest = t;
            out.push((t, w));
        }
    }
    out
}

/// Each cmd of [`cmds_run`] and its time on the probe's script clock in ms, the wall clock from
/// the first cmd sent on the `SPAWNED` snapshot. A step that opens on a repeated `serverTime`
/// opens on the server a cmd later (coduo-vehicles.md 11.6.1). Empty without `w=` or `SPAWNED`.
pub fn cmds_script_ms(text: &str, who: &str) -> Vec<(i32, u64)> {
    let walls = sent_walls(text, who);
    let spawned = text
        .lines()
        .filter_map(|l| l.strip_prefix(who)?.trim_start().strip_prefix("SPAWNED t="))
        .find_map(|r| r.split_whitespace().next()?.parse::<i32>().ok());
    let (Some(spawned), false) = (spawned, walls.is_empty()) else {
        return Vec::new();
    };
    // The index of the first cmd sent on that snapshot.
    let mut base = 0;
    let mut at = None;
    for l in text.lines() {
        let Some(rest) = l
            .strip_prefix(who)
            .and_then(|r| r.trim_start().strip_prefix("CMDS st="))
        else {
            continue;
        };
        let f: Vec<&str> = rest.split_whitespace().collect();
        let n = 1 + f
            .iter()
            .find_map(|t| t.strip_prefix("d="))
            .map_or(0, |d| d.split(',').filter(|d| !d.is_empty()).count());
        let snaps = f.iter().find_map(|t| t.strip_prefix("snap="));
        at = snaps.into_iter().flat_map(|s| s.split(',')).find_map(|e| {
            let (k, t) = e.split_once(':')?;
            let k: usize = k.parse().ok()?;
            (t.parse::<i32>().ok()? == spawned).then_some(base + k)
        });
        if at.is_some() {
            break;
        }
        base += n;
    }
    let t0 = walls[at.expect("the SPAWNED snapshot in a snap= list")];
    let mut newest = i32::MIN;
    let mut out = Vec::new();
    for ((t, ..), w) in cmds_sent(text, who).into_iter().zip(walls) {
        if t > newest {
            newest = t;
            out.push((t, w.saturating_sub(t0) / 1000));
        }
    }
    out
}

/// Each cmd of a client's `CMDS` lines in the order sent, its `serverTime` and
/// its message's netchan sequence (`q=`, the first absolute and the steps after
/// it). Empty without `q=`.
fn cmds_seqs(text: &str, who: &str) -> Vec<(i32, u32)> {
    let mut seqs = Vec::new();
    for l in text.lines() {
        let Some(rest) = l
            .strip_prefix(who)
            .and_then(|r| r.trim_start().strip_prefix("CMDS st="))
        else {
            continue;
        };
        let Some(q) = rest.split_whitespace().find_map(|t| t.strip_prefix("q=")) else {
            return Vec::new();
        };
        let mut at = 0u32;
        for (k, d) in q.split(',').enumerate() {
            let d: u32 = d.parse().expect("a q= step");
            at = if k == 0 { d } else { at.wrapping_add(d) };
            seqs.push(at);
        }
    }
    let sent = cmds_sent(text, who);
    assert_eq!(sent.len(), seqs.len(), "{who}: a q= per cmd");
    sent.into_iter().map(|c| c.0).zip(seqs).collect()
}

/// Every cmd the server ran of the clients `who`, as `(index into who, serverTime)`, in the
/// order retail read their packets: the `RECV` lines (docs/dev/retail.md, "Receive order")
/// matched to the `q=` sequences. Dropped (`o<s>`) and stale cmds never ran.
pub fn cmds_read(text: &str, who: &[&str]) -> Vec<(usize, i32)> {
    /// How many unread cmds a match may skip, the packets lost before it.
    const LOST: usize = 8;
    let sent: Vec<Vec<(i32, u32)>> = who.iter().map(|w| cmds_seqs(text, w)).collect();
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

/// The `ct=<serverTime>:<commandTime>` pairs of a client's `CMDS` lines,
/// those prefixed `who` only, sorted by time.
pub fn cmds_ran(text: &str, who: &str) -> Vec<(i32, i32)> {
    let mut out: Vec<(i32, i32)> = text
        .lines()
        .filter_map(|l| l.strip_prefix(who))
        .filter(|r| r.trim_start().starts_with("CMDS st="))
        .flat_map(|r| r.split_whitespace())
        .filter_map(|tok| tok.strip_prefix("ct="))
        .flat_map(|list| list.split(','))
        .map(|e| {
            let (t, ct) = e.split_once(':').expect("a ct= pair");
            (
                t.parse().expect("a snapshot time"),
                ct.parse().expect("a commandTime"),
            )
        })
        .collect();
    out.sort_unstable();
    out
}
