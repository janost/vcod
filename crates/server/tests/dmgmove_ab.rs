//! A player a damage callback moves into another player, and the cmds behind it
//! in that frame, against 1.1d, 1.5b and UO (`client-probes/probe_dmgmove`,
//! cod11-player-clip.md 13.6). Ours runs every cmd on retail's side of each
//! frame, in retail's receive order (`RECV`, docs/dev/retail.md "Receive
//! order"). Exact from each drop to the first frame after the landing; later
//! frames ride `StuckInClient`'s push, a `rand()` draw (6.4).

use crate::common;

use vcod_common::net::msg::UserCmd;

const SCRIPT: &str =
    include_str!("../../gsc/tests/fixtures/semantics/client-probes/probe_dmgmove.gsc");
const RETAIL_11: &str = include_str!("fixtures/playerstate/mp_carentan-dm-dmgmove-1.1.txt");
const RETAIL_15: &str = include_str!("fixtures/playerstate/mp_carentan-dm-dmgmove-1.5.txt");
const RETAIL_UO: &str = include_str!("fixtures/playerstate/mp_carentan-dm-dmgmove-uo.txt");

/// How long before a client's first playing snapshot ours starts its join.
fn join_lead_ms(fs: &vcod_common::pk3::Pk3Fs) -> i64 {
    match vcod_server::server::install_protocol(fs).transport.version {
        1 => 800,
        6 => 1000,
        _ => 1150,
    }
}

/// A client's `SPAWNED` line: its first playing snapshot's time and origin.
fn spawned(fixture: &str, who: &str) -> (i64, [f32; 3]) {
    let l = fixture
        .lines()
        .filter_map(|l| l.strip_prefix(who))
        .find_map(|l| l.trim_start().strip_prefix("SPAWNED t="))
        .unwrap_or_else(|| panic!("{who}: a SPAWNED line"));
    let t = l.split_whitespace().next().unwrap().parse().unwrap();
    let o = l
        .split_whitespace()
        .find_map(|t| t.strip_prefix("origin="))
        .unwrap();
    let v: Vec<f32> = o.split(',').map(|x| x.parse().unwrap()).collect();
    (t, [v[0], v[1], v[2]])
}

/// The map's spawn point nearest `at`, which the capture's client stood on.
fn nearest_spawn(fs: &vcod_common::pk3::Pk3Fs, at: [f32; 3]) -> common::SpawnAt {
    let d = |p: &[f32; 3]| (0..3).map(|i| (p[i] - at[i]).powi(2)).sum::<f32>();
    common::spawn_points(fs, "mp_carentan")
        .into_iter()
        .min_by(|a, b| d(&a.0).total_cmp(&d(&b.0)))
        .expect("a spawn point")
}

/// The script's log under ours, both clients replaying the capture's cmds.
fn ours(fs: vcod_common::pk3::Pk3Fs, fixture: &str) -> Vec<String> {
    let proto = vcod_server::server::install_protocol(&fs);
    let map = "mp_carentan";
    let lead = join_lead_ms(&fs);
    let (host_t, host_at) = spawned(fixture, "host");
    let (faller_t, faller_at) = spawned(fixture, "faller");
    let pins = vec![
        vec![Some(nearest_spawn(&fs, host_at))],
        vec![Some(nearest_spawn(&fs, faller_at))],
    ];
    let (mut sv, mut now) = common::Boot {
        proto: Some(proto),
        script: Some(SCRIPT),
        ..common::Boot::new(map, "probe_dmgmove")
    }
    .start(fs);
    sv.pin_spawns(pins);
    common::run_alone(&mut sv, &mut now, host_t - lead);
    let mut lobby = common::Lobby::new(sv, now);
    lobby.add("allies", "m1carbine_mp");
    let who = ["host", "faller"];
    let mut holds = who.map(|w| common::ProbeHold {
        aim: true,
        framed: true,
        times: common::Cmds::parse(fixture, w).times(),
        ran: common::Cmds::parse(fixture, w).ran(),
        ..Default::default()
    });
    let pressed = who.map(|w| common::Cmds::parse(fixture, w).inputs());
    // Each cmd's place in retail's read order, keyed (slot, serverTime).
    let read: std::collections::HashMap<(usize, i32), usize> = common::cmds_read(fixture, &who)
        .into_iter()
        .enumerate()
        .map(|(i, k)| (k, i))
        .collect();
    let mut live_at = [None; 2];
    let mut frames = 0i64;
    lobby.run_until_done(4000, |l| {
        if l.peers.len() < 2 && frames * common::FRAME_MS >= faller_t - host_t {
            l.add("allies", "m1carbine_mp");
        }
        frames += 1;
        let mut batch: Vec<(usize, UserCmd)> = Vec::new();
        for (k, peer) in l.peers.iter_mut().enumerate() {
            let live = peer.live();
            if live && live_at[k].is_none() {
                live_at[k] = peer.cl.snapshots().newest().map(|s| s.server_time);
            }
            if live {
                let d = peer.input;
                for mut c in holds[k].cmds(&peer.cl, d.buttons) {
                    // The captured buttons of the cmd; the keys are the
                    // script's `PROBE_IN`, which the capture does not log.
                    let p = &pressed[k];
                    let (b, wb, up) = match p.partition_point(|e| e.0 <= c.server_time) {
                        0 if p.is_empty() => (d.buttons, d.wbuttons, d.up),
                        0 => (0, 0, 0),
                        i => p[i - 1].1,
                    };
                    c.buttons = b;
                    c.wbuttons = wb;
                    c.up = up;
                    c.forward = d.forward;
                    c.right = d.right;
                    batch.push((k, c));
                }
            } else if let Some(c) = peer.cl.send_frame(&UserCmd::default()) {
                holds[k].last = c.server_time;
            }
        }
        if !batch.is_empty()
            && batch
                .iter()
                .all(|(k, c)| read.contains_key(&(*k, c.server_time)))
        {
            // One cmd a packet, in the order retail read them.
            batch.sort_by_key(|(k, c)| read[&(*k, c.server_time)]);
        }
        l.step_read(&[], batch);
    });
    lobby.log()
}

/// Each trial's lines from its `drop` to the first frame after its `hurt`,
/// each time made the drop's offset and each frame's lines sorted.
fn trials(log: &[String]) -> Vec<Vec<String>> {
    let time = |l: &str| l.split(' ').nth(2).and_then(|t| t.parse::<i32>().ok());
    let mut out = Vec::new();
    for (i, l) in log.iter().enumerate() {
        if !l.starts_with("PROBE drop ") {
            continue;
        }
        let t0 = time(l).unwrap();
        let hurt = log[i..]
            .iter()
            .find(|l| l.starts_with("PROBE hurt "))
            .and_then(|l| time(l))
            .expect("a landing");
        let end = hurt + common::FRAME_MS as i32;
        let mut rows: Vec<(i32, String)> = log[i..]
            .iter()
            .filter(|l| time(l).is_some_and(|t| t <= end))
            .take_while(|l| !l.starts_with("PROBE done"))
            .map(|l| {
                let t = time(l).unwrap();
                let mut f: Vec<&str> = l.split(' ').collect();
                let rel = (t - t0).to_string();
                f[2] = &rel;
                (t, f.join(" "))
            })
            .collect();
        rows.sort();
        out.push(rows.into_iter().map(|r| r.1).collect());
    }
    out
}

fn check(fs: Option<vcod_common::pk3::Pk3Fs>, fixture: &str) {
    let Some(fs) = fs else {
        return;
    };
    let retail: Vec<String> = fixture
        .lines()
        .filter(|l| l.starts_with("PROBE "))
        .map(str::to_string)
        .collect();
    let log = ours(fs, fixture);
    let (theirs, mine) = (trials(&retail), trials(&log));
    assert_eq!(theirs.len(), 8, "the capture's eight trials");
    assert_eq!(mine.len(), theirs.len(), "ours ran every trial");
    let mut bad = Vec::new();
    for (k, (want, got)) in theirs.iter().zip(&mine).enumerate() {
        if want != got {
            bad.push(format!(
                "trial {k}:\n  retail {}\n  ours   {}",
                want.join("\n         "),
                got.join("\n         ")
            ));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn a_cmd_behind_a_callbacks_move_starts_where_it_put_him_on_11() {
    check(vcod_common::testing::game_fs_11(), RETAIL_11);
}

#[test]
fn a_cmd_behind_a_callbacks_move_starts_where_it_put_him_on_15() {
    let fs = vcod_common::testing::game_fs_15();
    check(fs, RETAIL_15);
}

#[test]
fn a_cmd_behind_a_callbacks_move_starts_where_it_put_him_on_uo() {
    check(vcod_common::testing::uo_fs(), RETAIL_UO);
}
