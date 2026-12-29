//! Spectator follow: which client a spectator's view rides, how the buttons
//! move it, and where the spectator is left when it lets go
//! (docs/research/cod11-spectator-follow.md).

use glam::Vec3;
use vcod_common::collision::CollisionWorld;
use vcod_common::net::flags::PMF_OWN_VIEW;
use vcod_common::net::msg::PsField;
// The one `eFlags` bit the spectator keeps from its own word across the copy.
use vcod_common::net::flags::EF_VOTED;
pub use vcod_common::net::flags::{PMF_FOLLOW, PMF_FORCED_FOLLOW};
use vcod_common::net::msg;
use vcod_common::net::protocol::Cod1Wire;

/// A client's `sessionstate`, the word `ClientEndFrame` branches on.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SessionState {
    #[default]
    Playing,
    Dead,
    Spectator,
    Intermission,
}

impl SessionState {
    pub fn from_script(s: &str) -> Option<SessionState> {
        Some(match s {
            "playing" => SessionState::Playing,
            "dead" => SessionState::Dead,
            "spectator" => SessionState::Spectator,
            "intermission" => SessionState::Intermission,
            _ => return None,
        })
    }
}

/// What script left on a client that the follow reads.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Session {
    pub state: SessionState,
    /// `spectatorclient`, the forced follow; negative for none.
    pub spectator_client: i32,
    /// `archivetime` in milliseconds: how far back a follow's copy is taken
    /// from, the killcam's replay age.
    pub archive_ms: i32,
    /// 1.5's `allowSpectateTeam` mask; 0, everything allowed, on 1.1.
    pub no_spectate: u8,
}

/// `TEAM_*` number `G_ClientCanSpectateTeam` (1.5 game.mp 0x3a36d) takes for
/// free flight.
pub const FREELOOK: i32 = 4;

/// `G_ClientCanSpectateTeam`: bit `1 << team` of the mask refuses it.
pub fn can_spectate(no_spectate: u8, team: i32) -> bool {
    (i32::from(no_spectate) >> team) & 1 == 0
}

impl Session {
    /// A client with no script entity: the state its sim is in, no forced
    /// follow.
    pub fn unscripted(spectator: bool) -> Self {
        Session {
            state: if spectator {
                SessionState::Spectator
            } else {
                SessionState::Playing
            },
            spectator_client: -1,
            archive_ms: 0,
            no_spectate: 0,
        }
    }
}

/// The follow state `gclient_t` keeps for a spectator.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Follow {
    /// `client+0x21d4`, the client being followed or cycled to.
    pub target: Option<usize>,
    /// `pm_flags` 0x10000 as the last end frame left it: the copy landed.
    pub on: bool,
    /// `pm_flags` 0x20000 as the last end frame left it.
    pub forced: bool,
    /// What the last copy put in the spectator's playerstate, which
    /// `StopFollowing` and `ClientEndFrame`'s spawn arm read back.
    pub copied: Option<Copied>,
}

/// The followed client as the last copy had it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Copied {
    pub eye: [f32; 3],
    /// Degrees, wire convention.
    pub angles: [f32; 3],
    pub origin: [f32; 3],
    pub velocity: [f32; 3],
    /// `eFlags` 0x8, the teleport bit, of the copy.
    pub teleport_bit: bool,
    /// The archived frame the copy came from, `None` for a live one.
    pub frame: Option<i32>,
}

/// `Cmd_FollowCycle_f` (0x4902c): from the current target (slot 0 with none) in
/// `dir`, wrapping at `max_clients`, the first slot `followable` accepts. The
/// start slot is tried last.
pub fn cycle(
    current: Option<usize>,
    dir: i32,
    max_clients: usize,
    mut followable: impl FnMut(usize) -> bool,
) -> Option<usize> {
    let n = max_clients as i32;
    if n == 0 {
        return None;
    }
    let start = current.map_or(0, |c| c as i32);
    let mut i = start;
    loop {
        i += dir;
        if i >= n {
            i = 0;
        }
        if i < 0 {
            i = n - 1;
        }
        if followable(i as usize) {
            return Some(i as usize);
        }
        if i == start {
            return None;
        }
    }
}

/// `StopFollowing`'s spot (`game.mp.i386.so` 0x46a28): a capsule of radius 8
/// swept from the followed eye 40 units back along the view and 10 up, and
/// the view pitched 15 degrees down. `view` is in degrees, wire convention.
pub fn stop_spot(
    collision: Option<&CollisionWorld>,
    eye: [f32; 3],
    view: [f32; 3],
) -> ([f32; 3], [f32; 3]) {
    let axis = vcod_common::x87::angles_to_axis(view.into());
    let eye = Vec3::from(eye);
    let end = eye + axis[0] * -40.0 + axis[2] * 10.0;
    let spot = match collision {
        Some(w) => {
            w.box_trace(eye, end, Vec3::splat(-8.0), Vec3::splat(8.0))
                .endpos
        }
        None => end,
    };
    (spot.into(), [view[0] + 15.0, view[1], view[2]])
}

/// The playerstate fields `ClientEndFrame`'s playing and dead arm writes
/// (0x40f45 onward): a follower numbered below its target copies them before
/// that end frame has run (cod11-spectator-follow.md 5).
const END_FRAME_FIELDS: [PsField; 12] = [
    PsField::PmType,
    PsField::Gravity,
    PsField::Speed,
    PsField::ViewmodelIndex,
    PsField::DamageEvent,
    PsField::DamageYaw,
    PsField::DamagePitch,
    PsField::DamageCount,
    PsField::ServerCursorHint,
    PsField::ServerCursorHintVal,
    PsField::ServerCursorHintString,
    PsField::ICompassFriendInfo,
];

/// A copy taken ahead of the target's own end frame: `last`'s
/// [`END_FRAME_FIELDS`] over `ps`.
pub fn before_end_frame(ps: &mut msg::PlayerState, last: &msg::PlayerState, p: &Cod1Wire) {
    for f in END_FRAME_FIELDS {
        ps.set(p, f, last.get(p, f));
    }
}

/// The flag patch `SpectatorClientEndFrame` puts on the copied playerstate
/// (0x408e0..0x40910): own view off, follow on, forced as asked, and
/// `eFlags` 0x20000 from the spectator's own word.
pub fn patch_wire(ps: &mut msg::PlayerState, p: &Cod1Wire, forced: bool, own_eflags: i32) {
    let pm_flags = (ps.get(p, PsField::PmFlags) & !PMF_OWN_VIEW)
        | PMF_FOLLOW
        | if forced { PMF_FORCED_FOLLOW } else { 0 };
    ps.set(p, PsField::PmFlags, pm_flags);
    let eflags = (ps.get(p, PsField::EFlags) & !EF_VOTED) | (own_eflags & EF_VOTED);
    ps.set(p, PsField::EFlags, eflags);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_frame_fields_are_on_every_protocol() {
        for p in vcod_common::net::protocol::Cod1Wire::ALL {
            for f in END_FRAME_FIELDS {
                assert!(f.slot(p).is_some(), "{f:?} on {}", p.transport.version);
            }
        }
    }

    /// Spectator in slot 2 of 8, players in 0 and 1
    /// (cod11-spectator-follow.md).
    #[test]
    fn the_cycle_walks_the_slots_the_retail_run_walked() {
        let playing = |s: usize| s < 2;
        let first = cycle(None, 1, 8, playing);
        assert_eq!(first, Some(1));
        let second = cycle(first, 1, 8, playing);
        assert_eq!(second, Some(0));
        assert_eq!(cycle(second, -1, 8, playing), Some(1));
    }

    #[test]
    fn the_start_slot_is_tried_last() {
        assert_eq!(cycle(Some(3), 1, 8, |s| s == 3), Some(3));
        assert_eq!(cycle(None, 1, 8, |s| s == 0), Some(0));
        assert_eq!(cycle(Some(3), -1, 8, |_| false), None);
    }

    #[test]
    fn the_stop_spot_backs_off_the_eye_and_pitches_down() {
        let (spot, view) = stop_spot(None, [720.0, -32.0, 52.1], [0.0, 0.0, 0.0]);
        assert_eq!(spot, [680.0, -32.0, 62.1]);
        assert_eq!(view, [15.0, 0.0, 0.0]);
    }

    #[test]
    fn a_wall_behind_shortens_the_back_off() {
        let wall = vcod_common::collision::test_world(&[(
            Vec3::new(600.0, -200.0, -100.0),
            Vec3::new(690.0, 200.0, 200.0),
        )]);
        let (spot, _) = stop_spot(Some(&wall), [720.0, -32.0, 52.1], [0.0, 0.0, 0.0]);
        assert!(spot[0] > 690.0 && spot[0] < 720.0, "{spot:?}");
    }

    #[test]
    fn the_patch_swaps_own_view_for_follow() {
        let p = &vcod_common::net::protocol::PROTOCOL_V1;
        let mut ps = msg::PlayerState::null(p);
        let pm = msg::PlayerState::field_index(p, "pm_flags").unwrap();
        let ef = msg::PlayerState::field_index(p, "eFlags").unwrap();
        ps.fields[pm] = PMF_OWN_VIEW | 0x2;
        ps.fields[ef] = 0x20018;
        patch_wire(&mut ps, p, false, 0x18);
        assert_eq!((ps.fields[pm], ps.fields[ef]), (0x10002, 0x18));
        patch_wire(&mut ps, p, true, 0x20000);
        assert_eq!((ps.fields[pm], ps.fields[ef]), (0x30002, 0x20018));
    }
}
