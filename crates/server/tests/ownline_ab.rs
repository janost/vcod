//! Whether a gunner's round meets his own body, against retail 1.1d
//! (`client-probes/probe_ownline`): one gunner sweeps mp_carentan's gun over
//! both arcs with the trigger held (cod11-turrets.md 6.3).

use crate::common;

/// The `PROBE` lines of a log.
fn probe_lines<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    lines.filter(|l| l.starts_with("PROBE")).collect()
}

/// How long after the client connects ours places him: with it both clocks
/// agree and his cmds go out on the capture's `CMDS` times.
const PLACED_MS: i64 = 800;

/// The probe's `PROBE` lines on ours, one allied `--probe-uo-weapon direct` client on `capture`'s
/// clock and `gunner CMDS`, up to `PROBE done`. His cmds split the drop from the first placement,
/// and the placement on the gun starts where it lands (cod11-combat.md 3.6).
fn ours(fs: vcod_common::pk3::Pk3Fs, capture: &str, cvars: &[(&str, &str)]) -> Vec<String> {
    let proto = vcod_server::server::install_protocol(&fs);
    let (map, probe) = ("mp_carentan", "probe_ownline");
    let src = common::client_probe(probe);
    let (mut sv, mut now) = common::Boot {
        proto: Some(proto),
        cvars,
        script: Some(&src),
        ..common::Boot::new(map, probe)
    }
    .start(fs);
    let placed: i64 = capture
        .lines()
        .find_map(|l| l.strip_prefix("PROBE player "))
        .and_then(|r| r.split_whitespace().nth(1)?.parse().ok())
        .expect("the capture's PROBE player time");
    common::run_alone(&mut sv, &mut now, placed - PLACED_MS);
    let mut lobby = common::Lobby::new(sv, now);
    lobby.add("allies", "m1carbine_mp");
    lobby.peers[0].hold = common::ProbeHold {
        aim: true,
        framed: true,
        times: common::Cmds::parse(capture, "gunner").times(),
        ran: common::Cmds::parse(capture, "gunner").ran(),
        ..Default::default()
    };
    // The placement shares his spawn's frame, and the cmds run at the spawn
    // point leave him moving (coduo-vehicles.md 11.6, "The first drop").
    let mut spawn_vel: Option<[f32; 3]> = capture
        .lines()
        .find_map(|l| l.strip_prefix("gunner SPAWNED "))
        .and_then(|l| l.split_whitespace().find_map(|w| w.strip_prefix("vel=")))
        .map(|v| {
            let v: Vec<f32> = v
                .split(',')
                .map(|c| c.parse().expect("a velocity"))
                .collect();
            [v[0], v[1], v[2]]
        });
    lobby.run_until_done(3000, |l| {
        l.peers[0].send_probe();
        l.step(None);
        if spawn_vel.is_some()
            && l.sv
                .script_log()
                .iter()
                .any(|l| l.starts_with("PROBE player "))
        {
            l.sv.test_set_client_velocity(0, spawn_vel.take().unwrap());
        }
    });
    lobby.log()
}

/// Both sides' lines past the mount: `PROBE` lines but the origin rows,
/// and the origin rows up to `PROBE done` (retail's server runs on past
/// it, ours stops there).
fn sides(retail: &str, cvars: &[(&str, &str)]) -> Option<(Vec<String>, Vec<String>)> {
    let fs = vcod_common::testing::game_fs_11()?;
    let ours = ours(fs, retail, cvars);
    let done: i64 = retail
        .lines()
        .find_map(|l| l.strip_prefix("PROBE done "))
        .and_then(|t| t.trim().parse().ok())
        .expect("retail's PROBE done");
    let r = probe_lines(retail.lines())
        .into_iter()
        .filter(|l| {
            l.strip_prefix("PROBE at ")
                .and_then(|t| t.split_whitespace().next()?.parse::<i64>().ok())
                .is_none_or(|t| t <= done)
        })
        .map(str::to_string)
        .collect();
    Some((r, ours))
}

fn read(name: &str) -> String {
    std::fs::read_to_string(format!("tests/fixtures/ownline/{name}")).expect("the capture")
}

fn is_at(l: &str) -> bool {
    l.starts_with("PROBE at ")
}

/// Every line but the gunner's origin rows word for word; the rows start on the
/// same frames.
#[test]
fn a_gunner_never_meets_his_own_round_on_retail() {
    let Some((r, o)) = sides(&read("mp_carentan-1.1.txt"), &[]) else {
        return;
    };
    let rest = |v: &[String]| -> Vec<String> { v.iter().filter(|l| !is_at(l)).cloned().collect() };
    assert!(
        !r.iter().any(|l| l.starts_with("PROBE hit ")),
        "retail logged a hit"
    );
    assert_eq!(rest(&r), rest(&o));
}

/// The gunner's origin rows of `name` (`cvars` on top of the probe's)
/// against ours, each within a float step at 2048 (gunduel's rows read
/// retail's to one, cod11-turrets.md 13.10).
fn placement(name: &str, cvars: &[(&str, &str)]) {
    let Some((r, o)) = sides(&read(name), cvars) else {
        return;
    };
    let fine = |c: &str| -> f64 {
        let (neg, c) = c.strip_prefix('-').map_or((false, c), |c| (true, c));
        let p: Vec<f64> = c.split(':').map(|x| x.parse().expect("a number")).collect();
        let v = p[0] + p[1] / 1e3 + p[2] / 1e9;
        if neg { -v } else { v }
    };
    let (at_r, at_o): (Vec<&String>, Vec<&String>) = (
        r.iter().filter(|l| is_at(l)).collect(),
        o.iter().filter(|l| is_at(l)).collect(),
    );
    assert_eq!(at_r.len(), at_o.len(), "origin row counts");
    let off: Vec<String> = at_r
        .iter()
        .zip(&at_o)
        .filter(|(a, b)| {
            let (wa, wb): (Vec<&str>, Vec<&str>) = (
                a.split_whitespace().collect(),
                b.split_whitespace().collect(),
            );
            wa[..4] != wb[..4]
                || wa[4]
                    .split(',')
                    .zip(wb[4].split(','))
                    .any(|(x, y)| (fine(x) - fine(y)).abs() > 2.5e-4)
        })
        .map(|(a, b)| format!("retail {a}\nours   {b}"))
        .collect();
    assert!(off.is_empty(), "{} rows off\n{}", off.len(), off.join("\n"));
}

/// The same sweep with the trigger up: every frame's placement is retail's.
#[test]
fn a_sweeping_gunner_is_placed_where_retail_places_him() {
    placement("mp_carentan-nofire-1.1.txt", &[("probe_nofire", "1")]);
}

/// `fire_30left` keys a second root spot, and the placement reads each leaf's
/// root at the group's own time (cod11-turrets.md 7.2).
#[test]
fn a_firing_gunner_is_placed_where_retail_places_him() {
    placement("mp_carentan-1.1.txt", &[]);
}
