//! CoD1 static props under dynamic lights. A placement a scene light
//! reaches leaves the cached colours (0x505260): its `lightingDiffuse`
//! vertices are lit again from the pick with the scene lights in the eight
//! slots, and take the cache back once no light reaches it
//! (cod11-light-grid-and-leaf-lights.md 11). A LOD the frame leaves out waits
//! for the frame that draws it.

use super::*;
use vcod_common::static_light::{self, LitBy, SceneLight, StaticLighting};

/// The placements' LODs that can relight, with what each was last drawn with.
pub(super) struct PropRelight {
    /// The first prop vertex's index in the map's vertex buffer.
    base: u32,
    lods: Vec<Relit>,
}

struct Relit {
    placement: usize,
    lod: u8,
    /// Its lighting origin: LOD 0's box centre, as the bake's.
    centre: glam::Vec3,
    /// Its first vertex among the props'.
    first: u32,
    /// Its vertices as baked.
    verts: Vec<DrawVert>,
    /// Per vertex, the normal it is lit with; `None` for a skin the map
    /// does not light.
    normals: Vec<Option<glam::Vec3>>,
    /// The scene lights it was last lit with; empty while it draws baked.
    near: Vec<SceneLight>,
}

impl PropRelight {
    /// Every LOD of `props` with a `lightingDiffuse` vertex; `base`
    /// is where the props start in the map's vertex buffer.
    pub(super) fn new(props: &props::Props, base: u32) -> Self {
        let mut lods = Vec::new();
        let of = |s: &props::PropSurf| (s.placement, s.lod);
        for run in props.surfs.chunk_by(|a, b| of(a) == of(b)) {
            if !run.iter().any(|s| s.lit) {
                continue;
            }
            let (start, end) = (run[0].verts.start, run[run.len() - 1].verts.end);
            let (lo, hi) = props.bounds[run[0].placement as usize];
            lods.push(Relit {
                placement: run[0].placement as usize,
                lod: run[0].lod,
                centre: (lo + hi) * 0.5,
                first: start as u32,
                verts: props.verts[start..end].to_vec(),
                normals: run
                    .iter()
                    .flat_map(|s| s.verts.clone().map(move |v| (s.lit, v)))
                    .map(|(lit, v)| lit.then(|| props.vert_lit_normal[v].into()))
                    .collect(),
                near: Vec::new(),
            });
        }
        PropRelight { base, lods }
    }

    /// This frame's vertex writes: (first vertex in the map's buffer, the run),
    /// for the LOD of each placement that `drawn` names. One no light reaches
    /// any more takes its baked colours back.
    pub(super) fn frame(
        &mut self,
        lighting: &mut StaticLighting,
        scene: &[SceneLight],
        drawn: impl Fn(usize) -> Option<u8>,
    ) -> Vec<(u32, Vec<DrawVert>)> {
        let mut out = Vec::new();
        for p in &mut self.lods {
            if drawn(p.placement) != Some(p.lod) {
                continue;
            }
            let near: Vec<SceneLight> = scene
                .iter()
                .filter(|l| static_light::reaches(p.centre, l))
                .copied()
                .collect();
            if near == p.near {
                continue;
            }
            let verts = if near.is_empty() {
                p.verts.clone()
            } else {
                let m = lighting.model_lights_near(p.centre, &near);
                p.verts
                    .iter()
                    .zip(&p.normals)
                    .map(|(v, n)| match n {
                        Some(n) => DrawVert {
                            color: lighting.vertex_color(
                                &m,
                                glam::Vec3::from(v.pos),
                                *n,
                                LitBy::Gl,
                            ),
                            ..*v
                        },
                        None => *v,
                    })
                    .collect()
            };
            p.near = near;
            out.push((self.base + p.first, verts));
        }
        out
    }
}

impl Renderer {
    /// Relights the props this frame's scene lights reach (CoD1 only;
    /// `r_dynamiclight` decides which lights models see).
    pub(super) fn relight_props(&mut self) {
        let Some(w) = self.world.as_mut() else {
            return;
        };
        let (Some(relight), Some(lighting)) =
            (w.prop_relight.as_mut(), self.dynamic.lighting.as_mut())
        else {
            return;
        };
        let scene = model_scene_lights(
            &self.level.scene_lights,
            &self.level.entity_scene_lights,
            self.dynamic_light,
        );
        // what `cull_and_gather` drew: without a cull every placement
        let culled = w.culled.as_ref().map(|(_, v)| v);
        let shown = culled.or(w.locked.as_ref()).map(|(_, prop_ok)| prop_ok);
        let writes = relight.frame(lighting, &scene, |p| {
            w.prop_lod[p].filter(|_| shown.is_none_or(|ok| ok[p]))
        });
        for (first, verts) in &writes {
            self.queue.write_buffer(
                &w.vertex_buf,
                u64::from(*first) * std::mem::size_of::<DrawVert>() as u64,
                bytemuck::cast_slice(verts),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_common::static_light::SceneLight;

    #[test]
    fn a_reached_prop_relights_and_then_takes_its_cache_back() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let data = fs.read("maps/mp/mp_carentan.bsp").expect("mp_carentan");
        let bsp = vcod_common::bsp::parse(&data).unwrap();
        let mut lighting = StaticLighting::new(&bsp);
        let props = props::build(&fs, &bsp, &mut lighting, &|_| props::SkinDraw::default());
        let mut relight = PropRelight::new(&props, 1000);
        // a placement whose second LOD relights too
        let i = (relight.lods.windows(2))
            .position(|l| l[0].placement == l[1].placement)
            .expect("a prop with two lit LODs");
        let (centre, first, baked) = {
            let p = &relight.lods[i];
            (p.centre, p.first, p.verts.clone())
        };
        let (placement, second) = (relight.lods[i].placement, relight.lods[i + 1].first);
        let only = |lod: Option<u8>| move |p: usize| lod.filter(|_| p == placement);
        let drawn = only(Some(0));
        let flash = SceneLight {
            origin: centre + glam::Vec3::Z * 16.0,
            color: glam::Vec3::new(1.0, 0.8, 0.5),
            intensity: 200.0,
        };
        // a light far from every prop reaches none
        let far = SceneLight {
            origin: glam::Vec3::splat(1e6),
            ..flash
        };
        assert!(relight.frame(&mut lighting, &[far], drawn).is_empty());
        let hidden = relight.frame(&mut lighting, &[flash], only(None));
        assert!(hidden.is_empty(), "out of the view");
        // the frame that first shows it, with the flash already lit
        let writes = relight.frame(&mut lighting, &[flash], drawn);
        let (at, verts) = writes
            .iter()
            .find(|(at, _)| *at == 1000 + first)
            .expect("the reached prop writes");
        assert_eq!(*at, 1000 + first);
        let m = lighting.model_lights_near(centre, &[flash]);
        assert!(
            m.lights.iter().any(|(l, _)| l.kind == 2),
            "the flash took a slot"
        );
        let p = &relight.lods[i];
        for ((v, b), n) in verts.iter().zip(&baked).zip(&p.normals) {
            match n {
                Some(n) => assert_eq!(
                    v.color,
                    lighting.vertex_color(&m, glam::Vec3::from(b.pos), *n, LitBy::Gl)
                ),
                None => assert_eq!(v.color, b.color),
            }
        }
        assert!(verts.iter().zip(&baked).any(|(v, b)| v.color != b.color));
        assert!(relight.frame(&mut lighting, &[flash], drawn).is_empty());
        let writes = relight.frame(&mut lighting, &[flash], only(Some(1)));
        let at: Vec<u32> = writes.iter().map(|(at, _)| *at).collect();
        assert_eq!(at, [1000 + second], "the next LOD alone");
        // the light goes while the prop is out of the view
        assert!(relight.frame(&mut lighting, &[], only(None)).is_empty());
        let back = relight.frame(&mut lighting, &[], drawn);
        let (_, verts) = back.iter().find(|(at, _)| *at == 1000 + first).unwrap();
        assert!(verts.iter().zip(&baked).all(|(v, b)| v.color == b.color));
    }
}
