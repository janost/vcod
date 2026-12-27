//! A connection's link counters for the F3 overlay and `--net-probe`, `cl.snap.ping` as CoD2's
//! `CL_ParseSnapshot` (Mac 0x1d5cb2) measures it (docs/research/cod2-protocol.md 18.4).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// `cl.outPackets`' depth, `PACKET_BACKUP` 32.
pub const PACKET_BACKUP: usize = 32;
/// `cl.snap.ping` when no kept packet carried a cmd the snapshot ran.
const NO_PING: i32 = 999;

#[derive(Default)]
pub struct NetMeter {
    /// Each sent packet's newest cmd time (0 for a packet with none) and when it went, newest last.
    out: VecDeque<(i32, Instant)>,
    /// `cl.snap.ping` of the newest snapshot.
    pub ping: i32,
    /// Instants of the last second's events.
    snaps: VecDeque<Instant>,
    messages: VecDeque<Instant>,
    sent: VecDeque<Instant>,
    lost: VecDeque<(Instant, u64)>,
    frags: VecDeque<Instant>,
    /// Since the session started.
    fragments: u64,
    lost_total: u64,
}

/// The last second's counts.
struct Rates {
    snaps: usize,
    messages: usize,
    sent: usize,
    lost: u64,
    fragments: usize,
}

impl NetMeter {
    /// `last_cmd` is the time of the newest cmd in the packet.
    pub fn sent(&mut self, last_cmd: Option<i32>, now: Instant) {
        self.out.push_back((last_cmd.unwrap_or(0), now));
        while self.out.len() > PACKET_BACKUP {
            self.out.pop_front();
        }
        self.sent.push_back(now);
        self.prune(now);
    }

    /// A sequenced datagram, `lost` the sequence numbers it skipped.
    pub fn packet(&mut self, d: &[u8], lost: u64, now: Instant) {
        // The netchan header's high bit marks a piece of a bigger message.
        if d.get(3).is_some_and(|b| b & 0x80 != 0) {
            self.fragments += 1;
            self.frags.push_back(now);
        }
        if lost > 0 {
            self.lost_total += lost;
            self.lost.push_back((now, lost));
        }
        self.prune(now);
    }

    pub fn message(&mut self, now: Instant) {
        self.messages.push_back(now);
        self.prune(now);
    }

    /// The ping is the age of the newest kept packet none of whose cmds is past `command_time`
    /// (`CL_ParseSnapshot`'s walk back over `cl.outPackets`).
    pub fn snapshot(&mut self, command_time: i32, now: Instant) {
        self.snaps.push_back(now);
        self.ping = self
            .out
            .iter()
            .rev()
            .find(|(t, _)| *t <= command_time)
            .map_or(NO_PING, |(_, at)| (now - *at).as_millis() as i32);
        self.prune(now);
    }

    /// Each push runs it, so the queues hold one second whether or not anyone reads them.
    fn prune(&mut self, now: Instant) {
        let since = now.checked_sub(Duration::from_secs(1)).unwrap_or(now);
        let prune = |q: &mut VecDeque<Instant>| {
            while q.front().is_some_and(|t| *t < since) {
                q.pop_front();
            }
        };
        prune(&mut self.snaps);
        prune(&mut self.messages);
        prune(&mut self.sent);
        prune(&mut self.frags);
        while self.lost.front().is_some_and(|(t, _)| *t < since) {
            self.lost.pop_front();
        }
    }

    fn rates(&self, now: Instant) -> Rates {
        let since = now.checked_sub(Duration::from_secs(1)).unwrap_or(now);
        let count = |q: &VecDeque<Instant>| q.iter().filter(|t| **t >= since).count();
        Rates {
            snaps: count(&self.snaps),
            messages: count(&self.messages),
            sent: count(&self.sent),
            lost: (self.lost.iter().filter(|(t, _)| *t >= since))
                .map(|(_, n)| n)
                .sum(),
            fragments: count(&self.frags),
        }
    }

    /// F3's `net:` line.
    pub fn line(&self, now: Instant, lan: bool) -> String {
        let r = self.rates(now);
        format!(
            "net: ping {:3}  snaps {:2}/s  msgs {:2}/s  out {:2}/s  lost {} ({})  frag {}/s ({}){}",
            self.ping,
            r.snaps,
            r.messages,
            r.sent,
            r.lost,
            self.lost_total,
            r.fragments,
            self.fragments,
            if lan { "  lan" } else { "" },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header with the fragment bit.
    const FRAGMENT: [u8; 4] = [1, 0, 0, 0x80];

    #[test]
    fn unread_queues_hold_one_second() {
        let t0 = Instant::now();
        let mut m = NetMeter::default();
        for i in 0..1000u64 {
            let now = t0 + Duration::from_millis(i * 10);
            m.sent(Some(i as i32), now);
            m.packet(&FRAGMENT, 1, now);
            m.message(now);
            m.snapshot(i as i32, now);
        }
        for len in [
            m.snaps.len(),
            m.messages.len(),
            m.sent.len(),
            m.lost.len(),
            m.frags.len(),
        ] {
            assert!(len <= 101, "{len}");
        }
    }

    #[test]
    fn ping_is_the_newest_packet_the_snapshot_ran() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut m = NetMeter::default();
        m.sent(Some(1000), ms(0));
        m.sent(Some(1033), ms(33));
        m.sent(Some(1066), ms(66));
        // The server ran up to 1040: the packet with 1033 is the newest
        // whose cmds it had, sent 33 ms in.
        m.snapshot(1040, ms(120));
        assert_eq!(m.ping, 87);
        m.snapshot(900, ms(130));
        assert_eq!(m.ping, NO_PING);
    }

    #[test]
    fn rates_count_the_last_second() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut m = NetMeter::default();
        for i in 0..30 {
            m.snapshot(0, ms(i * 50));
        }
        m.packet(&FRAGMENT, 2, ms(1400));
        let r = m.rates(ms(1450));
        assert_eq!(r.snaps, 21);
        assert_eq!((r.lost, r.fragments), (2, 1));
    }
}
