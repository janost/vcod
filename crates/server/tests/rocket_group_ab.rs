//! A United Offensive rocket fired into a group of four players on
//! mp_cassino, once for each launcher (`panzerschreck_mp`, `panzerfaust_mp`,
//! `bazooka_mp`), held to retail's `G_MissileImpact` and `G_RadiusDamage`
//! (docs/research/coduo-diff.md 21.1.1, cod11-combat.md 14.9). The struck
//! player takes the whole 1000 as `MOD_PROJECTILE` at the contact, and every
//! other player in reach, the shooter too, the falloff from 100 to 10 over
//! 256 units, stored as a float and truncated, as `MOD_PROJECTILE_SPLASH`
//! at the blast. The rocket's direction is pinned straight down the line
//! the hip spread would scatter.
//!
//! Needs `COD_DIR` at a UO install; without one it returns early.

use crate::common;

use common::{ClientEnd, Join, Queues};
use glam::Vec3;
use std::cell::RefCell;
use std::net::SocketAddr;
use std::rc::Rc;
use std::time::Duration;
use vcod_common::net::msg::{BUTTON_ATTACK, NULL_USERCMD, UserCmd};
use vcod_common::net::{NetClient, NetEvent, NetState};

/// The gametype: dm with each damage callback logged on entry, before the
/// gametype's own script can change anything.
const PROBE: &str = r#"
main()
{
	maps\mp\gametypes\dm::main();
	level.probe_damage = level.callbackPlayerDamage;
	level.callbackPlayerDamage = ::probe_damage;
}

probe_damage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc)
{
	logPrint("PROBE hit " + self getEntityNumber() + " " + iDamage + " " + sMeansOfDeath + " " + vPoint[0] + " " + vPoint[1] + " " + vPoint[2] + "\n");
	self [[level.probe_damage]](eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc);
}
"#;

/// The three launchers' files in `pakuo07`: `damage`, `explosionRadius`,
/// `explosionInnerDamage`, `explosionOuterDamage`.
const DAMAGE: i32 = 1000;
const RADIUS: f64 = 256.0;
const INNER: f64 = 100.0;
const OUTER: f64 = 10.0;

/// A clear stretch of floor: the shooter 200 units south of the group,
/// facing north.
const SHOOTER: [f32; 3] = [680.0, -1977.0, 0.125];
const GROUP: [[f32; 3]; 4] = [
    [680.0, -1777.0, 0.125],
    [640.0, -1777.0, 0.125],
    [720.0, -1777.0, 0.125],
    [680.0, -1737.0, 0.125],
];
const YAW: f32 = 90.0;

struct Peer {
    addr: SocketAddr,
    q: Rc<RefCell<Queues>>,
    cl: NetClient<ClientEnd>,
    join: Join,
}

/// One server frame with every peer's cmd in and its snapshot out.
fn step_all(
    sv: &mut vcod_server::Server,
    peers: &mut [Peer],
    cmds: &[UserCmd],
    now: std::time::Instant,
) {
    for (p, cmd) in peers.iter_mut().zip(cmds) {
        if p.cl.state() == NetState::Active {
            p.cl.send_frame(&common::echo_weapon(&p.cl, cmd));
        } else {
            p.cl.send_frame(&NULL_USERCMD);
        }
    }
    for p in peers.iter() {
        let pending: Vec<Vec<u8>> = p.q.borrow_mut().to_server.drain(..).collect();
        for b in pending {
            sv.handle_packet(p.addr, &b, now);
        }
    }
    sv.tick(now);
    for (to, b) in sv.take_outgoing() {
        if let Some(p) = peers.iter().find(|p| p.addr == to) {
            p.q.borrow_mut().to_client.push_back(b);
        }
    }
    for p in peers.iter_mut() {
        for e in p.cl.pump_at(now) {
            if let NetEvent::ServerCommand(t) = e {
                p.join.on_server_command(&t, &mut p.cl, now);
            }
        }
    }
}

/// One logged damage callback.
#[derive(Debug, PartialEq)]
struct Hit {
    slot: usize,
    damage: i32,
    mod_: String,
    point: [f32; 3],
}

fn parse_hit(line: &str) -> Option<Hit> {
    let mut w = line.trim().strip_prefix("PROBE hit ")?.split(' ');
    let mut next = || w.next().expect("a probe field");
    let slot = next().parse().unwrap();
    let damage = next().parse().unwrap();
    let mod_ = next().to_string();
    let point = [(); 3].map(|_| next().parse().unwrap());
    Some(Hit {
        slot,
        damage,
        mod_,
        point,
    })
}

/// What one rocket did: every hit in order, where it struck and blew, and
/// where each player stood.
struct Shot {
    hits: Vec<Hit>,
    struck: usize,
    contact: Vec3,
    blast: Vec3,
    origins: Vec<(usize, Vec3)>,
}

/// Boots UO's dm on mp_cassino with five players, places them, and fires
/// one `weapon` rocket from slot 0 into the other four.
fn fire_into_group(fs: Rc<vcod_common::pk3::Pk3Fs>, weapon: &str) -> Shot {
    let (mut sv, mut now) = common::Boot {
        proto: Some(&vcod_common::net::protocol::PROTOCOL_V22),
        script: Some(PROBE),
        ..common::Boot::new("mp_cassino", "probe_rocketgroup")
    }
    .start(fs);
    common::run_alone(&mut sv, &mut now, 1500);
    let mut peers: Vec<Peer> = (0..5)
        .map(|i| {
            let q = Rc::new(RefCell::new(Queues::default()));
            Peer {
                addr: SocketAddr::new(std::net::Ipv4Addr::LOCALHOST.into(), 31337 + i),
                cl: NetClient::start_with_qport(ClientEnd(q.clone()), now, 0x2001 + i),
                q,
                join: Join::new("allies", "m1carbine_mp"),
            }
        })
        .collect();
    let frame = Duration::from_millis(50);
    let mut cmds = vec![NULL_USERCMD; 5];
    for _ in 0..600 {
        now += frame;
        for (c, p) in cmds.iter_mut().zip(&peers) {
            *c = common::holding(&p.cl);
        }
        step_all(&mut sv, &mut peers, &cmds, now);
        if peers.iter().all(|p| p.join.settled(now)) {
            break;
        }
    }
    assert!(peers.iter().all(|p| p.join.settled(now)), "all five joined");
    let pr = peers[0].cl.protocol();
    let slot = |p: &Peer| {
        p.cl.snapshots()
            .newest()
            .unwrap()
            .ps
            .field_i32(pr, "clientNum") as usize
    };
    let me = slot(&peers[0]);
    let group: Vec<usize> = peers[1..].iter().map(slot).collect();
    sv.place_client(me, SHOOTER, YAW);
    for (b, at) in group.iter().zip(&GROUP) {
        sv.place_client(*b, *at, YAW + 180.0);
    }
    assert!(sv.test_give_weapon(me, weapon));
    assert!(sv.test_give_max_ammo(me, weapon));
    let idx = vcod_server::defs::Defs::of(pr)
        .weapon_index(weapon)
        .unwrap() as u8;
    // `place_client` leaves the client's own view where it was: steer the
    // cmd's yaw until the snapshot's reads `YAW`.
    let mut cmd_yaw = 0.0f32;
    let mut aim = |cl: &NetClient<ClientEnd>| {
        let view = cl.snapshots().newest().unwrap().ps.viewangles(pr)[1];
        cmd_yaw += (YAW - view + 540.0).rem_euclid(360.0) - 180.0;
        let angles = [0, (cmd_yaw * 65536.0 / 360.0) as i32 & 0xffff, 0];
        UserCmd {
            weapon: idx,
            angles,
            ..NULL_USERCMD
        }
    };
    let mut ready = false;
    for _ in 0..60 {
        now += frame;
        cmds[0] = aim(&peers[0].cl);
        for i in 1..5 {
            cmds[i] = common::holding(&peers[i].cl);
        }
        step_all(&mut sv, &mut peers, &cmds, now);
        let ps = &peers[0].cl.snapshots().newest().unwrap().ps;
        if ps.field_i32(pr, "weapon") == idx as i32
            && ps.field_i32(pr, "weaponstate") == 0
            && (ps.viewangles(pr)[1] - YAW).rem_euclid(360.0) < 0.1
        {
            ready = true;
            break;
        }
    }
    assert!(ready, "the {weapon} raised and aimed");
    let origins: Vec<(usize, Vec3)> = std::iter::once(me)
        .chain(group.iter().copied())
        .map(|s| (s, Vec3::from(sv.bot_body(s).unwrap().origin)))
        .collect();
    sv.pin_rocket_deltas(vec![[0.0, 2800.0, 0.0]]);
    let log0 = sv.script_log().len();
    let aimed = aim(&peers[0].cl);
    let mut blew = None;
    for i in 0..20 {
        now += frame;
        cmds[0] = if i == 0 {
            UserCmd {
                buttons: BUTTON_ATTACK,
                ..aimed
            }
        } else {
            aimed
        };
        for i in 1..5 {
            cmds[i] = common::holding(&peers[i].cl);
        }
        step_all(&mut sv, &mut peers, &cmds, now);
        if let Some(x) = sv.pending_explosions().first() {
            blew.get_or_insert((x.struck, x.contact, x.at));
        }
    }
    let (struck, contact, blast) = blew.expect("the rocket went off");
    Shot {
        hits: sv.script_log()[log0..]
            .iter()
            .filter_map(|l| parse_hit(l))
            .collect(),
        struck: struck.expect("the rocket struck someone") as usize,
        contact,
        blast,
        origins,
    }
}

/// `G_RadiusDamage`'s charge on UO in the open: the gap stored as floats,
/// its squares summed on the stack and rooted by libm's `sqrt` into a
/// float, the falloff stored as a float and truncated whole.
fn splash(origin: Vec3, blast: Vec3) -> Option<i32> {
    let d = origin - blast;
    let sum = (f64::from(d.x) * f64::from(d.x) + f64::from(d.y) * f64::from(d.y))
        + f64::from(d.z) * f64::from(d.z);
    let dist = f64::from(sum.sqrt() as f32);
    (dist < RADIUS).then(|| (OUTER + (1.0 - dist / RADIUS) * (INNER - OUTER)) as f32 as i32)
}

fn near(a: [f32; 3], b: Vec3) -> bool {
    (Vec3::from(a) - b).abs().max_element() < 0.01
}

#[test]
fn a_uo_rocket_into_a_group_kills_the_one_it_strikes_and_splashes_the_rest() {
    let Some(fs) = vcod_common::testing::uo_fs() else {
        return;
    };
    let fs = Rc::new(fs);
    for weapon in ["panzerschreck_mp", "panzerfaust_mp", "bazooka_mp"] {
        let shot = fire_into_group(fs.clone(), weapon);
        let me = shot.origins[0].0;
        assert_ne!(shot.struck, me, "{weapon}: the rocket left its shooter");
        for &(slot, origin) in &shot.origins {
            let got: Vec<&Hit> = shot.hits.iter().filter(|h| h.slot == slot).collect();
            if slot == shot.struck {
                assert_eq!(got.len(), 1, "{weapon}: the struck player is hit once");
                let h = got[0];
                assert_eq!(
                    (h.damage, h.mod_.as_str()),
                    (DAMAGE, "MOD_PROJECTILE"),
                    "{weapon}: the direct hit",
                );
                assert!(
                    near(h.point, shot.contact),
                    "{weapon}: the direct hit at the contact {:?}, not {:?}",
                    shot.contact,
                    h.point,
                );
                continue;
            }
            let Some(want) = splash(origin, shot.blast) else {
                assert!(got.is_empty(), "{weapon}: {slot} out of reach");
                continue;
            };
            assert_eq!(got.len(), 1, "{weapon}: {slot} is hit once");
            let h = got[0];
            assert_eq!(
                (h.damage, h.mod_.as_str()),
                (want, "MOD_PROJECTILE_SPLASH"),
                "{weapon}: {slot} at {origin} from the blast at {}",
                shot.blast,
            );
            assert!(
                near(h.point, shot.blast),
                "{weapon}: the splash at the blast"
            );
        }
        assert_eq!(
            shot.hits.len(),
            shot.origins.len(),
            "{weapon}: no other hit: {:?}",
            shot.hits,
        );
    }
}
