//! The usercmd clock and the outgoing ring (docs/protocol-1.1.md, "How long a cmd is simulated
//! for"; docs/dev/traps.md, "One cmd step for every caller").

use std::collections::VecDeque;
use vcod_common::net::MAX_MOVE_CMDS;
use vcod_common::net::msg::UserCmd;
use vcod_common::net::protocol::Cod1Wire;

/// One cmd per frame at 125 fps. Retail has no fixed sim step.
pub const CMD_MS: i32 = 8;
/// Cmds the replay can reach back over: 2 s, past retail's 64 of a frame
/// each (0.7 s at its `com_maxfps` 85).
pub const KEPT_CMDS: usize = 256;

/// Ticks at multiples of [`CMD_MS`]. A small backward step in the estimate waits, one of a second
/// or more (a new gamestate) restarts the clock (docs/protocol-1.1.md, "The client's clock").
#[derive(Default)]
pub struct CmdClock {
    last: Option<i32>,
}

/// `CL_CreateNewCommands`' `frame_msec` clamp (CoDMP.exe 0x40b8d0); past it
/// a frame's ticks collapse into one cmd.
pub const MAX_FRAME_MS: i32 = 200;

impl CmdClock {
    /// The server times of the cmds to build now, oldest first.
    pub fn due(&mut self, server_now: i32) -> Vec<i32> {
        let Some(last) = self.last else {
            self.last = Some(server_now);
            return vec![server_now];
        };
        // Server times wrap as retail's ints do: steps are differences.
        let since = server_now.wrapping_sub(last);
        if since <= -1000 {
            self.last = Some(server_now);
            return vec![server_now];
        }
        if since < 0 {
            return Vec::new();
        }
        let k_max = since / CMD_MS;
        if k_max == 0 {
            return Vec::new();
        }
        let newest = last.wrapping_add(CMD_MS * k_max);
        self.last = Some(newest);
        if CMD_MS * k_max > MAX_FRAME_MS {
            return vec![newest];
        }
        (1..=k_max).map(|k| last.wrapping_add(CMD_MS * k)).collect()
    }

    pub fn reset(&mut self) {
        self.last = None;
    }
}

/// `cl_maxpackets`' clamp and `cl_packetdup`'s (CoDMP.exe 0x40b940 and
/// 0x40ba50).
pub const MAX_PACKETS: (i32, i32) = (15, 100);
pub const MAX_PACKET_DUP: i32 = 5;

/// Retail's frame at its default `com_maxfps`, `1000 / 85` whole ms on every game: it makes a cmd a
/// frame (docs/research/cod11-hud-protocol.md 9.16.1).
const RETAIL_FRAME_MS: i32 = 11;

/// `CG_DrawDisconnect`'s test: the server has not run retail's oldest of `kept` cmds, which is as
/// old at any frame rate of ours as at its default one. `first` is when the level's first cmd was
/// stamped: false before retail had made that many.
pub fn interrupted(kept: i32, first: i32, command_time: i32, now: i32) -> bool {
    let oldest = now.wrapping_sub((kept - 1) * RETAIL_FRAME_MS);
    oldest.wrapping_sub(first) >= 0 && oldest.wrapping_sub(command_time) > 0
}

/// The outgoing cmd history: a packet also carries the cmds of the `cl_packetdup` packets before
/// it, so a dropped packet's cmds ride the next one (`CL_WritePacket`, CoDMP.exe 0x40ba50;
/// docs/protocol-1.1.md, "The client's send rate").
#[derive(Default)]
pub struct CmdRing {
    backup: VecDeque<UserCmd>,
    /// Per packet sent, newest last: its local ms and the time of the newest
    /// cmd it carried (retail's `outPackets[]`).
    sent: VecDeque<(i32, i32)>,
}

impl CmdRing {
    pub fn push(&mut self, cmd: UserCmd) {
        if self.backup.len() == KEPT_CMDS {
            self.backup.pop_front();
        }
        self.backup.push_back(cmd);
    }

    /// `CL_ReadyToSendPacket` (CoDMP.exe 0x40b940): a LAN server gets every
    /// frame's packet, anything else one per `1000 / cl_maxpackets` ms.
    pub fn packet_due(&self, realtime: i32, lan: bool, max_packets: i32) -> bool {
        let Some(&(last, _)) = self.sent.back() else {
            return true;
        };
        let (lo, hi) = MAX_PACKETS;
        lan || realtime - last >= 1000 / max_packets.clamp(lo, hi)
    }

    /// Every cmd past the newest of the packet `dup` before the last, at most [`MAX_MOVE_CMDS`]
    /// with the most recent kept.
    pub fn packet(&mut self, realtime: i32, dup: i32) -> Vec<UserCmd> {
        let dup = dup.clamp(0, MAX_PACKET_DUP) as usize;
        let after = self
            .sent
            .len()
            .checked_sub(dup + 1)
            .map_or(i32::MIN, |i| self.sent[i].1);
        let mut packet: Vec<UserCmd> = self.since(after).copied().collect();
        if packet.len() > MAX_MOVE_CMDS {
            packet.drain(0..packet.len() - MAX_MOVE_CMDS);
        }
        let newest = self.backup.back().map_or(after, |c| c.server_time);
        if self.sent.len() > MAX_PACKET_DUP as usize {
            self.sent.pop_front();
        }
        self.sent.push_back((realtime, newest));
        packet
    }

    /// [`interrupted`] with `cg.snap`'s `commandTime`, at the drawn time: cgame 1.1 0x30015450, 1.5
    /// 0x300164b0, UO 0x30018a90.
    pub fn interrupted(&self, p: &Cod1Wire, command_time: i32, now: i32) -> bool {
        // `CMD_BACKUP`
        let kept = if p.is_v1() { 64 } else { 128 };
        (self.backup.front()).is_some_and(|c| interrupted(kept, c.server_time, command_time, now))
    }

    /// Oldest first.
    pub fn since(&self, server_time: i32) -> impl Iterator<Item = &UserCmd> {
        self.backup
            .iter()
            .filter(move |c| c.server_time > server_time)
    }

    pub fn clear(&mut self) {
        self.backup.clear();
        self.sent.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cmd_clock_paces_across_the_i32_wrap() {
        let mut c = CmdClock::default();
        c.due(i32::MAX - 3);
        assert!(!c.due(i32::MIN + 20).is_empty());
    }

    #[test]
    fn first_call_builds_one_cmd_now() {
        let mut c = CmdClock::default();
        assert_eq!(c.due(1000), vec![1000]);
        assert!(c.due(1005).is_empty());
        assert_eq!(c.due(1017), vec![1008, 1016]);
    }

    #[test]
    fn ticks_are_strictly_increasing() {
        let mut c = CmdClock::default();
        c.due(0);
        let t = c.due(MAX_FRAME_MS + 3);
        assert_eq!(t.len(), (MAX_FRAME_MS / CMD_MS) as usize);
        assert!(t.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(*t.last().unwrap(), MAX_FRAME_MS);
    }

    /// The clock's RESET or a hitch.
    #[test]
    fn a_forward_jump_builds_one_cmd() {
        let mut c = CmdClock::default();
        c.due(0);
        assert_eq!(c.due(10_003), vec![10_000]);
        assert_eq!(c.due(10_017), vec![10_008, 10_016]);
        assert_eq!(c.due(10_016 + MAX_FRAME_MS + 8).len(), 1);
    }

    #[test]
    fn a_small_step_back_waits() {
        let mut c = CmdClock::default();
        c.due(5000);
        assert!(c.due(4960).is_empty());
        assert_eq!(c.due(5010), vec![5008]);
    }

    #[test]
    fn a_clock_that_goes_back_restarts() {
        let mut c = CmdClock::default();
        c.due(5000);
        assert_eq!(c.due(100), vec![100]);
    }

    fn cmd(t: i32) -> UserCmd {
        UserCmd {
            server_time: t,
            ..Default::default()
        }
    }

    fn times(p: &[UserCmd]) -> Vec<i32> {
        p.iter().map(|c| c.server_time).collect()
    }

    #[test]
    fn packet_repeats_the_previous_packets_cmds() {
        let mut r = CmdRing::default();
        r.push(cmd(8));
        r.push(cmd(16));
        assert_eq!(times(&r.packet(0, 1)), vec![8, 16]);
        r.push(cmd(24));
        assert_eq!(times(&r.packet(33, 1)), vec![8, 16, 24]);
        r.push(cmd(32));
        assert_eq!(times(&r.packet(66, 1)), vec![24, 32]);
        // No new cmd: the last packet's go again.
        assert_eq!(times(&r.packet(99, 1)), vec![32]);
        r.push(cmd(40));
        assert_eq!(times(&r.packet(132, 0)), vec![40]);
        r.push(cmd(48));
        assert_eq!(times(&r.packet(165, 2)), vec![40, 48]);
    }

    #[test]
    fn packets_wait_for_maxpackets_off_the_lan() {
        let mut r = CmdRing::default();
        assert!(r.packet_due(0, false, 30));
        r.packet(0, 1);
        assert!(!r.packet_due(32, false, 30));
        assert!(r.packet_due(33, false, 30));
        assert!(r.packet_due(1, true, 30));
        // Clamped to 15..=100.
        assert!(r.packet_due(10, false, 1000));
        assert!(!r.packet_due(65, false, 1));
        assert!(r.packet_due(66, false, 1));
    }

    #[test]
    fn since_returns_newer_cmds_oldest_first() {
        let mut r = CmdRing::default();
        for t in (8..=80).step_by(8) {
            r.push(cmd(t));
        }
        assert_eq!(
            r.since(56).map(|c| c.server_time).collect::<Vec<_>>(),
            vec![64, 72, 80]
        );
    }

    #[test]
    fn the_ring_keeps_the_newest_cmds() {
        let mut r = CmdRing::default();
        for t in 0..300 {
            r.push(cmd(t));
        }
        assert_eq!(r.since(i32::MIN).count(), KEPT_CMDS);
        assert_eq!(
            r.since(i32::MIN).next().unwrap().server_time,
            300 - KEPT_CMDS as i32
        );
    }
}
