//! `--probe-moves`: the movement script `--save-slope` records and the demo recipe walks.

use super::*;

/// One step of [`moves_script`]: from `at_ms` on, until the next step, hold
/// these inputs.
struct InputStep {
    at_ms: u64,
    buttons: u8,
    wbuttons: u8,
    forward: i8,
    right: i8,
    up: i8,
}

/// The movement script `--probe-moves` runs from where
/// `client-probes/probe_prone` puts the player on mp_carentan's street,
/// facing world yaw 0, along the street: standing jumps spaced past and inside
/// the 1.5 jump penalty, running jumps back to back, a held jump, crouch and its
/// walk, prone and its crawl, the prone press while running forward and
/// backward (1.1's dive), diagonal runs, and semi-automatic shots at the hip
/// and down the sight. A stance key holds `up` at -127, as a retail client
/// does (docs/protocol-1.1.md, "Usercmd input bits").
fn moves_script() -> Vec<InputStep> {
    use net::msg::{BUTTON_ADS, BUTTON_ATTACK, WBUTTON_CROUCH, WBUTTON_PRONE};
    const P: u8 = WBUTTON_PRONE;
    const C: u8 = WBUTTON_CROUCH;
    const A: u8 = BUTTON_ATTACK;
    const S: u8 = BUTTON_ADS;
    let step = |at_ms, buttons, wbuttons, forward, right, up: i8| InputStep {
        at_ms,
        buttons,
        wbuttons,
        forward,
        right,
        up: if wbuttons & (P | C) != 0 { -127 } else { up },
    };
    let mut v = vec![
        step(0, 0, 0, 0, 0, 0),
        // Standing jumps: one alone, then two each 900 ms after the last.
        step(1000, 0, 0, 0, 0, 127),
        step(1150, 0, 0, 0, 0, 0),
        step(4000, 0, 0, 0, 0, 127),
        step(4150, 0, 0, 0, 0, 0),
        step(4900, 0, 0, 0, 0, 127),
        step(5050, 0, 0, 0, 0, 0),
        step(5800, 0, 0, 0, 0, 127),
        step(5950, 0, 0, 0, 0, 0),
        // Running jumps, each pressed soon after the last landed.
        step(8500, 0, 0, 127, 0, 0),
        step(9300, 0, 0, 127, 0, 127),
        step(9450, 0, 0, 127, 0, 0),
        step(10100, 0, 0, 127, 0, 127),
        step(10250, 0, 0, 127, 0, 0),
        step(10900, 0, 0, 127, 0, 127),
        step(11050, 0, 0, 127, 0, 0),
        step(11600, 0, 0, 0, 0, 0),
        // A jump held for two seconds while backing up.
        step(13500, 0, 0, -127, 0, 0),
        step(14000, 0, 0, -127, 0, 127),
        step(16000, 0, 0, 0, 0, 0),
        // Crouch, crouch walk, stand.
        step(17500, 0, C, 0, 0, 0),
        step(18500, 0, C, 127, 0, 0),
        step(19500, 0, C, -127, 0, 0),
        step(20500, 0, C, 0, 0, 0),
        step(21000, 0, 0, 0, 0, 0),
        // Prone from standing, crawl, stand straight up.
        step(22500, 0, P, 0, 0, 0),
        step(24500, 0, P, 127, 0, 0),
        step(25500, 0, P, 0, 0, 0),
        step(26000, 0, 0, 0, 0, 0),
        // The prone press while running forward, then backward.
        step(28000, 0, 0, 127, 0, 0),
        step(29000, 0, P, 127, 0, 0),
        step(30500, 0, P, 0, 0, 0),
        step(31000, 0, 0, 0, 0, 0),
        step(33000, 0, 0, -127, 0, 0),
        step(34000, 0, P, -127, 0, 0),
        step(35500, 0, P, 0, 0, 0),
        step(36000, 0, 0, 0, 0, 0),
        // Crouch from a run, then a stand from prone through the crouch.
        step(38000, 0, 0, 127, 0, 0),
        step(38800, 0, C, 127, 0, 0),
        step(39800, 0, P, 0, 0, 0),
        step(41300, 0, C, 0, 0, 0),
        step(42300, 0, 0, 0, 0, 0),
        // Diagonal and strafe runs.
        step(43500, 0, 0, 127, 127, 0),
        step(44500, 0, 0, -127, -127, 0),
        step(45500, 0, 0, 0, 127, 0),
        step(46300, 0, 0, 0, -127, 0),
        step(47100, 0, 0, 0, 0, 0),
    ];
    // Shots: four hip taps, the sight raised, four more down it.
    let mut t = 48500;
    for buttons in [A, A, A, A] {
        v.push(step(t, buttons, 0, 0, 0, 0));
        v.push(step(t + 100, 0, 0, 0, 0, 0));
        t += 1200;
    }
    v.push(step(t, S, 0, 0, 0, 0));
    t += 1000;
    for _ in 0..4 {
        v.push(step(t, S | A, 0, 0, 0, 0));
        v.push(step(t + 100, S, 0, 0, 0, 0));
        t += 1200;
    }
    v.push(step(t, 0, 0, 0, 0, 0));
    v.push(step(t + 2000, 0, 0, 0, 0, 0));
    v
}

/// How long after the first spawned snapshot the script starts:
/// `probe_prone.gsc` places the player within about a second of the spawn.
const PLACE_WAIT: Duration = Duration::from_millis(3000);

/// Runs [`moves_script`], its view held at world yaw 0.
pub(super) struct MovesScript {
    first_spawned: Option<Instant>,
    started: Option<Instant>,
    steps: Vec<InputStep>,
    done: bool,
}

impl Default for MovesScript {
    fn default() -> Self {
        Self {
            first_spawned: None,
            started: None,
            steps: moves_script(),
            done: false,
        }
    }
}

impl MovesScript {
    pub(super) fn running(&self) -> bool {
        !self.done
    }

    /// The capture opens once the script starts, so the teleport is not in it.
    pub(super) fn recording(&self) -> bool {
        self.started.is_some()
    }

    pub(super) fn cmd(&self, now: Instant) -> net::msg::UserCmd {
        let Some(started) = self.started else {
            return net::msg::NULL_USERCMD;
        };
        let ms = now.duration_since(started).as_millis() as u64;
        let i = self.steps.iter().rposition(|s| s.at_ms <= ms).unwrap_or(0);
        let cur = &self.steps[i];
        net::msg::UserCmd {
            forward: cur.forward,
            right: cur.right,
            up: cur.up,
            buttons: cur.buttons,
            wbuttons: cur.wbuttons,
            ..net::msg::NULL_USERCMD
        }
    }

    /// Feeds a spawned player's snapshot in; true once the script is over.
    pub(super) fn step(&mut self, now: Instant, snap: &net::snapshot::Snapshot) -> bool {
        let Some(started) = self.started else {
            let first = *self.first_spawned.get_or_insert(now);
            if now.duration_since(first) >= PLACE_WAIT {
                self.started = Some(now);
                let o = snap.ps.origin(wire());
                println!("MOVES start at [{:.1},{:.1},{:.1}]", o[0], o[1], o[2]);
            }
            return false;
        };
        let end = self.steps.last().map_or(0, |s| s.at_ms);
        self.done = now.duration_since(started).as_millis() as u64 >= end;
        self.done
    }
}
