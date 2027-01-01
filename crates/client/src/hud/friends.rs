//! Teammates on the compass (`CG_PLAYER_COMPASS_FRIENDS`): the ones in the
//! snapshot, and the one out of it the server packs into
//! `iCompassFriendInfo`. docs/research/cod11-hud-protocol.md, section 9,
//! "Compass friendlies"; CoD2 draws them itself (cod2-hud.md 6).

use super::HudQuad;
use super::hudelem::Virtual;
use super::player::{COMPASS_RADIUS, compass_offset};

pub use vcod_common::net::flags::EF_FRIEND_PING as PS_EF_FRIEND_PING;
pub use vcod_common::net::flags::EF_PING;

/// A teammate seen this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sighting {
    pub client: u32,
    pub at: Mark,
    /// World degrees.
    pub yaw: f32,
    pub pinged: bool,
}

/// Where a teammate is: a world point, or, past the packed offset's range, a
/// unit direction from the viewer drawn on the compass rim.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    At([f32; 2]),
    Toward([f32; 2]),
}

impl Mark {
    /// Its place off the compass's centre.
    pub fn offset(self, view_yaw: f32, eye: [f32; 3]) -> (f32, f32) {
        match self {
            Mark::At([x, y]) => compass_offset(view_yaw, eye, [x, y, 0.0]),
            Mark::Toward([x, y]) => {
                let (ox, oy) = compass_offset(view_yaw, [0.0; 3], [x, y, 0.0]);
                let len = (ox * ox + oy * oy).sqrt().max(f32::EPSILON);
                (ox / len * COMPASS_RADIUS, oy / len * COMPASS_RADIUS)
            }
        }
    }
}

/// `iCompassFriendInfo` read against the playerstate's origin, CoD2's against the eye. 0 is
/// nobody.
pub fn decode_friend_info(info: i32, origin: [f32; 3], pinged: bool) -> Option<Sighting> {
    if info == 0 {
        return None;
    }
    let info = info as u32;
    let offset = |shift: u32| ((info >> shift) & 0x1ff) as f32 * 4.0 - 1020.0;
    let (dx, dy) = (offset(6), offset(15));
    let clamped = |d: f32| d == 1024.0 || d == -1020.0;
    let at = if clamped(dx) || clamped(dy) {
        let len = (dx * dx + dy * dy).sqrt();
        Mark::Toward([dx / len, dy / len])
    } else {
        Mark::At([origin[0] + dx, origin[1] + dy])
    };
    Some(Sighting {
        client: info & 0x3f,
        at,
        yaw: f32::from((info >> 24) as u8 as i8) * 1.40625,
        pinged,
    })
}

#[derive(Clone, Copy, Default)]
struct Slot {
    /// When last seen; 0 is never.
    seen: i32,
    at: Option<Mark>,
    yaw: f32,
    flash_until: i32,
}

/// A teammate stays on the compass this long after it was last seen.
const LINGER_MS: i32 = 800;
/// Icon size, virtual units, at `cg_hudCompassSize` 1.
const ICON: f32 = 10.0;

/// One slot per client, kept across frames.
pub struct CompassFriends {
    slots: [Slot; 64],
}

impl Default for CompassFriends {
    fn default() -> Self {
        CompassFriends {
            slots: [Slot::default(); 64],
        }
    }
}

impl CompassFriends {
    /// Stamps each sighting at `now`. A ping arms the `ping_ms` flash (3 s
    /// on 1.1) unless one is already running.
    pub fn feed(&mut self, now: i32, sightings: impl IntoIterator<Item = Sighting>, ping_ms: i32) {
        for s in sightings {
            let Some(slot) = self.slots.get_mut(s.client as usize) else {
                continue;
            };
            slot.seen = now;
            slot.at = Some(s.at);
            slot.yaw = s.yaw;
            if s.pinged && now.wrapping_sub(slot.flash_until) >= 0 {
                slot.flash_until = now.wrapping_add(ping_ms);
            }
        }
    }

    /// Where every teammate seen in the last 800 ms but `own` was; `pinged` picks the chat icon
    /// over the arrow, on the second half of each 500 ms flash period.
    pub fn live(&mut self, now: i32, own: i32) -> Vec<Sighting> {
        let mut live = Vec::new();
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if now.wrapping_sub(slot.seen) < 0 {
                slot.seen = 0;
            }
            let Some(at) = slot.at else {
                continue;
            };
            if now.wrapping_sub(slot.seen) > LINGER_MS || i as i32 == own {
                continue;
            }
            let flash_left = slot.flash_until.wrapping_sub(now);
            live.push(Sighting {
                client: i as u32,
                at,
                yaw: slot.yaw,
                pinged: flash_left > 0 && flash_left % 500 >= 250,
            });
        }
        live
    }

    /// The icons in `rgba`, turned by the viewer's yaw against each teammate's.
    pub fn build(
        &mut self,
        now: i32,
        own: i32,
        (view_yaw, eye): (f32, [f32; 3]),
        (centre, rgba): ((f32, f32), [f32; 4]),
        v: &Virtual,
        out: &mut Vec<HudQuad>,
    ) {
        for s in self.live(now, own) {
            let (dx, dy) = s.at.offset(view_yaw, eye);
            let (cx, cy) = (centre.0 + dx, centre.1 + dy);
            let half = ICON / 2.0;
            if s.pinged {
                out.push(v.quad(
                    cx - half,
                    cy - half,
                    ICON,
                    ICON,
                    rgba,
                    "gfx/hud/hud@objective_friendly_chat.tga",
                ));
            } else {
                let corners = [[-half, -half], [half, -half], [half, half], [-half, half]];
                out.push(v.rotated(
                    (cx, cy),
                    corners,
                    view_yaw - s.yaw,
                    rgba,
                    "gfx/hud/hud@objective_friendly.tga",
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(client: u32, at: Mark, pinged: bool) -> Sighting {
        Sighting {
            client,
            at,
            yaw: 0.0,
            pinged,
        }
    }

    #[test]
    fn a_teammate_lingers_800_ms_and_never_shows_for_ourselves() {
        let mut c = CompassFriends::default();
        c.feed(10_000, [seen(3, Mark::At([0.0; 2]), false)], 3000);
        c.feed(10_000, [seen(5, Mark::At([0.0; 2]), false)], 3000);
        let live = |c: &mut CompassFriends, now| -> Vec<u32> {
            c.live(now, 5).into_iter().map(|s| s.client).collect()
        };
        assert_eq!(live(&mut c, 10_000), [3]);
        assert_eq!(live(&mut c, 10_800), [3]);
        assert!(live(&mut c, 10_801).is_empty());
        // A clock that ran backward (a new map) forgets the sighting.
        c.feed(10_000, [seen(3, Mark::At([0.0; 2]), false)], 3000);
        assert!(live(&mut c, 5_000).is_empty());
        let edge = i32::MAX - 100;
        let mut c = CompassFriends::default();
        c.feed(edge, [seen(3, Mark::At([0.0; 2]), false)], 3000);
        assert_eq!(live(&mut c, edge.wrapping_add(800)), [3], "the wrap");
        assert!(live(&mut c, edge.wrapping_add(801)).is_empty());
    }

    #[test]
    fn a_ping_flashes_the_chat_icon_for_three_seconds() {
        let mut c = CompassFriends::default();
        c.feed(1_000, [seen(2, Mark::At([0.0; 2]), true)], 3000);
        let chat = |c: &mut CompassFriends, now: i32| {
            c.feed(now, [seen(2, Mark::At([0.0; 2]), true)], 3000);
            c.live(now, -1)[0].pinged
        };
        // 3000 ms left: 0 into the period, the arrow; 250 left of a period
        // and above it, the chat icon.
        assert!(!chat(&mut c, 1_000));
        assert!(chat(&mut c, 1_100), "2900 left, 400 into the period");
        assert!(!chat(&mut c, 1_300), "2700 left, 200 into the period");
        // Held ping: the flash re-arms only once the last one ran out.
        assert!(!chat(&mut c, 3_990));
        assert!(!chat(&mut c, 4_000), "re-armed: 3000 left");
        assert!(chat(&mut c, 4_100));
        let mut c = CompassFriends::default();
        let at = |ms: i32| (i32::MAX - 100).wrapping_add(ms);
        c.feed(at(0), [seen(2, Mark::At([0.0; 2]), true)], 3000);
        assert!(chat(&mut c, at(100)), "across the wrap");
        assert!(!chat(&mut c, at(300)));
        assert!(!chat(&mut c, at(3000)), "re-armed after it");
        assert!(chat(&mut c, at(3100)));
    }

    #[test]
    fn friend_info_unpacks_the_offset_and_the_rim_direction() {
        // Slot 7, 256 units east and 128 north, yaw byte 64 (90 degrees).
        let pack = |dx: i32, dy: i32| {
            7 | ((dx / 4 + 255) as u32) << 6 | ((dy / 4 + 255) as u32) << 15 | 64 << 24
        };
        let s = decode_friend_info(pack(256, 128) as i32, [100.0, 200.0, 0.0], true).unwrap();
        assert_eq!(s.client, 7);
        assert_eq!(s.at, Mark::At([356.0, 328.0]));
        assert_eq!(s.yaw, 90.0);
        assert!(s.pinged);
        // Clamped to the edge of the range: only the direction survives.
        let s = decode_friend_info(pack(1024, 0) as i32, [100.0, 200.0, 0.0], false).unwrap();
        let Mark::Toward([x, y]) = s.at else {
            panic!("{:?}", s.at);
        };
        assert!((x - 1.0).abs() < 1e-3 && y.abs() < 1e-2, "{x} {y}");
        assert_eq!(decode_friend_info(0, [0.0; 3], false), None);
        // A negative yaw byte.
        let s = decode_friend_info(
            (pack(0, 0) & 0xff_ffff) as i32 | (0xc0u32 << 24) as i32,
            [0.0; 3],
            false,
        )
        .unwrap();
        assert_eq!(s.yaw, -90.0);
    }

    #[test]
    fn a_teammate_ahead_sits_above_the_centre_and_a_far_one_on_the_rim() {
        let mut c = CompassFriends::default();
        c.feed(
            0,
            [
                seen(1, Mark::At([512.0, 0.0]), false),
                seen(2, Mark::Toward([0.0, 1.0]), false),
            ],
            3000,
        );
        let mut out = Vec::new();
        c.build(
            0,
            -1,
            (0.0, [0.0; 3]),
            ((55.0, 425.0), [1.0; 4]),
            &Virtual::new((640.0, 480.0)),
            &mut out,
        );
        let centre = |q: &HudQuad| {
            let x = q.verts.iter().map(|v| v[0]).sum::<f32>() / 4.0;
            let y = q.verts.iter().map(|v| v[1]).sum::<f32>() / 4.0;
            (x, y)
        };
        let (x, y) = centre(&out[0]);
        assert!(
            (x - 55.0).abs() < 1e-3 && (y - (425.0 - 21.875)).abs() < 1e-3,
            "{x} {y}"
        );
        // Due left (+y with the viewer facing +x), at the full radius.
        let (x, y) = centre(&out[1]);
        assert!(
            (x - (55.0 - 43.75)).abs() < 1e-3 && (y - 425.0).abs() < 1e-3,
            "{x} {y}"
        );
        assert!(
            out.iter()
                .all(|q| *q.texture == *"gfx/hud/hud@objective_friendly.tga")
        );
    }
}
