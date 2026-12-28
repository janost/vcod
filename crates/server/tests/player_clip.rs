//! Live players block each other, dead and spectating ones do not, and the
//! entity `solid` each is sent follows its stance (cod11-player-clip.md).

use crate::common;

use common::{Lobby, Peer, holding};
use vcod_common::movetrace::Body;
use vcod_common::net::NetState;
use vcod_common::net::msg::{NULL_USERCMD, UserCmd, WBUTTON_CROUCH, WBUTTON_PRONE};
use vcod_common::net::protocol::PROTOCOL_V1;
use vcod_server::Server;

const MAP: &str = "mp_carentan";
const A: usize = 0;
const B: usize = 1;

fn origin(p: &Peer) -> [f32; 3] {
    p.ps().origin(&PROTOCOL_V1)
}

/// A's entity in B's newest snapshot, `None` when B is not sent A.
fn a_seen_by_b(l: &Lobby) -> Option<&vcod_common::net::msg::EntityState> {
    let na = l.peers[A].num() as u32;
    l.peers[B].cl.snapshots().newest()?.entities.get(&na)
}

fn solid_of_a_seen_by_b(l: &Lobby) -> Option<i32> {
    Some(a_seen_by_b(l)?.field_i32(&PROTOCOL_V1, "solid"))
}

/// A's `pos.trDelta` (its wire velocity) as B is sent it.
fn vel_of_a_seen_by_b(l: &Lobby) -> Option<[f32; 2]> {
    let e = a_seen_by_b(l)?;
    Some([
        e.field_f32(&PROTOCOL_V1, "pos.trDelta[0]"),
        e.field_f32(&PROTOCOL_V1, "pos.trDelta[1]"),
    ])
}

fn dist_xy(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

/// `holding` looking along `yaw`. The client sends absolute view angles and
/// subtracts `delta_angles` itself.
fn facing(p: &Peer, yaw: f32) -> UserCmd {
    UserCmd {
        angles: [0, (yaw * 65536.0 / 360.0) as i32 & 0xffff, 0],
        ..holding(&p.cl)
    }
}

/// A frame with both holding their weapon and no input.
fn idle(l: &mut Lobby) {
    let cmds = [holding(&l.peers[A].cl), holding(&l.peers[B].cl)];
    l.frame(&cmds);
}

fn server() -> Option<Lobby> {
    let fs = vcod_common::testing::game_fs_11()?;
    let (sv, now) = common::Boot {
        prep: Some(&common::pin_carentan_pair),
        ..common::Boot::new(MAP, "dm")
    }
    .start(fs);
    Some(Lobby::new(sv, now))
}

/// Both clients joined as allied carbines.
fn joined() -> Option<Lobby> {
    let mut l = server()?;
    l.add("allies", "m1carbine_mp");
    l.add("allies", "m1carbine_mp");
    l.join_all();
    Some(l)
}

/// B joined, A connected and never answering the team menu, so it stays the
/// spectator the connect made it.
fn joined_beside_a_spectator() -> Option<Lobby> {
    let mut l = server()?;
    // A stays a spectator, so B alone spawns, on the spot A takes in `joined`.
    common::pin_spawns_at(&mut l.sv, &[&[], &[common::CARENTAN_NORTH]]);
    l.add_spectator();
    l.add("allies", "m1carbine_mp");
    for _ in 0..600 {
        l.frame(&[NULL_USERCMD, NULL_USERCMD]);
        if l.peers[B].settled(l.now) {
            break;
        }
    }
    let join = l.peers[B].join.as_ref().expect("B joins");
    assert!(join.settled(l.now), "{}", join.summary());
    Some(l)
}

/// A yaw from `spot` along which the map is open and flat for 200 units (60
/// behind), and the ground 150 units out. Spawns are random, so the
/// direction is searched.
fn open_line(sv: &Server, spot: [f32; 3]) -> (f32, [f32; 3]) {
    for i in 0..16 {
        let yaw = i as f32 * 22.5;
        // Behind A too, so a walk that passes through has room to show it.
        if !sv.test_clear_line(spot, yaw, 200.0) || !sv.test_clear_line(spot, yaw + 180.0, 60.0) {
            continue;
        }
        let (s, c) = yaw.to_radians().sin_cos();
        let at = |d: f32| [spot[0] + c * d, spot[1] + s * d, spot[2] + 16.0];
        let flat = (1..=8).all(|k| {
            sv.test_ground_under(at(k as f32 * 25.0))
                .is_some_and(|g| (g[2] - spot[2]).abs() < 0.5)
        });
        if let (true, Some(far)) = (flat, sv.test_ground_under(at(150.0))) {
            return (yaw, far);
        }
    }
    panic!("no open flat line from {spot:?}");
}

/// Where B stands along the line from A's spot, in units from A's feet.
fn along(spot: [f32; 3], yaw: f32, p: [f32; 3]) -> f32 {
    let (s, c) = yaw.to_radians().sin_cos();
    (p[0] - spot[0]) * c + (p[1] - spot[1]) * s
}

/// B is put at `far` facing A's spot and runs at it; A holds still. Returns
/// where B ended along the line, in units from A's feet.
fn run_b_at_a(l: &mut Lobby, a_spot: [f32; 3], yaw: f32, far: [f32; 3], frames: usize) -> f32 {
    let nb = l.peers[B].num();
    l.sv.place_client(nb, far, yaw + 180.0);
    for _ in 0..frames {
        let hold = facing(&l.peers[A], yaw);
        let run = UserCmd {
            forward: 127,
            ..facing(&l.peers[B], yaw + 180.0)
        };
        l.frame(&[hold, run]);
    }
    along(a_spot, yaw, origin(&l.peers[B]))
}

#[test]
fn a_walk_into_a_standing_player_stops_at_thirty_units() {
    let Some(mut r) = joined() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let spot = origin(&r.peers[A]);
    let (yaw, far) = open_line(&r.sv, spot);
    r.sv.place_client(r.peers[A].num(), spot, yaw);
    let d = run_b_at_a(&mut r, spot, yaw, far, 30);
    assert!(
        (30.0..=31.0).contains(&d),
        "B stopped {d:.2} units from A's feet"
    );
}

#[test]
fn dead_and_spectator_do_not_block() {
    let Some(mut r) = joined() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let spot = origin(&r.peers[A]);
    let (yaw, far) = open_line(&r.sv, spot);
    r.sv.place_client(r.peers[A].num(), spot, yaw);
    r.peers[A].cl.send_reliable("kill");
    for _ in 0..10 {
        idle(&mut r);
    }
    let pm_type = |p: &Peer| p.ps().field_i32(&PROTOCOL_V1, "pm_type");
    assert_eq!(pm_type(&r.peers[A]), 6, "A is dead");
    let d = run_b_at_a(&mut r, spot, yaw, far, 30);
    assert!(d < -20.0, "B stopped {d:.2} units from dead A's feet");

    let Some(mut r) = joined_beside_a_spectator() else {
        return;
    };
    // A spectator is wherever the connect parked it; the line runs from B's
    // spawn, and A is moved onto it without leaving spectator mode.
    let spot = origin(&r.peers[B]);
    let (yaw, far) = open_line(&r.sv, spot);
    let na = r.peers[A].num();
    r.sv.test_set_client_origin(na, spot);
    let d = run_b_at_a(&mut r, spot, yaw, far, 30);
    assert_eq!(pm_type(&r.peers[A]), 4, "A is a spectator");
    assert!(d < -20.0, "B stopped {d:.2} units from spectator A");
}

#[test]
fn crouched_and_prone_solid_on_the_wire() {
    let Some(mut r) = joined() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let spot = origin(&r.peers[A]);
    let (yaw, far) = open_line(&r.sv, spot);
    // A faces away from B: a prone body lies behind the view, and the line
    // towards B is the ground known to be open.
    r.sv.place_client(r.peers[A].num(), spot, yaw + 180.0);
    r.sv.place_client(r.peers[B].num(), far, yaw + 180.0);
    let settle = |r: &mut Lobby, wbuttons: u8| {
        for _ in 0..40 {
            let a = UserCmd {
                wbuttons,
                ..facing(&r.peers[A], yaw + 180.0)
            };
            let b = facing(&r.peers[B], yaw + 180.0);
            r.frame(&[a, b]);
        }
        solid_of_a_seen_by_b(r).expect("B is sent A")
    };
    let mins = glam::Vec3::new(-15.0, -15.0, 0.0);
    let box_to = |z: f32| Body::pack_solid(mins, glam::Vec3::new(15.0, 15.0, z));
    assert_eq!(settle(&mut r, 0), 6684943, "standing");
    assert_eq!(box_to(50.0), (82 << 16) | (1 << 8) | 15);
    assert_eq!(settle(&mut r, WBUTTON_CROUCH), box_to(50.0), "crouched");
    assert_eq!(box_to(30.0), (62 << 16) | (1 << 8) | 15);
    assert_eq!(settle(&mut r, WBUTTON_PRONE), box_to(30.0), "prone");
}

#[test]
fn stuck_player_solid_reads_zero_after_its_next_cmd() {
    let Some(mut r) = joined() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let spot = origin(&r.peers[A]);
    r.sv.place_client(r.peers[A].num(), spot, 0.0);
    r.sv.place_client(r.peers[B].num(), spot, 180.0);
    // Tick 1's end frame marks both corpses, but each relinks on its next cmd:
    // tick 1's snapshot still has the standing box and tick 2's reads 0.
    let mut seen = Vec::new();
    for _ in 0..2 {
        idle(&mut r);
        seen.push(solid_of_a_seen_by_b(&r));
    }
    assert_eq!(
        seen[0],
        Some(6684943),
        "A's solid should still be packed on the snapshot straight after the stuck frame: {seen:?}"
    );
    assert_eq!(
        seen[1],
        Some(0),
        "A's solid should read 0 once A's next cmd has relinked the corpse mark: {seen:?}"
    );
}

#[test]
fn overlapping_pair_pushes_apart() {
    let Some(mut r) = joined() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let spot = origin(&r.peers[A]);
    r.sv.place_client(r.peers[A].num(), spot, 0.0);
    r.sv.place_client(r.peers[B].num(), spot, 180.0);
    let mut push_speed = None;
    for _ in 0..20 {
        idle(&mut r);
        if push_speed.is_none()
            && let Some([vx, vy]) = vel_of_a_seen_by_b(&r)
        {
            let speed = (vx * vx + vy * vy).sqrt();
            if speed > 100.0 {
                push_speed = Some(speed);
            }
        }
    }
    let speed = push_speed.expect("B never saw A's push velocity on the wire");
    assert!((speed - 190.0).abs() < 2.0, "push speed {speed}");
    let d = dist_xy(origin(&r.peers[A]), origin(&r.peers[B]));
    assert!(d >= 30.0, "the pair is still {d:.2} apart after 1 s");
}

#[test]
fn a_spectator_anywhere_disables_the_push() {
    let Some(mut l) = server() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    // Connects alone first, so it is the only client the slot table has ever
    // seen and holds slot 0 once the pair joins beside it.
    let cs = l.add_spectator();
    l.connect(cs);
    let a = l.add("allies", "m1carbine_mp");
    let b = l.add("allies", "m1carbine_mp");
    for _ in 0..600 {
        l.now += std::time::Duration::from_millis(50);
        for p in &mut l.peers {
            p.cl.send_frame(&NULL_USERCMD);
        }
        // Once both are in, B's packets go ahead of A's, so A answers and
        // spawns first (`common::join_pair_stamped`).
        let entered = [a, b]
            .iter()
            .all(|&i| l.peers[i].cl.state() == NetState::Active);
        l.step(entered.then_some(&[cs, b, a][..]));

        if l.peers.iter().all(|p| p.settled(l.now)) {
            break;
        }
    }
    assert!(
        l.peers.iter().all(|p| p.settled(l.now)),
        "the pair never joined"
    );

    assert_eq!(
        l.peers[cs].num(),
        0,
        "the spectator connected first and must hold slot 0"
    );

    let (na, nb) = (l.peers[a].num(), l.peers[b].num());
    let a_spot = origin(&l.peers[a]);
    l.sv.place_client(na, a_spot, 0.0);
    l.sv.place_client(nb, a_spot, 180.0);
    for _ in 0..20 {
        let cmds = [
            NULL_USERCMD,
            holding(&l.peers[a].cl),
            holding(&l.peers[b].cl),
        ];
        l.frame(&cmds);
    }
    let d = dist_xy(origin(&l.peers[a]), origin(&l.peers[b]));
    assert!(
        d < 5.0,
        "the pair separated by {d:.2} despite the spectator's slot-0 veto"
    );
}
