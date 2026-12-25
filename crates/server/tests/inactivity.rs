//! `g_inactivity` and UO's `g_inactivityspectator` (cod11-map-cycle.md 11).

use crate::common;

use common::{ClientEnd, FRAME_MS, Queues, holding};
use std::cell::RefCell;
use std::net::SocketAddr;
use std::rc::Rc;
use std::time::Duration;
use vcod_common::net::{NetClient, NetEvent, NetState};
use vcod_common::pk3::Pk3Fs;

/// Slots 0 and 1 play, 4 is in the intermission; the rest watch, 3 under
/// `noInactivityKick`, 5 a bot.
const SCRIPT: &str = r#"
main()
{
	level.callbackStartGameType = ::none;
	level.callbackPlayerConnect = ::connect;
	level.callbackPlayerDisconnect = ::none;
	level.callbackPlayerDamage = ::damage;
	level.callbackPlayerKilled = ::damage;
	maps\mp\gametypes\_callbacksetup::SetupCallbacks();
}
none()
{
}
damage(a, b, c, d, e, f, g, h, i)
{
}
connect()
{
	self waittill("begin");
	n = self getEntityNumber();
	self.sessionstate = "playing";
	if (n >= 2)
		self.sessionstate = "spectator";
	if (n == 4)
		self.sessionstate = "intermission";
	if (n == 3)
		self.noInactivityKick = 1;
	spots = getentarray("mp_deathmatch_spawn", "classname");
	self spawn(spots[n].origin, spots[n].angles);
	self.health = 100;
}
"#;

/// When each client was warned and dropped, in ms of game time since he
/// entered; slot 1 walks.
fn run(fs: Pk3Fs, cvars: &[(&str, &str)], secs: i32) -> [(Option<i32>, Option<i32>); 5] {
    let (mut sv, mut now) = common::Boot {
        script: Some(SCRIPT),
        cvars,
        ..common::Boot::new("mp_carentan", "idle")
    }
    .start(fs);
    let mut peers: Vec<(SocketAddr, Rc<RefCell<Queues>>, NetClient<ClientEnd>)> = (0..5)
        .map(|i| {
            let addr = SocketAddr::from(([127, 0, 0, 1], 31337 + i));
            let q = Rc::new(RefCell::new(Queues::default()));
            let cl = NetClient::start_with_qport(ClientEnd(q.clone()), now, 0x2001 + i);
            (addr, q, cl)
        })
        .collect();
    let mut seen = [(None, None); 5];
    let mut entered = [None; 5];
    let start = sv.game_time_ms();
    while sv.game_time_ms() < start + secs * 1000 {
        now += Duration::from_millis(FRAME_MS as u64);
        for (i, (addr, q, cl)) in peers.iter_mut().enumerate() {
            let mut cmd = holding(cl);
            cmd.forward = if i == 1 { 127 } else { 0 };
            cl.send_frame(&cmd);
            let sent: Vec<Vec<u8>> = q.borrow_mut().to_server.drain(..).collect();
            for p in sent {
                sv.handle_packet(*addr, &p, now);
            }
        }
        if entered == [None; 5] && sv.client_count() == 5 {
            sv.push_console("addbot allies");
        }
        sv.tick(now);
        for (to, p) in sv.take_outgoing() {
            let peer = peers.iter().find(|p| p.0 == to).unwrap();
            peer.1.borrow_mut().to_client.push_back(p);
        }
        for (i, (.., cl)) in peers.iter_mut().enumerate() {
            let events = cl.pump_at(now);
            if cl.state() == NetState::Active {
                entered[i].get_or_insert(sv.game_time_ms());
            }
            let at = sv.game_time_ms() - entered[i].unwrap_or_default();
            for e in events {
                match e {
                    NetEvent::ServerCommand(t) if t[1..] == ["GAME_INACTIVEDROPWARNING"] => {
                        assert_eq!((t[0].as_str(), seen[i].0), ("c", None), "slot {i} at {at}");
                        seen[i].0 = Some(at);
                    }
                    NetEvent::Dropped(why) => {
                        let why = why.rsplit('\u{14}').next();
                        assert_eq!(why, Some("GAME_DROPPEDFORINACTIVITY"), "slot {i} at {at}");
                        seen[i].1 = Some(at);
                    }
                    _ => {}
                }
            }
        }
    }
    let left = seen.iter().filter(|s| s.1.is_none()).count();
    assert_eq!(sv.client_count(), left + 1, "the bot stays");
    seen
}

fn check(fs: Pk3Fs, uo: bool) {
    let gone = |(warned, dropped): (Option<i32>, Option<i32>)| {
        let (warned, dropped) = (warned.expect("no warning"), dropped.expect("no drop"));
        assert_eq!(dropped - warned, 10_000);
        assert!((12_000..12_500).contains(&dropped), "{dropped}");
    };
    let limits = [("g_inactivity", "12"), ("g_inactivityspectator", "12")];
    let [idle, walker, watcher, kept, ended] = run(fs, &limits, 25);
    gone(idle);
    assert_eq!(walker, (None, None), "he walks");
    if uo {
        gone(watcher);
    } else {
        assert_eq!(watcher, (None, None), "a spectator is timed on UO alone");
    }
    assert_eq!(kept, (None, None), "`noInactivityKick`");
    assert_eq!(ended, (None, None), "the intermission");
}

#[test]
fn an_idle_player_is_warned_then_dropped_11() {
    if let Some(fs) = vcod_common::testing::game_fs_11() {
        check(fs, false);
    }
}

#[test]
fn an_idle_player_is_warned_then_dropped_15() {
    if let Some(fs) = vcod_common::testing::game_fs_15() {
        check(fs, false);
    }
}

#[test]
fn an_idle_player_or_spectator_is_warned_then_dropped_uo() {
    if let Some(fs) = vcod_common::testing::uo_fs() {
        check(fs, true);
    }
}
