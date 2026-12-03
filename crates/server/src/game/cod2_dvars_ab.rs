//! `probe_dvars.gsc` on ours against retail `cod2_lnxded` 1.3
//! (`crates/cod2/tests/fixtures/dvars/toujane.txt`, cod2-protocol.md
//! 15.4.1): the game's int and float dvars set off their domains on the
//! command line and from the script. Needs `COD2_DIR`.

use std::rc::Rc;

use crate::game::cod2::Cod2Level;

const GSC: &str = include_str!("../../../cod2/tests/fixtures/dvars/probe_dvars.gsc");
const RETAIL: &str = include_str!("../../../cod2/tests/fixtures/dvars/toujane.txt");

/// The `+set name value`s of the capture's `made by:` line.
fn sets(text: &str) -> Vec<(String, String)> {
    let line = text
        .lines()
        .find(|l| l.starts_with("# made by:"))
        .expect("a made by line");
    let w: Vec<&str> = line.split_whitespace().collect();
    w.windows(3)
        .filter(|t| t[0].trim_start_matches("SRV='") == "+set")
        .map(|t| (t[1].to_string(), t[2].trim_end_matches('\'').to_string()))
        .collect()
}

/// Each `+set` read back after the registration, each script set read back
/// after it, and the console's two lines for each set refused.
#[test]
fn the_game_dvars_keep_their_domains_like_retail() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let mut cvars = crate::cvars::Cvars::new();
    cvars.set("developer", "1");
    let sets = sets(RETAIL);
    assert_eq!(sets.len(), 6, "{sets:?}");
    for (k, v) in &sets {
        cvars.set(k, v);
    }
    let mut level = Cod2Level::load_with_script(
        Rc::new(fs),
        "mp_toujane",
        "probe_dvars",
        ("maps/mp/gametypes/probe_dvars".to_string(), GSC.to_string()),
        cvars,
        0,
    )
    .expect("load probe_dvars");
    let mut now = 0;
    let done = |level: &Cod2Level| {
        level
            .rt
            .script_log()
            .iter()
            .any(|l| l.contains("PROBE done"))
    };
    while now < 5_000 && !done(&level) {
        now += 50;
        level.run_frame(now);
    }
    assert!(level.rt.aborts().is_empty(), "{:?}", level.rt.aborts());
    let ours: Vec<&str> = level
        .rt
        .script_log()
        .iter()
        .map(|l| l.trim())
        .filter(|l| l.starts_with("PROBE"))
        .collect();
    let retail: Vec<&str> = RETAIL.lines().filter(|l| l.starts_with("PROBE")).collect();
    assert_eq!(ours, retail);
    let refused: String = retail
        .iter()
        .filter_map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            (w[1] == "set")
                .then(|| level.rt.host.cvars.refusal(w[2], w[3]))
                .flatten()
        })
        .collect();
    let console: String = RETAIL
        .lines()
        .filter_map(|l| l.strip_prefix("> "))
        .map(|l| format!("{l}\n"))
        .collect();
    assert_eq!(refused, console);
}
