//! The outdoor map (`$outdoor`): the height of the first solid under the sky over a 512 x 512 grid
//! of the world's surface bounds, so snow stops at roofs. `R_RegisterOutdoorImage` (Mac 0x00108248)
//! and `R_GenerateOutdoorImage` (Mac 0x00108460); docs/research/cod2-materials.md 9.14.

use crate::collision::ClipMap;
use crate::d3dbsp::D3dBsp;
use glam::Vec3;
use std::ops::Range;
use vcod_common::mapworld::OutdoorMap;

/// The downward trace's mask (`CM_BoxTrace(..., 0, 0x2001)`).
pub const MASK: u32 = 0x2001;

/// The bounds `R_RegisterOutdoorImage` gathers: every draw surface but a
/// sky one (`gameFlags & 8`, `sky(material)`), an empty axis made 0, a
/// flat one grown half a unit each way.
pub fn bounds(b: &D3dBsp, sky: impl Fn(usize) -> bool) -> (Vec3, Vec3) {
    let drawn = (b.surfaces.iter()).filter(|s| s.material >= 0 && !sky(s.material as usize));
    let runs = drawn.map(|s| {
        let first = s.first_vertex.max(0) as usize;
        first..first + s.vertex_count as usize
    });
    let listed = listed(b.verts.len(), runs);
    let points = b.verts.iter().zip(listed).filter(|(_, listed)| *listed);
    box_of(points.map(|(v, _)| v.xyz))
}

/// Whether each of `n` vertices is in one of `runs`, which surfaces may share. A run past them
/// counts for nothing.
fn listed(n: usize, runs: impl Iterator<Item = Range<usize>>) -> Vec<bool> {
    // how many more runs hold a vertex than hold the one before it
    let mut more = vec![0i32; n + 1];
    for run in runs.filter(|r| r.end <= n) {
        more[run.start] += 1;
        more[run.end] -= 1;
    }
    let held = more.iter().take(n).scan(0, |held, more| {
        *held += more;
        Some(*held > 0)
    });
    held.collect()
}

/// [`bounds`] with the sky read off the bsp: surface flag 0x4, which on the stock maps that snow
/// says what the material file's `gameFlags & 8` says.
pub fn sky_bounds(b: &D3dBsp) -> (Vec3, Vec3) {
    bounds(b, |m| {
        b.materials.get(m).is_some_and(|m| m.surface_flags & 4 != 0)
    })
}

/// `ClearBounds`, `ExpandBounds` over `points`, then the register step's
/// fix-ups.
fn box_of(points: impl Iterator<Item = Vec3>) -> (Vec3, Vec3) {
    let (mut lo, mut hi) = points.fold(
        (Vec3::splat(131072.0), Vec3::splat(-131072.0)),
        |(lo, hi), p| (lo.min(p), hi.max(p)),
    );
    for k in 0..3 {
        if lo[k] == 131072.0 {
            lo[k] = 0.0;
            hi[k] = 0.0;
        }
        if hi[k] - lo[k] < 1.0 {
            lo[k] -= 0.5;
            hi[k] += 0.5;
        }
    }
    (lo, hi)
}

/// `R_GenerateOutdoorImage`: a point trace per texel from a unit over
/// the box to a unit under it, its end's height floored into 0..=255.
pub fn generate(clip: &ClipMap, mins: Vec3, maxs: Vec3) -> OutdoorMap {
    // The globals the register step leaves: scale (texels or levels per unit), its reciprocal
    // and the offset `-mins * scale`.
    let size = Vec3::from(OutdoorMap::SIZE.map(|n| n as f32));
    let scale = (size - 1.0) / (maxs - mins);
    let inv = 1.0 / scale;
    let offset = -mins * scale;
    let (top, bottom) = (maxs.z + 1.0, mins.z - 1.0);
    let mut heights = vec![0u8; (OutdoorMap::SIZE[0] * OutdoorMap::SIZE[1]) as usize];
    for row in 0..OutdoorMap::SIZE[1] {
        let y = ((row as f32 + 0.5) - offset.y) * inv.y;
        for col in 0..OutdoorMap::SIZE[0] {
            let x = ((col as f32 + 0.5) - offset.x) * inv.x;
            let tr = clip.trace(
                Vec3::new(x, y, top),
                Vec3::new(x, y, bottom),
                Vec3::ZERO,
                Vec3::ZERO,
                MASK,
            );
            let z = top + (bottom - top) * tr.fraction;
            let level = (z * scale.z + offset.z).floor() as i32;
            heights[(row * OutdoorMap::SIZE[0] + col) as usize] = level.clamp(0, 255) as u8;
        }
    }
    OutdoorMap {
        mins,
        maxs,
        heights,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_world_spans_a_unit_round_the_origin() {
        let (lo, hi) = box_of(std::iter::empty());
        assert_eq!((lo, hi), (Vec3::splat(-0.5), Vec3::splat(0.5)));
    }

    #[test]
    fn surfaces_that_share_a_run_are_walked_once() {
        let at = |runs: &[Range<usize>]| listed(5, runs.iter().cloned());
        assert_eq!(at(&[1..2, 1..3, 4..9]), [false, true, true, false, false]);
        let start = std::time::Instant::now();
        let all = listed(1 << 16, std::iter::repeat_n(0..1 << 16, 2_000_000));
        assert!(all.iter().all(|&l| l) && start.elapsed().as_secs() < 5);
    }

    #[test]
    fn mp_downtown_is_open_over_its_street() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let data = fs.read("maps/mp/mp_downtown.d3dbsp").unwrap();
        let file = crate::map::MapFile::parse(&data).unwrap();
        let (mins, maxs) = file.outdoor_bounds();
        let map = generate(&file.clip().unwrap(), mins, maxs);
        assert_eq!(
            (map.mins, map.maxs),
            (
                Vec3::new(-1857.0, -4864.0, -128.0),
                Vec3::new(5184.0, 3328.0, 1204.0)
            )
        );
        // Streets low, roofs high, the void past the map at level 0.
        let levels: std::collections::HashSet<u8> = map.heights.iter().copied().collect();
        assert!(levels.len() > 200, "{} levels", levels.len());
        assert_eq!(map.heights[0], 0);
    }

    /// [`sky_bounds`] reads the bounds off the bsp alone, so the flag must say what the material's
    /// file says.
    #[test]
    fn the_sky_flag_matches_the_material_files_on_the_snow_maps() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        for map in ["mp_downtown", "mp_harbor", "mp_leningrad", "mp_railyard"] {
            let b = D3dBsp::parse(&fs.read(&format!("maps/mp/{map}.d3dbsp")).unwrap()).unwrap();
            for m in &b.materials {
                let file = fs
                    .read(&format!("materials/{}", m.name))
                    .and_then(|d| crate::material::MaterialFile::parse(&d).ok());
                let game_sky = file.is_some_and(|f| f.game_flags & 8 != 0);
                assert_eq!(m.surface_flags & 4 != 0, game_sky, "{map} {}", m.name);
            }
        }
    }
}
