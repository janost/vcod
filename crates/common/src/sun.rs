//! The map's sky and sun as the renderer picks them at load, and whether the
//! sky (and so the sun) draws in a frame
//! (docs/research/cod11-shader-scripts.md section 8.4, "The sun").

use crate::asset_source::AssetSource;
use glam::Vec3;

use crate::bsp;
use crate::mapworld::MapWorld;
use crate::material::{Material, MaterialLib};
use crate::mesh::{self, MaterialKind};

/// `scripts/<name>.sun`, the cvar dump a sky block's `sunfile <name>` token
/// names (loaded by CoDMP.exe via `"scripts/%s.sun"`, 0x4e7f30), as 0x4e7be0
/// keeps it. The file sets every field ([`SunFile::parse`]).
#[derive(Debug, Clone, PartialEq)]
pub struct SunFile {
    /// `r_sunsprite_shader`; `None` draws no disc ("0" is how mp_harbor.sun
    /// disables it).
    pub sprite: Option<String>,
    /// `r_sunsprite_size`: the disc's half-width is this times 0.0013110929
    /// at unit distance (0x4e7980), and in 640-wide pixels the radius of
    /// the flare's visibility window (0x4d9250).
    pub sprite_size: f32,
    /// `r_sunflare_shader`; "0" or empty draws no flare.
    pub flare: Option<String>,
    pub flare_min_size: f32,
    pub flare_max_size: f32,
    /// `r_sunflare_*`: `max` is `max_alpha`.
    pub flare_fade: SunFade,
    /// `r_sunblind_*`: darkens the screen, `max` is `max_darken`.
    pub blind: SunFade,
    /// `r_sunglare_*`: lightens the screen, `max` is `max_lighten`.
    pub glare: SunFade,
}

/// How the flare or a screen wash follows the view: `max` within the angle of
/// `cos_max` of the sun, nothing past that of `cos_min`, eased in and out over
/// whole milliseconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SunFade {
    pub cos_min: f32,
    pub cos_max: f32,
    pub max: f32,
    pub fade_in_ms: f32,
    pub fade_out_ms: f32,
}

/// The view angles that look into CoD2's sun, degrees.
const FX_POSITION: &str = "r_sun_fx_position";

impl SunFile {
    /// The cvars a `.sun` file must set, in retail's table order (0x5713c8).
    pub(crate) const KEYS: [&'static str; 20] = [
        "r_sunsprite_shader",
        "r_sunsprite_size",
        "r_sunflare_shader",
        "r_sunflare_min_size",
        "r_sunflare_min_angle",
        "r_sunflare_max_size",
        "r_sunflare_max_angle",
        "r_sunflare_max_alpha",
        "r_sunflare_fadein",
        "r_sunflare_fadeout",
        "r_sunblind_min_angle",
        "r_sunblind_max_angle",
        "r_sunblind_max_darken",
        "r_sunblind_fadein",
        "r_sunblind_fadeout",
        "r_sunglare_min_angle",
        "r_sunglare_max_angle",
        "r_sunglare_max_lighten",
        "r_sunglare_fadein",
        "r_sunglare_fadeout",
    ];

    /// `None` unless the file sets all twenty `r_sun*` cvars: retail's
    /// loader (CoDMP.exe 0x438eb0) then prints the missing ones and fails,
    /// and 0x4e7f30 skips the refill that would draw a sun.
    pub fn parse(text: &str, file: &str) -> Option<SunFile> {
        Self::values(text, file, &Self::KEYS).map(|v| Self::of(&v))
    }

    /// CoD2's file, which sets [`FX_POSITION`] too: the direction to its sun.
    pub fn parse_cod2(text: &str, file: &str) -> Option<(SunFile, Vec3)> {
        let v = Self::values(text, file, &[&Self::KEYS[..], &[FX_POSITION]].concat())?;
        let angles = bsp::parse_vec3(&v[Self::KEYS.len()]).unwrap_or_default();
        let [forward, ..] = crate::x87::angle_vectors(Vec3::from(angles));
        Some((Self::of(&v), forward))
    }

    fn values(text: &str, file: &str, keys: &[&'static str]) -> Option<Vec<String>> {
        crate::text::parse_named(text, file, keys)
            .inspect_err(|m| log::warn!("sunfile: cvars not specified: {}", m.join(" ")))
            .ok()
    }

    fn of(v: &[String]) -> SunFile {
        let shader = |i: usize| (!v[i].is_empty() && v[i] != "0").then(|| v[i].clone());
        let num = |i: usize| crate::text::cvar_float(&v[i]);
        let fade = |[min, max, most, fade_in, fade_out]: [usize; 5]| SunFade {
            cos_min: num(min).to_radians().cos(),
            cos_max: num(max).to_radians().cos(),
            max: num(most),
            fade_in_ms: (num(fade_in) * 1000.0).round(),
            fade_out_ms: (num(fade_out) * 1000.0).round(),
        };
        SunFile {
            sprite: shader(0),
            sprite_size: num(1),
            flare: shader(2),
            flare_min_size: num(3),
            flare_max_size: num(5),
            flare_fade: fade([4, 6, 7, 8, 9]),
            blind: fade([10, 11, 12, 13, 14]),
            glare: fade([15, 16, 17, 18, 19]),
        }
    }
}

/// Each material's draw decision over the lib's parsed surface bits.
pub fn material_kinds(lib: &MaterialLib, bsp: &MapWorld) -> Vec<MaterialKind> {
    bsp.materials
        .iter()
        .map(|m| match lib.get(&m.name) {
            Some(sh) => mesh::material_kind(
                &m.name,
                true,
                sh.surface.nodraw,
                sh.surface.sky || sh.sky.is_some(),
            ),
            None => mesh::material_kind(&m.name, false, false, false),
        })
        .collect()
}

/// Picks the active sky block: highest soup reference count wins, ties go to
/// the alphabetically first name, an empty list means no sky pass.
pub fn pick_sky(candidates: &[(String, u32)]) -> Option<String> {
    candidates
        .iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
        .map(|(name, _)| name.clone())
}

/// The map's active sky: the authored `skyparms` blocks its materials name,
/// ranked by soup reference count. The name and its material index.
pub fn active_sky(
    lib: &MaterialLib,
    bsp: &MapWorld,
    kinds: &[MaterialKind],
) -> Option<(String, u16)> {
    let norm = |s: &str| s.to_lowercase().replace('\\', "/");
    let mut material_idx = std::collections::HashMap::new();
    for (i, m) in bsp.materials.iter().enumerate() {
        material_idx.entry(norm(&m.name)).or_insert(i as u16);
    }
    let mut soup_refs = std::collections::HashMap::<u16, u32>::new();
    for s in &bsp.soups {
        if kinds[s.material as usize] == MaterialKind::Sky {
            *soup_refs.entry(s.material).or_default() += 1;
        }
    }
    let candidates: Vec<(String, u16)> = lib
        .sky_blocks()
        .filter_map(|sh| material_idx.get(&sh.name).map(|&mi| (sh.name.clone(), mi)))
        .collect();
    let with_refs: Vec<(String, u32)> = candidates
        .iter()
        .map(|(n, mi)| (n.clone(), soup_refs.get(mi).copied().unwrap_or(0)))
        .collect();
    let picked = pick_sky(&with_refs)?;
    candidates.into_iter().find(|(n, _)| *n == picked)
}

/// The direction of the map's lump-30 sun light (`world+0x114`), the last
/// kind-1 light. Retail draws no sun without one (0x4e83f0).
pub fn sun_light(bsp: &MapWorld) -> Option<Vec3> {
    bsp.lights
        .iter()
        .rev()
        .find(|w| w[0] == 1)
        .map(|w| Vec3::from_array([7, 8, 9].map(|i| f32::from_bits(w[i]))))
}

/// The sun a map draws: its `.sun` file, the lump-30 light the flare sits on
/// and the worldspawn `sundirection` the disc and the flare's angle test
/// follow. CoD2 and CoD4 have one direction for all of it.
#[derive(Debug, Clone)]
pub struct MapSun {
    pub file: SunFile,
    pub light_dir: Vec3,
    pub dir: Vec3,
}

/// `None` where retail draws no sun: no `sunfile` on the sky block, a `.sun` file that does not
/// load or leaves a cvar out (the world load zeroes the sun state first), or no lump-30 sun light.
pub fn load(fs: &dyn AssetSource, sky: &Material, bsp: &MapWorld) -> Option<MapSun> {
    let name = sky.sunfile.as_ref()?;
    let path = format!("scripts/{name}.sun");
    let Some(bytes) = fs.read(&path) else {
        log::debug!("sunfile: {path} not found");
        return None;
    };
    let file = SunFile::parse(&crate::text::latin1(&bytes), &path)?;
    let light_dir = sun_light(bsp)?;
    Some(MapSun {
        file,
        light_dir,
        dir: Vec3::from(bsp::sun_direction(&bsp.entities)),
    })
}

/// CoD2's sun, `sun/<map>.sun` whatever the sky, with one direction for all
/// of it (cod2-materials.md 9.16).
pub fn load_cod2(fs: &dyn AssetSource, bsp: &MapWorld) -> Option<MapSun> {
    let map = std::path::Path::new(&bsp.name).file_stem()?.to_str()?;
    let path = format!("sun/{map}.sun");
    let Some(bytes) = fs.read(&path) else {
        log::warn!("couldn't load sun file '{path}'");
        return None;
    };
    let (file, dir) = SunFile::parse_cod2(&crate::text::latin1(&bytes), &path)?;
    Some(MapSun {
        file,
        light_dir: dir,
        dir,
    })
}

/// Whether retail's sky stage iterator (0x4e84d0) runs this frame (cod11-shader-scripts.md 8.4.1):
/// a sky surface came through the cell walk, or its box lies wholly past the far plane (0x4e1670),
/// which culled it from the walk, and 0x4e4b70 adds it back.
pub fn sky_drawn(
    walked: bool,
    far: Option<f32>,
    eye: Vec3,
    fwd: Vec3,
    sky_bounds: &[(Vec3, Vec3)],
) -> bool {
    walked
        || far.is_some_and(|far| {
            sky_bounds.iter().any(|&(lo, hi)| {
                // the corner nearest along the view, past the plane's 0.001
                let near = Vec3::select(fwd.cmpgt(Vec3::ZERO), lo, hi);
                fwd.dot(near - eye) > far + 0.001
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_sky_prefers_refs_then_alphabetical() {
        let cands = |pairs: &[(&str, u32)]| {
            pick_sky(
                &pairs
                    .iter()
                    .map(|(n, r)| ((*n).to_string(), *r))
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(cands(&[]), None, "no candidates, no sky pass");
        assert_eq!(
            cands(&[("textures/sky/b", 3), ("textures/sky/a", 7)]).as_deref(),
            Some("textures/sky/a")
        );
        assert_eq!(
            cands(&[("textures/sky/b", 3), ("textures/sky/a", 3)]).as_deref(),
            Some("textures/sky/a"),
            "tie breaks alphabetically"
        );
        // zero-reference candidates stay eligible (presence ranks, not wins)
        assert_eq!(
            cands(&[("textures/sky/b", 0), ("textures/sky/a", 0)]).as_deref(),
            Some("textures/sky/a")
        );
    }

    #[test]
    fn sky_draws_through_the_walk_or_past_the_far_plane() {
        let eye = Vec3::ZERO;
        let fwd = Vec3::X;
        let ahead = [(Vec3::new(3000.0, -10.0, 0.0), Vec3::new(3100.0, 10.0, 10.0))];
        let behind = [(
            Vec3::new(-3100.0, -10.0, 0.0),
            Vec3::new(-3000.0, 10.0, 10.0),
        )];
        assert!(sky_drawn(true, None, eye, fwd, &[]));
        assert!(
            !sky_drawn(false, None, eye, fwd, &ahead),
            "no far plane: the walk only"
        );
        assert!(
            sky_drawn(false, Some(2000.0), eye, fwd, &ahead),
            "wholly past the far plane"
        );
        assert!(
            !sky_drawn(false, Some(3050.0), eye, fwd, &ahead),
            "its near side inside: the walk's to draw"
        );
        assert!(
            !sky_drawn(false, Some(10.0), eye, fwd, &behind),
            "behind the eye"
        );
        assert!(
            !sky_drawn(false, Some(10.0), eye, fwd, &[]),
            "a map without sky surfaces"
        );
    }

    #[test]
    fn sun_file_parses_sprite_cvars() {
        // shaped as scripts/chateau.sun: all twenty cvars, a CRLF line and
        // a key retail does not know
        let moon = "r_sunsprite_shader \"gfx/sun/moon_full\"\nr_sunsprite_size \"32\"\n\
             r_sunflare_shader \"gfx/sun/moon_flare\"\nr_sunflare_min_size \"0\"\n\
             r_sunflare_min_angle \"45\"\nr_sunflare_max_size \"120\"\n\
             r_sunflare_max_angle \"2\"\nr_sunflare_max_alpha \"1\"\n\
             r_sunflare_fadein \"1\"\nr_sunflare_fadeout \".2\"\n\
             r_sunblind_min_angle \"1\"\nr_sunblind_max_angle \"5\"\n\
             r_sunblind_max_darken \".01\"\nr_sunblind_fadein \".5\"\n\
             r_sunblind_fadeout \"3\"\nr_sunglare_min_angle \"30\"\n\
             r_sunglare_max_angle \"5\"\nr_sunglare_max_lighten \".005\"\r\n\
             r_sunglare_fadein \".1\"\nr_sunglare_fadeout \"3\"\nr_bogus 3\n";
        let sf = SunFile::parse(moon, "x").expect("a full file loads");
        assert_eq!(sf.sprite.as_deref(), Some("gfx/sun/moon_full"));
        assert_eq!(sf.sprite_size, 32.0);
        assert_eq!(sf.flare.as_deref(), Some("gfx/sun/moon_flare"));
        assert_eq!(sf.flare_max_size, 120.0);
        assert_eq!((sf.flare_fade.max, sf.flare_fade.fade_out_ms), (1.0, 200.0));
        assert_eq!((sf.blind.max, sf.glare.max), (0.01, 0.005));
        assert_eq!(sf.glare.fade_in_ms, 100.0);
        assert!((sf.glare.cos_min - 0.75f32.sqrt()).abs() < 1e-6);
        // "0" draws no disc (mp_harbor.sun); a value atof reads no number in is
        // 0; a comment behind a value is no part of it
        let harbor = moon
            .replace("max_alpha \"1\"", "max_alpha .5 // px")
            .replace("\"gfx/sun/moon_full\"", "\"0\"")
            .replace("max_size \"120\"", "max_size \"big\"");
        let sf = SunFile::parse(&harbor, "x").unwrap();
        assert_eq!((sf.sprite, sf.flare_max_size), (None, 0.0));
        assert_eq!(sf.flare_fade.max, 0.5, "a comment behind a value");
        // 0x438eb0 fails a file that leaves any cvar out, so no sun draws
        let partial = moon.replace("r_sunglare_fadeout \"3\"\n", "");
        assert_eq!(SunFile::parse(&partial, "x"), None);
        // CoD2 needs the sun's place too, the angles of a view into it
        assert_eq!(SunFile::parse_cod2(moon, "x"), None);
        let placed = format!("{moon}r_sun_fx_position \"-30 90 0\"\n");
        let (file, dir) = SunFile::parse_cod2(&placed, "x").expect("a full CoD2 file loads");
        assert_eq!(Some(file), SunFile::parse(moon, "x"));
        let up_left = Vec3::new(0.0, 0.75f32.sqrt(), 0.5);
        assert!(dir.abs_diff_eq(up_left, 1e-6), "{dir}");
    }
}
