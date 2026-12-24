//! A client's link: the LAN test, the rate and snapshot interval its
//! userinfo sets, message pacing and the ping average
//! (docs/research/cod11-server-handshake.md, "Rate" and "Pings";
//! docs/research/cod2-protocol.md 17).

use std::net::{IpAddr, SocketAddr};

use vcod_common::text::atoi;

/// `Sys_IsLANAddress`, which the two engines answer differently.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lan {
    /// cod_lnxded 0x80c72f8 (CoDMP.exe 0x464be0), on 1.1, 1.5 and UO: the
    /// address shares its class's network part with one of the host's own
    /// (`vcod_common::net::lan`).
    Cod1,
    /// cod2_lnxded 0x80d5638 (cod4_lnxded 0x81d59c8 the same):
    /// `vcod_common::net::lan::is_lan_cod2`.
    Cod2,
}

impl Lan {
    pub fn is_lan(self, ip: IpAddr) -> bool {
        match self {
            Lan::Cod1 => vcod_common::net::lan::is_lan(ip),
            Lan::Cod2 => vcod_common::net::lan::is_lan_cod2(ip),
        }
    }
}

/// vcod's cap on the client slots one public address holds, connected or
/// on its way in; 0 turns it off. Retail has none (docs/protocol-1.1.md,
/// "What vcod's server does that retail does not").
pub const PER_IP_CVAR: &str = "vc_maxClientsPerIP";
/// Its default: above what one household behind NAT runs, below a flood.
pub const PER_IP_DEFAULT: &str = "4";

/// The refusal past [`PER_IP_CVAR`].
pub const PER_IP_REFUSAL: &str = "error\n\u{15}Too many clients from your address";

/// Whether [`PER_IP_CVAR`] counts `ip`: loopback, private (RFC 1918) and
/// link-local addresses are exempt, so a LAN party is never capped.
pub fn per_ip_capped(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => !(v4.is_loopback() || v4.is_private() || v4.is_link_local()),
        IpAddr::V6(v6) => !(v6.is_loopback() || v6.is_unicast_link_local()),
    }
}

/// A human slot as [`per_ip_full`] counts it.
#[derive(Clone, Copy, Debug)]
pub struct HeldSlot {
    pub addr: SocketAddr,
    /// Dropped, and kept from anybody else until `sv_zombietime` is over.
    pub zombie: bool,
}

/// Whether `from`'s address has its share of a server of `slots` slots and
/// `from` holds none of them (`exact` takes the port into account: a
/// `getchallenge` from a held socket is that client reconnecting). The
/// share is `cap` live slots, or with the zombies twice that, though no
/// more than half the server where that is above `cap`: connecting and
/// leaving on one port after another would else fill every slot with
/// zombies, while a household still has room to drop out and rejoin.
pub fn per_ip_full(
    cap: i32,
    slots: usize,
    from: SocketAddr,
    exact: bool,
    held: impl IntoIterator<Item = HeldSlot>,
) -> bool {
    if cap <= 0 || !per_ip_capped(from.ip()) {
        return false;
    }
    let cap = cap as usize;
    let (mut live, mut all) = (0, 0);
    for h in held {
        if exact && h.addr == from {
            return false;
        }
        if h.addr.ip() == from.ip() {
            all += 1;
            live += usize::from(!h.zombie);
        }
    }
    live >= cap || all >= cap.saturating_mul(2).min(cap.max(slots / 2))
}

/// What `SV_UserinfoChanged` (cod_lnxded 0x8086ab4, cod2_lnxded
/// 0x80907cc) takes out of a userinfo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rates {
    /// `cl->rate`, see [`rate`].
    pub rate: i32,
    /// `cl->snapshotMsec`, see [`snapshot_msec`].
    pub snapshot_msec: i32,
    /// `cl_wwwDownload` non-zero.
    pub wants_www: bool,
}

impl Rates {
    /// `lan` is the [`Lan`] test of a client that has an address.
    pub fn of(userinfo: &str, lan: bool, dedicated: i32) -> Rates {
        Rates {
            rate: rate(userinfo, lan, dedicated),
            snapshot_msec: snapshot_msec(userinfo),
            wants_www: wants_www(userinfo),
        }
    }

    /// The rate under a non-zero `sv_maxRate`, see [`send_rate`].
    pub fn send_rate(&self, max_rate: i32) -> i32 {
        send_rate(self.rate, max_rate)
    }
}

fn key<'a>(userinfo: &'a str, k: &str) -> &'a str {
    vcod_common::net::info_value_for_key(userinfo, k).unwrap_or("")
}

/// `cl->rate`: 99999 for a LAN client on a server below `dedicated 2`,
/// anyone else the userinfo's `rate` clamped to 1000..90000, or 5000 when
/// it is empty. Both engines read it with a saturating `strtol`
/// (cod_lnxded 0x8086b93, cod2_lnxded `atoi` 0x809088a), so a value past
/// `i32` clamps to 90000.
pub fn rate(userinfo: &str, lan: bool, dedicated: i32) -> i32 {
    if dedicated != 2 && lan {
        return 99999;
    }
    match key(userinfo, "rate") {
        "" => 5000,
        r => atoi(r).clamp(1000, 90000),
    }
}

/// `cl->snapshotMsec` (cod_lnxded 0x8086cad..0x8086d44): 50 when `snaps`
/// is empty or missing, else 1000 over `snaps` clamped to 1..30.
pub fn snapshot_msec(userinfo: &str) -> i32 {
    match key(userinfo, "snaps") {
        "" => 50,
        s => 1000 / atoi(s).clamp(1, 30),
    }
}

/// `cl_wwwDownload` non-empty and its `atoi` not 0 (UO 0x808d2c7).
pub fn wants_www(userinfo: &str) -> bool {
    atoi(key(userinfo, "cl_wwwDownload")) != 0
}

/// The rate a message is paced and filled by: `rate` under a non-zero
/// `sv_maxRate`, which reads 1000 at the least (cod_lnxded 0x808f7a5).
pub fn send_rate(rate: i32, max_rate: i32) -> i32 {
    if max_rate == 0 {
        rate
    } else {
        rate.min(max_rate.max(1000))
    }
}

/// `SV_RateMsec` (cod2_lnxded 0x809aad0, inlined in cod_lnxded's
/// 0x808f680): the time `bytes` (capped at 1500, plus 48 of headers) take
/// at `rate`.
pub fn rate_msec(bytes: usize, rate: i32) -> i32 {
    (bytes.min(1500) as i32 * 1000 + 48000) / rate.max(1)
}

/// When a client is due its next message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    /// A LAN client: the next frame, whatever the clock does
    /// (`svs.time - 1`); `rateDelayed` is left as it was.
    Lan,
    /// `nextSnapshotTime` and `rateDelayed`.
    At { next: i32, delayed: bool },
}

/// `SV_SendMessageToClient`'s `nextSnapshotTime` (cod_lnxded 0x808f680,
/// cod2_lnxded 0x809aba2) after a message of `bytes`: the next frame for a
/// LAN client, else what the rate needs and at least the snapshot
/// interval, `rateDelayed` set when the rate was the larger (0x808f7d8),
/// and a second for an `idle` client, one neither in the world nor
/// downloading.
pub fn pace(
    svs_ms: i32,
    bytes: usize,
    lan: bool,
    rate: i32,
    snapshot_msec: i32,
    idle: bool,
) -> Pace {
    if lan {
        return Pace::Lan;
    }
    let msec = rate_msec(bytes, rate);
    let delayed = msec >= snapshot_msec;
    let mut next = svs_ms + msec.max(snapshot_msec);
    if idle {
        next = next.max(svs_ms + 1000);
    }
    Pace::At { next, delayed }
}

/// `SV_CalcPings`' average (cod_lnxded 0x808cab8, cod2_lnxded 0x80963c8)
/// over the `(sent, acked)` ring: every slot with a positive ack time
/// counts, capped at 999, and 999 with none.
pub fn calc_ping(ring: &[(i32, i32)]) -> i32 {
    let (sum, n) = ring
        .iter()
        .filter(|(_, acked)| *acked > 0)
        .fold((0i32, 0i32), |(s, n), (sent, acked)| {
            (s.wrapping_add(acked - sent), n + 1)
        });
    if n == 0 { 999 } else { (sum / n).min(999) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cod2_rates(userinfo: &str, lan: bool, dedicated: i32) -> Rates {
        Rates::of(userinfo, lan, dedicated)
    }

    /// Four slots from one public address fill its share; a held socket
    /// still gets through, LAN addresses and a cap of 0 are never full.
    #[test]
    fn per_ip_full_counts_one_public_address() {
        let at = |ip: [u8; 4], port| SocketAddr::from((ip, port));
        let slots = |ip, n: u16, zombie| {
            (0..n).map(move |p| HeldSlot {
                addr: at(ip, 28960 + p),
                zombie,
            })
        };
        let wan = [203, 0, 113, 5];
        let full = |cap, port, exact, live| {
            per_ip_full(cap, 64, at(wan, port), exact, slots(wan, live, false))
        };
        assert!(!full(4, 1, false, 3));
        assert!(full(4, 1, false, 4));
        assert!(full(4, 28960, false, 4));
        assert!(!full(4, 28960, true, 4));
        assert!(!full(0, 1, false, 4));
        let other = at([203, 0, 113, 6], 1);
        assert!(!per_ip_full(4, 64, other, false, slots(wan, 4, false)));
        for lan in [
            [127, 0, 0, 1],
            [10, 1, 2, 3],
            [172, 16, 0, 1],
            [192, 168, 1, 2],
            [169, 254, 0, 9],
        ] {
            let held = slots(lan, 32, true).chain(slots(lan, 8, false));
            assert!(!per_ip_full(4, 64, at(lan, 99), false, held), "{lan:?}");
        }
        // Three at home and `n` of them back from a drop, by server size.
        for (size, room) in [(4, 0), (8, 0), (12, 2), (16, 4), (64, 4)] {
            for n in 0..6 {
                let held = slots(wan, 3, false).chain(slots(wan, n, true));
                let full = per_ip_full(4, size, at(wan, 1), false, held);
                assert_eq!(full, n > room, "{n} zombies on {size} slots");
            }
        }
    }

    #[test]
    fn rates_follow_sv_userinfo_changed() {
        let r = cod2_rates("\\rate\\25000\\snaps\\20", false, 1);
        assert_eq!((r.rate, r.snapshot_msec, r.wants_www), (25000, 50, false));
        assert_eq!(cod2_rates("", false, 1).rate, 5000);
        assert_eq!(cod2_rates("\\rate\\10", false, 1).rate, 1000);
        assert_eq!(cod2_rates("\\rate\\25000", true, 1).rate, 99999);
        assert_eq!(cod2_rates("\\rate\\25000", true, 2).rate, 25000);
        assert_eq!(cod2_rates("\\snaps\\10", false, 1).snapshot_msec, 100);
        assert_eq!(cod2_rates("\\snaps\\99", false, 1).snapshot_msec, 33);
        assert!(cod2_rates("\\cl_wwwDownload\\1", false, 1).wants_www);
        assert_eq!(cod2_rates("\\rate\\25000", false, 1).send_rate(500), 1000);
    }

    /// Past `i32` the read saturates as `strtol` does (cod_lnxded
    /// 0x8086b93, cod2_lnxded 0x809088a), so the clamps still hold.
    #[test]
    fn an_overflowing_rate_saturates_into_the_clamp() {
        let r = cod2_rates("\\rate\\99999999999\\snaps\\99999999999", false, 1);
        assert_eq!((r.rate, r.snapshot_msec), (90000, 33));
        let r = cod2_rates("\\rate\\-99999999999\\snaps\\-99999999999", false, 1);
        assert_eq!((r.rate, r.snapshot_msec), (1000, 1000));
        assert!(cod2_rates("\\cl_wwwDownload\\99999999999", false, 1).wants_www);
    }

    /// The off-LAN pacing captured on CoD2 retail (cod2-protocol.md 17.2):
    /// a 1300-byte fragment at rate 5000 waits 309 ms (the 350 ms seen on
    /// 50 ms frames), at 25000 61 ms (100 ms seen), at 1000 1548 ms; a
    /// 20-byte snapshot waits the snapshot interval.
    #[test]
    fn rate_msec_matches_the_retail_intervals() {
        assert_eq!(rate_msec(1500, 5000), 309);
        assert_eq!(rate_msec(4000, 25000), 61);
        assert_eq!(rate_msec(1500, 1000), 1548);
        let at = |next, delayed| Pace::At { next, delayed };
        assert_eq!(pace(1000, 24, false, 25000, 100, false), at(1100, false));
        assert_eq!(pace(1000, 1500, false, 1000, 50, false), at(2548, true));
        assert_eq!(pace(1000, 24, false, 25000, 50, true), at(2000, false));
        assert_eq!(pace(1000, 24, true, 25000, 50, true), Pace::Lan);
    }
}
