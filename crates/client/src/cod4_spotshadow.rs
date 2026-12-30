//! CoD4's spot light shadow maps (techniques 11 and 13, docs/research/cod4-world.md 3.5): which
//! lights hold a tile, and their matrices. The passes are the sun's
//! (`cod4_sunshadow::SunShadowPass::encode_spot`).

use glam::{Mat4, Vec3, Vec4};
use vcod_common::fguard;
use vcod_common::mapworld::ModelLightSource;

/// Four 512 tiles stacked (`R_RENDERTARGET_SHADOWMAP_SPOT`), one a shadowed light.
pub(crate) const TILE: u32 = 512;
pub(crate) const TILES: u32 = 4;
/// `sm_maxLights`' maximum and default (0x62c15a).
pub const MAX_LIGHTS: usize = 4;

/// `spotShadowmapPixelAdjust` of a 512 tile (`R_AddSpotShadowsForLight`): the four taps' offsets,
/// in the map's coordinates.
pub(crate) const PIXEL_ADJUST: [f32; 4] = [1.0 / 2048.0, 1.0 / 4096.0, 1.0 / 1024.0, -1.0 / 8192.0];

/// The spot shadow dvars (iw3mp.exe 1.7, cod4-world.md 3.5).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// `r_spotLightShadows` and `sm_spotEnable`, both on.
    pub on: bool,
    /// `r_spotLightEntityShadows`, `r_spotLightSModelShadows`.
    pub entities: bool,
    pub smodels: bool,
    /// `sm_maxLights`, 0..=4.
    pub max_lights: usize,
    /// `sm_spotShadowFadeTime`, seconds.
    pub fade_time: f32,
    /// `sm_lightScore_eyeProjectDist`.
    pub eye_project_dist: f32,
    /// `sm_lightScore_spotProjectFrac`.
    pub spot_project_frac: f32,
    /// `sm_polygonOffsetBias`, `sm_polygonOffsetScale`.
    pub offset_bias: f32,
    pub offset_scale: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            on: true,
            entities: true,
            smodels: true,
            max_lights: MAX_LIGHTS,
            fade_time: 1.0,
            eye_project_dist: 64.0,
            spot_project_frac: 0.125,
            offset_bias: 0.5,
            offset_scale: 2.0,
        }
    }
}

/// A spot light's radius and outer cone cosine off its constants.
fn cone(l: &ModelLightSource) -> (f32, f32) {
    let [scale, bias, _] = l.spot_factors;
    // factors are 1 / (inner - outer) and -outer times that
    let cos_outer = if scale != 0.0 { -bias / scale } else { 0.5 };
    (1.0 / l.inv_radius, fguard::clamp(cos_outer, 0.01, 0.999))
}

/// `R_ShadowedSpotLightScore` (cod4-world.md 3.5).
pub fn score(l: &ModelLightSource, eye: Vec3, fwd: Vec3, s: &Settings) -> f32 {
    const LUMA: Vec3 = Vec3::new(0.2989, 0.587, 0.114);
    let radius = 1.0 / l.inv_radius;
    let looked_at = eye + fwd * s.eye_project_dist;
    // `dir` points back at the light, so down the beam is against it
    let lit = Vec3::from(l.origin) - Vec3::from(l.dir) * radius * s.spot_project_frac;
    let brightness = Vec3::from(l.colour).dot(LUMA);
    radius * brightness / ((lit - looked_at).length() + 1.0)
}

/// Best first, at most `sm_maxLights` (cod4-world.md 3.5), out of the lights a visible surface
/// stores (`used`). Lights are taken from the highest index down, and of two equal scores the one
/// taken first stays ahead.
pub fn candidates(
    lights: &[Option<ModelLightSource>],
    used: &[bool],
    eye: Vec3,
    fwd: Vec3,
    s: &Settings,
) -> Vec<usize> {
    let count = lights.len().min(used.len());
    let eligible = (1..count).rev().filter_map(|n| {
        let l = lights[n].as_ref()?;
        (used[n] && l.spot && l.can_shadow).then(|| (n, score(l, eye, fwd, s)))
    });
    let mut ranked: Vec<(usize, f32)> = Vec::with_capacity(s.max_lights + 1);
    for (n, worth) in eligible {
        // past every entry not scored below it (a NaN never is)
        let below = |w: &f32| w.partial_cmp(&worth) == Some(std::cmp::Ordering::Less);
        let ahead = ranked.iter().take_while(|(_, w)| !below(w)).count();
        ranked.insert(ahead, (n, worth));
        ranked.truncate(s.max_lights);
    }
    ranked.into_iter().map(|(n, _)| n).collect()
}

/// Its index, its fade (`lightSpotFactors.w`) and whether it is on its way out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Entry {
    pub light: usize,
    pub fade: f32,
    fading_out: bool,
}

/// `GfxShadowedLightHistory`: each entry a tile in order, and last frame's used lights.
#[derive(Clone, Debug, Default)]
pub struct History {
    pub entries: Vec<Entry>,
    last: i32,
    was_used: Vec<bool>,
}

impl History {
    /// `R_ChooseShadowedLights` (cod4-world.md 3.5) at `time` ms. A frame at last frame's time
    /// changes nothing. The step is unsigned (0x5fbcfa): a clock set back ends every fade.
    pub fn update(&mut self, candidates: &[usize], used: &[bool], time: i32, s: &Settings) {
        let dt = time.wrapping_sub(self.last) as u32;
        if dt == 0 {
            return;
        }
        self.last = time;
        let step = dt as f32 * 0.001 / s.fade_time.max(0.01);
        let stored = |light: usize| used.get(light).copied().unwrap_or(false);
        drop_where(&mut self.entries, |e| {
            if !stored(e.light) {
                return true;
            }
            if !e.fading_out {
                e.fading_out = true;
                return false;
            }
            e.fade -= step;
            e.fade < 0.01
        });
        for &light in candidates {
            if let Some(held) = self.entries.iter_mut().find(|e| e.light == light) {
                held.fading_out = false;
                held.fade = (held.fade + step).min(1.0);
                continue;
            }
            if self.entries.len() < s.max_lights {
                let seen = self.was_used.get(light).copied().unwrap_or(false);
                self.entries.push(Entry {
                    light,
                    fade: if seen { step.min(1.0) } else { 1.0 },
                    fading_out: false,
                });
            }
        }
        self.was_used = used.to_vec();
    }
}

/// Each entry is visited once; a removed one's slot takes the last entry, which is visited next, so
/// the survivors' order (and so their tiles) follows that.
fn drop_where(entries: &mut Vec<Entry>, mut gone: impl FnMut(&mut Entry) -> bool) {
    let mut k = 0;
    while let Some(e) = entries.get_mut(k) {
        if gone(e) {
            entries.swap_remove(k);
        } else {
            k += 1;
        }
    }
}

/// The light's view and projection, the lookup into the map, the depth scale its casters store by,
/// its origin.
#[derive(Clone, Copy, Debug)]
pub struct SpotView {
    pub view_proj: Mat4,
    pub lookup: Mat4,
    /// One over the far plane: the map holds clip z (not over w) times it.
    pub inv_far: f32,
    pub origin: Vec3,
    /// The light's frustum, to cull casters.
    pub planes: [Vec4; 6],
}

/// `R_SetViewParmsForLight` (0x639cb0: near plane 1, far the light's radius, the outer cone's
/// tangent both ways) and `R_GetSpotShadowLookupMatrix` (0x639df0) for `tile` of four.
pub fn light_view(l: &ModelLightSource, tile: u32) -> SpotView {
    let (radius, cos_outer) = cone(l);
    let origin = Vec3::from(l.origin);
    let beam = -Vec3::from(l.dir).normalize_or(Vec3::NEG_Z);
    // the axis the beam runs least along, the first of equals (0x55fed0)
    let along = beam * beam;
    let mut k = usize::from(along.x > along.y);
    if along[k] > along.z {
        k = 2;
    }
    let tan = (1.0 - cos_outer * cos_outer).sqrt() / cos_outer;
    let far = radius.max(2.0);
    let proj = glam::camera::rh::proj::directx::perspective(2.0 * tan.atan(), 1.0, 1.0, far);
    let view_proj = proj * glam::camera::rh::view::look_to_mat4(origin, beam, Vec3::AXES[k]);
    // clip x onto 0..1, y onto the tile's quarter (top down)
    let y1 = tile as f32 / TILES as f32;
    let y0 = y1 + 1.0 / TILES as f32;
    let t = Mat4::from_cols(
        Vec4::new(0.5, 0.0, 0.0, 0.0),
        Vec4::new(0.0, (y1 - y0) * 0.5, 0.0, 0.0),
        Vec4::new(0.0, 0.0, 1.0, 0.0),
        Vec4::new(0.5, (y1 + y0) * 0.5, 0.0, 1.0),
    );
    SpotView {
        view_proj,
        lookup: t * view_proj,
        inv_far: 1.0 / far,
        origin,
        planes: frustum(view_proj),
    }
}

/// The six planes (inside positive) of a 0..1 depth `view_proj`.
fn frustum(m: Mat4) -> [Vec4; 6] {
    let r = |i| m.row(i);
    let n = |p: Vec4| p / p.truncate().length().max(1e-12);
    [
        n(r(3) + r(0)),
        n(r(3) - r(0)),
        n(r(3) + r(1)),
        n(r(3) - r(1)),
        n(r(2)),
        n(r(3) - r(2)),
    ]
}

/// Whether the box `lo..hi` lies wholly outside one of `planes`.
pub fn culls(planes: &[Vec4; 6], lo: Vec3, hi: Vec3) -> bool {
    planes.iter().any(|p| {
        let far = Vec3::select(p.truncate().cmpge(Vec3::ZERO), hi, lo);
        p.truncate().dot(far) + p.w < 0.0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spot(origin: [f32; 3], beam: [f32; 3], radius: f32) -> ModelLightSource {
        // a 60 degree half angle, inner 0.9
        let (inner, outer) = (0.9f32, 0.5f32);
        let scale = 1.0 / (inner - outer);
        ModelLightSource {
            spot: true,
            can_shadow: true,
            origin,
            inv_radius: 1.0 / radius,
            colour: [1.0; 3],
            dir: beam.map(|c| -c),
            spot_factors: [scale, -scale * outer, 1.0],
            attenuation: Vec::new(),
        }
    }

    #[test]
    fn the_lookup_puts_the_beam_in_tile_zero_and_depth_by_the_far_plane() {
        let l = spot([0.0, 0.0, 200.0], [0.0, 0.0, -1.0], 240.0);
        let v = light_view(&l, 0);
        // straight down the beam, 100 units: the tile's middle
        let s = v.lookup * Vec4::new(0.0, 0.0, 100.0, 1.0);
        let uv = s.truncate().truncate() / s.w;
        assert!(
            (uv.x - 0.5).abs() < 1e-4 && (uv.y - 0.125).abs() < 1e-4,
            "{uv}"
        );
        // its clip z over the far plane: the map's stored scale
        let z = s.z * v.inv_far;
        assert!(z > 0.0 && z < 1.0, "{z}");
        // a point past the cone's edge falls outside the tile
        let s = v.lookup * Vec4::new(150.0, 0.0, 120.0, 1.0);
        let (u, t) = (s.x / s.w, s.y / s.w);
        assert!(
            !(0.0..=1.0).contains(&u) || !(0.0..=0.25).contains(&t),
            "{u} {t}"
        );
        // its axes as 1.7 builds them: up from the axis the beam runs least along, right along x
        let level = spot([0.0; 3], [0.67, 0.37, -0.64], 480.0);
        for (l, at, right, down) in [
            (&l, [50.0, 0.0, 100.0], false, false),
            (&l, [0.0, -50.0, 100.0], true, false),
            (&level, [67.0, 57.0, -64.0], false, false),
            (&level, [76.6, 37.0, -53.9], true, false),
        ] {
            let s = light_view(l, 0).lookup * Vec3::from(at).extend(1.0);
            let off = [s.x / s.w - 0.5, 4.0 * s.y / s.w - 0.5];
            assert_eq!(
                [off[0] > 1e-4, off[1] > 1e-4],
                [right, down],
                "{at:?} {off:?}"
            );
        }
        // the light's frustum keeps the lit floor and drops what is behind
        assert!(!culls(
            &v.planes,
            Vec3::new(-10.0, -10.0, 90.0),
            Vec3::new(10.0, 10.0, 110.0)
        ));
        assert!(culls(
            &v.planes,
            Vec3::new(-10.0, -10.0, 210.0),
            Vec3::new(10.0, 10.0, 230.0)
        ));
    }

    #[test]
    fn a_later_tile_takes_its_quarter() {
        let l = spot([0.0, 0.0, 200.0], [0.0, 0.0, -1.0], 240.0);
        let s = light_view(&l, 2).lookup * Vec4::new(0.0, 0.0, 100.0, 1.0);
        assert!((s.y / s.w - 0.625).abs() < 1e-4, "{}", s.y / s.w);
    }

    #[test]
    fn the_used_spots_ahead_score_first() {
        let s = Settings::default();
        let near = spot([200.0, 0.0, 100.0], [0.0, 0.0, -1.0], 240.0);
        let far = spot([2000.0, 0.0, 100.0], [0.0, 0.0, -1.0], 240.0);
        let (eye, fwd) = (Vec3::ZERO, Vec3::X);
        assert!(score(&near, eye, fwd, &s) > score(&far, eye, fwd, &s));
        let mut unshadowed = near.clone();
        unshadowed.can_shadow = false;
        let lights = vec![
            None,
            Some(far.clone()),
            Some(near.clone()),
            Some(unshadowed),
        ];
        let all = [true; 4];
        assert_eq!(candidates(&lights, &all, eye, fwd, &s), vec![2, 1]);
        // a light no visible surface stores is no candidate
        assert_eq!(
            candidates(&lights, &[true, true, false, true], eye, fwd, &s),
            vec![1]
        );
        let one = Settings { max_lights: 1, ..s };
        assert_eq!(candidates(&lights, &all, eye, fwd, &one), vec![2]);
        let twins = [None, Some(near.clone()), Some(near)];
        assert_eq!(candidates(&twins, &all, eye, fwd, &s), vec![2, 1]);
        // An eighth of its radius down the beam lies 64 ahead of the eye.
        let mut met = spot([64.0, 0.0, 130.0], [0.0, 0.0, -1.0], 240.0);
        met.colour = [1.0, 0.0, 0.0];
        let score = score(&met, Vec3::Z * 100.0, fwd, &s);
        assert!((score - 240.0 * 0.2989).abs() < 1e-3, "{score}");
    }

    #[test]
    fn a_dropped_candidate_fades_out_and_a_new_one_in() {
        let s = Settings {
            max_lights: 2,
            fade_time: 1.0,
            ..Settings::default()
        };
        let used = [false, true, true, true];
        let mut h = History::default();
        // first seen: in at once (not used last frame)
        h.update(&[1], &used, 1000, &s);
        assert_eq!(
            h.entries,
            vec![Entry {
                light: 1,
                fade: 1.0,
                fading_out: false
            }]
        );
        // light 2 replaces it as the candidate: 2 fades in from the frame's
        // step, 1 keeps its fade a frame and then loses it
        h.update(&[2], &used, 1250, &s);
        assert_eq!(h.entries.len(), 2);
        assert_eq!(h.entries[1].light, 2);
        assert!((h.entries[1].fade - 0.25).abs() < 1e-6);
        assert_eq!(h.entries[0].fade, 1.0);
        h.update(&[2], &used, 1500, &s);
        assert!((h.entries[0].fade - 0.75).abs() < 1e-6, "{:?}", h.entries);
        assert!((h.entries[1].fade - 0.5).abs() < 1e-6);
        for t in [2000, 2500, 2900] {
            h.update(&[2], &used, t, &s);
        }
        assert_eq!(
            h.entries.iter().map(|e| e.light).collect::<Vec<_>>(),
            vec![2]
        );
        assert_eq!(h.entries[0].fade, 1.0);
        // its light no longer stored by a visible surface: gone at once
        h.update(&[], &[false, true, false, true], 3000, &s);
        assert!(h.entries.is_empty());
        // and the last one takes its tile
        let three = Settings { max_lights: 3, ..s };
        let mut h = History::default();
        h.update(&[1, 2, 3], &used, 1000, &three);
        h.update(&[2, 3], &[false, false, true, true], 1500, &three);
        assert_eq!(
            h.entries.iter().map(|e| e.light).collect::<Vec<_>>(),
            [3, 2]
        );
        // a load's clock ran ahead of the game's
        let mut h = History::default();
        h.update(&[2], &used, 6000, &s);
        h.update(&[1, 2], &used, 1500, &s);
        let fades: Vec<f32> = h.entries.iter().map(|e| e.fade).collect();
        assert_eq!(fades, [1.0, 1.0], "a clock set back");
    }
}
