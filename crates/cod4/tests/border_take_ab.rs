//! The border take (cod4-collision.md 3.4): 400 retail `playerPhysicsTrace`
//! sweeps over mp_crash's terrain, aimed at the triangle arm's face,
//! edge and corner, the border arm and its border sphere, replayed through
//! the server's trace. `COD4_DIR` unset passes vacuously.

use glam::Vec3;
use vcod_cod4::collision::ClipMap;
use vcod_cod4::map::Map;
use vcod_cod4::pmove::{PLAYER_MAXS, PLAYER_MINS};
use vcod_cod4::testing::cod4_install;
use vcod_common::clipmap::ClipTrace;
use vcod_common::x87;

const TAKE: &str = include_str!("fixtures/clip/border-take-mp_crash-1.7.txt");
/// `playerPhysicsTrace`'s mask (`cod4_lnxded` 0x80c1e98).
const MASK: u32 = 0x82_0011;

fn bits(t: &ClipTrace, point: Vec3) -> [u32; 10] {
    let flags = u32::from(t.allsolid) | u32::from(t.startsolid) << 8 | u32::from(t.walkable) << 16;
    [
        t.fraction.to_bits(),
        t.normal.x.to_bits(),
        t.normal.y.to_bits(),
        t.normal.z.to_bits(),
        flags,
        t.contents,
        t.surface_flags,
        point.x.to_bits(),
        point.y.to_bits(),
        point.z.to_bits(),
    ]
}

/// Each sweep's fraction, normal, flags, contents and surface flags are
/// retail's to the bit, and so is the point the builtin returns, `start +
/// (end - start) f` rounded once (0x80c1ecb..0x80c1ef8).
#[test]
fn the_border_takes_sweeps_trace_as_retails() {
    let Some(install) = cod4_install() else {
        return;
    };
    let (_, walked) = Map::load(&install, "english", "mp_crash").unwrap();
    let clip = ClipMap::from_assets(&walked.assets).unwrap();
    let mut rows = 0;
    let mut bad = Vec::new();
    for line in TAKE.lines().filter(|l| !l.starts_with('#')) {
        let w: Vec<&str> = line.split_whitespace().collect();
        let h: Vec<u32> = w[2..]
            .iter()
            .map(|x| u32::from_str_radix(x, 16).unwrap())
            .collect();
        let v = |i: usize| {
            Vec3::new(
                f32::from_bits(h[i]),
                f32::from_bits(h[i + 1]),
                f32::from_bits(h[i + 2]),
            )
        };
        let (start, end) = (v(0), v(3));
        let t = clip.trace(start, end, PLAYER_MINS, PLAYER_MAXS, MASK);
        let ours = bits(&t, x87::lerp_stored(start, end, t.fraction));
        rows += 1;
        if ours[..] != h[6..] {
            bad.push(format!("{} {start} -> {end}: ours {ours:08x?}", w[1]));
        }
    }
    assert_eq!(rows, 400);
    assert!(
        bad.is_empty(),
        "{} of {rows} part:\n{}",
        bad.len(),
        bad.join("\n")
    );
}
