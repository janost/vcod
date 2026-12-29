//! `iCompassFriendInfo` on the wire: the teammate a client's snapshot lacks, at
//! the spots `client-probes/probe_compass` measured on retail mp_harbor
//! (cod11-hud-protocol.md 9, "Compass friendlies").

use crate::common;

use common::Lobby;
use vcod_common::net::msg::NULL_USERCMD;
use vcod_common::net::protocol::PROTOCOL_V1;

const MAP: &str = "mp_harbor";

/// Two allies on harbor, slot 0 the viewer.
fn pair() -> Option<Lobby> {
    let fs = vcod_common::testing::game_fs_11()?;
    let mosin = ("allies", "mosin_nagant_mp");
    let boot = common::Boot::new(MAP, "tdm").start(fs);
    Some(Lobby::pair(boot, mosin, mosin))
}

#[test]
fn an_out_of_view_teammate_is_packed_as_retail_packs_it() {
    let Some(mut l) = pair() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let p = &PROTOCOL_V1;
    let [na, nb] = [0, 1].map(|i| l.peers[i].num());
    // Viewer slot and teammate placed, three frames stepped: the viewer's
    // `iCompassFriendInfo` and `eFlags`.
    let after = |l: &mut Lobby, at: Option<[f32; 3]>| {
        if let Some(at) = at {
            l.sv.place_client(na, [-7352.0, -7976.0, 0.125], 0.0);
            l.sv.place_client(nb, at, 0.0);
        }
        for _ in 0..3 {
            l.frame(&[NULL_USERCMD; 2]);
        }
        let ps = &l.snap(0).ps;
        (
            ps.field_i32(p, "iCompassFriendInfo") as u32,
            ps.field_i32(p, "eFlags"),
        )
    };
    // Out of view, in range: retail sent 0x00a08f01 with the teammate in
    // slot 1.
    let (info, ef) = after(&mut l, Some([-8136.0, -7712.0, 0.125]));
    assert_eq!(info, 0x00a08f00 | nb as u32);
    assert_eq!(ef & 0x100000, 0);
    // Its `pingPlayer` bit reaches the viewer as `eFlags` 0x100000.
    l.sv.test_ping_player(nb);
    assert_eq!(after(&mut l, None).1 & 0x100000, 0x100000);
    // Past -1022 on x: y scaled with it, x clamped (retail 0x004a8001).
    let (info, _) = after(&mut l, Some([-9104.0, -8712.0, 0.125]));
    assert_eq!(info, 0x004a8000 | nb as u32);
    // In view: nothing.
    assert_eq!(after(&mut l, Some([-6784.0, -7416.0, 0.125])).0, 0);
}

/// Each end frame packs its compass in slot order, so a higher slot's entity is
/// still its last end frame's (cod11-hud-protocol.md, "Compass friendlies").
#[test]
fn a_lower_slot_reads_a_higher_ones_end_frame_a_frame_late() {
    for dies_high in [true, false] {
        let Some(mut l) = pair() else {
            return;
        };
        let p = &PROTOCOL_V1;
        let [na, nb] = [0, 1].map(|i| l.peers[i].num());
        assert!(na < nb);
        l.sv.place_client(na, [-7352.0, -7976.0, 0.125], 0.0);
        l.sv.place_client(nb, [-8136.0, -7712.0, 0.125], 0.0);
        let step = |l: &mut Lobby, frames: usize| {
            for _ in 0..frames {
                l.frame(&[NULL_USERCMD; 2]);
            }
            let info = |i| l.snap(i).ps.field_i32(p, "iCompassFriendInfo");
            (info(0), info(1))
        };
        let (a, b) = step(&mut l, 3);
        assert!(a != 0 && b != 0, "both out of view: {a:#x} {b:#x}");
        l.sv.test_set_client_session(if dies_high { nb } else { na }, "dead");
        let (a, b) = step(&mut l, 1);
        if dies_high {
            assert_ne!(a, 0, "the lower viewer still reads the higher slot");
        } else {
            assert_eq!(b, 0, "the higher viewer reads the lower slot's end frame");
        }
        let (a, _) = step(&mut l, 1);
        if dies_high {
            assert_eq!(a, 0, "a frame later");
        }
    }
}
