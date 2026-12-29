//! A UO vehicle's death with riders in it against retail's
//! (`client-probes/probe_vehdie`, coduo-vehicles.md 11.2): `Scr_Vehicle_Die`'s
//! 5-point hit on each rider, who is put out where he sits and who looks for a
//! dismount spot, and the stock death scripts after it. Two clients send the
//! capture's cmds and use taps, and every line from the kill on must match. The
//! `*-free-*` captures put `freeVehicle()` in the kill's place (17.4.1).

use crate::common;

use std::time::Duration;
use vcod_common::net::protocol::PROTOCOL_V22;

/// How long after a client connects ours places him: client 0's `PROBE place`
/// time less this is how much longer ours runs alone, so that both clocks
/// agree.
const PLACED_MS: i64 = 1400;

/// Our `PROBE` lines: `probe_vehdie` on `map` with `cvars`, two axis clients on
/// the capture's clock, client 1 as much later as its placement came, up to 3 s
/// past the kill.
fn ours(map: &str, cvars: &[(&str, &str)], capture: &str) -> Option<Vec<String>> {
    ours_aborts(map, cvars, capture).map(|(lines, _)| lines)
}

/// [`ours`] with the script errors the run raised.
fn ours_aborts(
    map: &str,
    cvars: &[(&str, &str)],
    capture: &str,
) -> Option<(Vec<String>, Vec<String>)> {
    let fs = vcod_common::testing::uo_fs()?;
    let placed = |n: usize| {
        common::placed(capture.lines(), "PROBE place ", n)
            .unwrap_or_else(|| panic!("the capture's PROBE place for {n}"))
            .t as i64
    };
    let late_ms = placed(0) - common::PROBE_JOIN_MS - PLACED_MS;
    let gunner_late_ms = placed(1) - placed(0);
    let p = &PROTOCOL_V22;
    let (mut sv, mut now) = common::Boot {
        proto: Some(p),
        cvars,
        script: Some(include_str!(
            "../../gsc/tests/fixtures/semantics/client-probes/probe_vehdie.gsc"
        )),
        ..common::Boot::new(map, "probe_vehdie")
    }
    .start(fs);
    common::run_alone(&mut sv, &mut now, common::PROBE_JOIN_MS + late_ms);
    let mut l = common::Lobby::new(sv, now);
    // A corpse in the hull gets out of it a cmd at a time (coduo-vehicles.md 11.6), and the
    // gunner's turn at the kill rides how many cmds his seat has run.
    let join = |l: &mut common::Lobby, who: &str| {
        let k = l.add("axis", "kar98k_mp");
        l.peers[k].replay(capture, who);
        let times = &l.peers[k].hold.times;
        assert!(!times.is_empty(), "the capture's {who} CMDS lines");
    };
    join(&mut l, "driver");
    let mut killed = None::<i64>;
    for i in 0..3000i64 {
        l.now += Duration::from_millis(common::FRAME_MS as u64);
        if l.peers.len() == 1 && i * common::FRAME_MS >= gunner_late_ms {
            join(&mut l, "gunner");
        }
        for (k, p) in l.peers.iter_mut().enumerate() {
            if p.hold.base.is_none() {
                let log = l.sv.script_log().iter().map(String::as_str);
                p.hold.base = common::placed(log, "PROBE place ", k).map(|at| [10.0, at.yaw, 0.0]);
            }
            if let Some(cmds) = p.placed_cmds() {
                p.cl.send_cmds(&cmds);
            }
        }
        l.step(None);
        if killed.is_none()
            && l.sv
                .script_log()
                .iter()
                .any(|l| l.starts_with("PROBE kill "))
        {
            killed = Some(i);
        }
        if killed.is_some_and(|k| i - k > 60) {
            break;
        }
    }
    assert!(
        killed.is_some(),
        "the vehicle was never killed:\n{}",
        l.sv.script_log().join("")
    );
    Some((
        l.sv.script_log()
            .iter()
            .filter(|l| l.starts_with("PROBE "))
            .map(|l| l.trim_end().to_string())
            .collect(),
        l.sv.script_aborts(),
    ))
}

fn retail(text: &str) -> Vec<String> {
    text.lines()
        .filter(|l| l.starts_with("PROBE "))
        .map(str::to_string)
        .collect()
}

/// The lines from the kill on, within a second of it, each time made
/// relative to the kill's.
fn from_kill(lines: &[String]) -> Vec<String> {
    let time = |l: &str| l.split(' ').nth(2).and_then(|t| t.parse::<i32>().ok());
    let Some(kill) = lines
        .iter()
        .find(|l| l.starts_with("PROBE kill "))
        .and_then(|l| time(l))
    else {
        return Vec::new();
    };
    lines
        .iter()
        .skip_while(|l| !l.starts_with("PROBE kill "))
        .filter_map(|l| {
            let t = time(l)?;
            (t - kill <= 1000).then(|| {
                let mut w: Vec<String> = l.split(' ').map(str::to_string).collect();
                w[2] = format!("+{}", t - kill);
                w.join(" ")
            })
        })
        .collect()
}

/// Retail's lines against ours from the kill on, one for one and word for
/// word.
fn compare(retail: &[String], ours: &[String]) {
    assert_eq!(from_kill(retail), from_kill(ours));
}

#[test]
fn the_tank_killed_by_itself_puts_both_riders_out_where_they_sit() {
    let text = std::fs::read_to_string("tests/fixtures/vehicles/mp_cassino-tank-die-self-uo.txt")
        .expect("the capture");
    let r = retail(&text);
    let Some(o) = ours("mp_cassino", &[("probe_vehicletype", "panzeriv_mp")], &text) else {
        return;
    };
    compare(&r, &o);
}

#[test]
fn the_tank_killed_by_its_gunner_dismounts_the_driver() {
    let text = std::fs::read_to_string("tests/fixtures/vehicles/mp_cassino-tank-die-gunner-uo.txt")
        .expect("the capture");
    let r = retail(&text);
    let cvars = [
        ("probe_vehicletype", "panzeriv_mp"),
        ("probe_die_by", "gunner"),
    ];
    let Some(o) = ours("mp_cassino", &cvars, &text) else {
        return;
    };
    compare(&r, &o);
}

#[test]
fn the_jeep_killed_by_a_teammate_dismounts_its_driver() {
    let text = std::fs::read_to_string("tests/fixtures/vehicles/mp_peaks-jeep-die-teammate-uo.txt")
        .expect("the capture");
    let r = retail(&text);
    let cvars = [
        ("probe_vehicletype", "willyjeep_mp"),
        ("probe_die_by", "gunner"),
        ("probe_side", "75"),
        ("scr_friendlyfire", "0"),
        ("probe_riders", "1"),
    ];
    let Some(o) = ours("mp_peaks", &cvars, &text) else {
        return;
    };
    compare(&r, &o);
}

/// The stock `tank_death_player_damage` wakes on the `death` and reads `last_attacker` off
/// the freed handle, which ends retail's server (coduo-vehicles.md 17.4.1).
#[test]
fn freeing_the_occupied_tank_trips_the_stock_rider_thread() {
    let text = std::fs::read_to_string("tests/fixtures/vehicles/mp_cassino-tank-free-uo.txt")
        .expect("the capture");
    // run_probe.sh's: the error ends the thread (retail's whole server).
    let cvars = [
        ("probe_vehicletype", "panzeriv_mp"),
        ("probe_kill", "free"),
        ("developer", "1"),
    ];
    let Some((o, aborts)) = ours_aborts("mp_cassino", &cvars, &text) else {
        return;
    };
    let (r, o) = (from_kill(&retail(&text)), from_kill(&o));
    assert_eq!(r, o[..r.len().min(o.len())]);
    assert_eq!(
        aborts,
        ["maps/mp/_tankdrive_gmi::tank_death_player_damage:461: dead entity is not an object"]
    );
}

/// With the stock rider threads ended first retail's next client think reads
/// the freed record and segfaults: its lines end at the `death`.
#[test]
fn freeing_the_occupied_tank_puts_the_riders_out_where_retail_faults() {
    let text = std::fs::read_to_string("tests/fixtures/vehicles/mp_cassino-tank-free-quiet-uo.txt")
        .expect("the capture");
    let cvars = [
        ("probe_vehicletype", "panzeriv_mp"),
        ("probe_kill", "free_quiet"),
    ];
    let Some((o, aborts)) = ours_aborts("mp_cassino", &cvars, &text) else {
        return;
    };
    assert_eq!(aborts, Vec::<String>::new());
    let (r, o) = (from_kill(&retail(&text)), from_kill(&o));
    assert_eq!(r, o[..r.len()]);
    let frame: Vec<&str> = o[r.len()..]
        .iter()
        .filter(|l| l.contains(" frame "))
        .map(String::as_str)
        .collect();
    assert_eq!(frame.len(), 2, "{o:?}");
    assert!(
        frame.iter().all(|l| l.contains(" veh 0 health 100 ")),
        "{frame:?}"
    );
}
