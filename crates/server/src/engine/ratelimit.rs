//! Contains routines ported from the ioquake3 GPL source, Copyright (C) 1999-2005 Id Software, Inc. and the ioquake3 contributors.
//! See NOTICE.
//!
//! The connectionless query limiter all three games put in front of
//! `getinfo`, `getstatus` and `getchallenge`, so a spoofed `getstatus`
//! cannot use the server as a reflector. ioq3's `SVC_RateLimitAddress` and
//! `outboundLeakyBucket`; retail 1.1, CoD2 1.3 and CoD4 1.7 answer every
//! query (docs/protocol-1.1.md, "What vcod's server does that retail does
//! not"). A `connect` and CoD2's answer to a packet of no client are limited
//! too, as each draws a reply. A limited request is dropped silently.

use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use super::link::per_ip_capped;

/// Per source ip: a burst of 10 queries, one back per second.
pub const ADDR_BURST: u32 = 10;
pub const ADDR_PERIOD: Duration = Duration::from_secs(1);
/// The `connect`s one public ip gets handled, and CoD2's `disconnect`s to it:
/// a burst of 10, one back per 100 ms. A client sends one `connect` every
/// 3 s until it is answered, so this holds off no household.
pub const REPLY_BURST: u32 = 10;
pub const REPLY_PERIOD: Duration = Duration::from_millis(100);
/// All `getinfo` and `getstatus` replies: a burst of 10, one back per 100 ms.
pub const GLOBAL_BURST: u32 = 10;
pub const GLOBAL_PERIOD: Duration = Duration::from_millis(100);
/// Source ips tracked at once; the least recently seen is evicted.
pub const MAX_BUCKETS: usize = 1024;

/// ioq3 `leakyBucket_t`: `used` tokens, one drained per period.
struct Bucket {
    last: Instant,
    used: u32,
}

impl Bucket {
    fn new(now: Instant) -> Self {
        Bucket { last: now, used: 0 }
    }

    /// `SVC_RateLimit`. True when this request is over the limit.
    fn limited(&mut self, now: Instant, burst: u32, period: Duration) -> bool {
        let interval = now.saturating_duration_since(self.last);
        let expired = interval.as_micros() / period.as_micros();
        if expired > u128::from(self.used) {
            self.used = 0;
            self.last = now;
        } else {
            self.used -= expired as u32;
            self.last += period * expired as u32;
        }
        if self.used < burst {
            self.used += 1;
            return false;
        }
        true
    }
}

/// A bucket per source ip.
#[derive(Default)]
struct Addrs(HashMap<IpAddr, Bucket>);

impl Addrs {
    /// `SVC_RateLimitAddress`.
    fn limited(&mut self, from: IpAddr, now: Instant, burst: u32, period: Duration) -> bool {
        if !self.0.contains_key(&from) && self.0.len() >= MAX_BUCKETS {
            let oldest = *self.0.iter().min_by_key(|(_, b)| b.last).unwrap().0;
            self.0.remove(&oldest);
        }
        self.0
            .entry(from)
            .or_insert_with(|| Bucket::new(now))
            .limited(now, burst, period)
    }
}

/// The queries' buckets, a set per source ip in front of one for all status
/// replies, and the reply buckets, `connect`s apart from strays so that a
/// client whose server restarted under it holds no `connect` of its
/// neighbours off.
#[derive(Default)]
pub struct RateLimiter {
    /// Started at the first query, on the caller's clock.
    global: Option<Bucket>,
    addrs: Addrs,
    connects: Addrs,
    strays: Addrs,
}

impl RateLimiter {
    /// Whether the connectionless command `cmd` (lower case) from `from`
    /// goes unanswered. `getinfo` and `getstatus` take the address's bucket
    /// and then the global one, in ioq3's order; `getchallenge` only the
    /// address's, so a flood of spoofed status queries cannot hold joins
    /// off. `connect` takes its own ([`REPLY_BURST`]), and none from the
    /// addresses the slot cap exempts too (a LAN party, a test's bots).
    /// Anything else passes.
    pub fn limited(&mut self, cmd: &str, from: IpAddr, now: Instant) -> bool {
        match cmd {
            "getinfo" | "getstatus" => {
                self.addrs.limited(from, now, ADDR_BURST, ADDR_PERIOD)
                    || self.global.get_or_insert_with(|| Bucket::new(now)).limited(
                        now,
                        GLOBAL_BURST,
                        GLOBAL_PERIOD,
                    )
            }
            "getchallenge" => self.addrs.limited(from, now, ADDR_BURST, ADDR_PERIOD),
            "connect" => {
                per_ip_capped(from) && self.connects.limited(from, now, REPLY_BURST, REPLY_PERIOD)
            }
            _ => false,
        }
    }

    /// Whether a packet of no client from `from` gets no `disconnect`.
    pub fn stray_limited(&mut self, from: IpAddr, now: Instant) -> bool {
        self.strays.limited(from, now, REPLY_BURST, REPLY_PERIOD)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(i: u32) -> IpAddr {
        IpAddr::from(i.to_be_bytes())
    }

    #[test]
    fn the_address_table_is_bounded() {
        let now = Instant::now();
        let mut l = RateLimiter::default();
        for i in 0..MAX_BUCKETS as u32 + 8 {
            // Spread over time so the global bucket stays open and the
            // eviction order is defined.
            assert!(!l.limited("getinfo", ip(i), now + GLOBAL_PERIOD * i));
        }
        assert_eq!(l.addrs.0.len(), MAX_BUCKETS);
        // The least recently seen addresses went first.
        assert!(!l.addrs.0.contains_key(&ip(0)));
        assert!(l.addrs.0.contains_key(&ip(MAX_BUCKETS as u32 + 7)));
    }

    #[test]
    fn a_challenge_is_not_held_off_by_a_status_flood() {
        let now = Instant::now();
        let mut l = RateLimiter::default();
        let answered = (0..100)
            .filter(|&i| !l.limited("getstatus", ip(i), now))
            .count();
        assert_eq!(answered, GLOBAL_BURST as usize);
        assert!(!l.limited("getchallenge", ip(1000), now));
        // Its own address's bucket still applies.
        for _ in 1..ADDR_BURST {
            assert!(!l.limited("getchallenge", ip(1000), now));
        }
        assert!(l.limited("getchallenge", ip(1000), now));
    }

    /// A household of ten that connects at once, and again 3 s later, is
    /// let through; so is any number from the LAN, and a packet of no
    /// client takes nothing from them.
    #[test]
    fn connects_have_their_own_buckets() {
        let now = Instant::now();
        let mut l = RateLimiter::default();
        let passed = |l: &mut RateLimiter, from, n, now| {
            (0..n).filter(|_| !l.limited("connect", from, now)).count()
        };
        let wan = IpAddr::from([203, 0, 113, 5]);
        let strays = (0..100).filter(|_| !l.stray_limited(wan, now)).count();
        assert_eq!(strays, REPLY_BURST as usize);
        assert_eq!(passed(&mut l, wan, 100, now), REPLY_BURST as usize);
        let later = now + Duration::from_secs(3);
        assert_eq!(passed(&mut l, wan, 10, later), 10);
        assert_eq!(
            passed(&mut l, IpAddr::from([192, 168, 1, 2]), 100, now),
            100
        );
        assert!(!l.limited("getchallenge", wan, now));
    }
}
