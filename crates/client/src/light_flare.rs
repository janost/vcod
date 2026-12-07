//! `r_flares` 2 and 3: a flare per scene dlight (CoDMP.exe 0x4d8fd0), on
//! the flare list the sun's flare rides (`sun_flare.rs`): probed against
//! the depth at the light's pixel, faded by `r_flareFadeIn` and
//! `r_flareFadeOut`, drawn in screen space over the finished scene with
//! `flareShader` (docs/research/cod11-shader-scripts.md 8.6.1). Like the
//! sun's, each probe is an occlusion query read a frame or two late.

use glam::{Vec3, Vec4};

use crate::dlight::{Dlight, MAX_DLIGHTS};
use crate::renderer::gpu_util;
use crate::sun_flare::{Pipelines, Vert, fade, image_group, quad};
use crate::texture_settings::TexSamplers;

/// The renderer's flare queries: the sun's at 0, then one per dlight.
pub const QUERIES: u32 = 1 + MAX_DLIGHTS as u32;

/// Sizes are in 640-wide pixels (0x4d952c: `size * 1/640 * width`).
const VIRTUAL_WIDTH: f32 = 640.0;
/// A new flare's first fade step is 10 ms (0x4d8ca0 backdates it).
const FIRST_STEP_MS: f32 = 10.0;
/// The depth 0x4d9770 gives a flare not added this frame: it fails every
/// pixel, so the flare fades out.
const GONE_DEPTH: f32 = 2.0;

/// `r_flareSize`, and `r_flareFadeIn` and `r_flareFadeOut` in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    pub size: f32,
    pub fade_in_ms: f32,
    pub fade_out_ms: f32,
}

impl Default for Params {
    fn default() -> Self {
        Params::from_cvars(96.0, 0.2, 0.2)
    }
}

impl Params {
    /// The fades in seconds, rounded to whole milliseconds (0x4d8fff..0x4d907a).
    pub fn from_cvars(size: f32, fade_in: f32, fade_out: f32) -> Self {
        Params {
            size,
            fade_in_ms: (fade_in * 1000.0).round(),
            fade_out_ms: (fade_out * 1000.0).round(),
        }
    }
}

/// One flare's state across frames; `id` is its light's queue slot
/// (retail's id 0x400 plus the slot).
#[derive(Clone, Debug, PartialEq)]
struct Flare {
    id: usize,
    intensity: f32,
    last_ms: f32,
    /// Window pixel, bottom-left origin, truncated as `_ftol2` does.
    window: [i32; 2],
    /// Window depth, 0..1 in front of the eye.
    depth: f32,
    color: Vec3,
    /// Flag 1 at `+0x1c`: a window off the screen reads visible.
    off_screen_visible: bool,
    added: bool,
}

/// A depth probe: query slot `id`, one pixel at `window`, passing where
/// the scene's depth is `depth` or more.
#[derive(Clone, Debug, PartialEq)]
pub struct Probe {
    pub id: usize,
    pub window: [i32; 2],
    pub depth: f32,
}

/// A flare quad: window pixels, bottom-left origin, and its vertex colour.
#[derive(Clone, Debug, PartialEq)]
pub struct Draw {
    pub center: [f32; 2],
    pub half: f32,
    pub color: [f32; 4],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameOut {
    pub probes: Vec<Probe>,
    pub draws: Vec<Draw>,
}

/// The dlight flares' logic without the GPU.
#[derive(Clone, Debug)]
pub struct LightFlareSim {
    /// Newest first, as 0x4d8ca0 links a new flare at the head.
    flares: Vec<Flare>,
    /// Per queue slot, the newest measured fraction of its pixel's samples
    /// the light stood in front of. It outlives the slot's flare: a new
    /// flare's probe lands a frame or more after its first step, which
    /// reads the slot's last result.
    pub measured: [f32; MAX_DLIGHTS],
}

impl Default for LightFlareSim {
    fn default() -> Self {
        LightFlareSim {
            flares: Vec::new(),
            measured: [0.0; MAX_DLIGHTS],
        }
    }
}

/// An `_ftol2` result stored as a colour byte (0x4d94e6..0x4d953e): the
/// value truncated, its low byte kept.
fn colour_byte(v: f32) -> f32 {
    f32::from((v as i32) as u8) / 255.0
}

impl LightFlareSim {
    /// One frame: `clips` are the queue's lights' origins in clip space
    /// (w 1 in), with their colours; empty below `r_flares` 2. `id_light`
    /// is the renderer's identityLight.
    pub fn step(
        &mut self,
        p: &Params,
        lights: &[(Vec4, Vec3)],
        (width, height): (f32, f32),
        now_ms: f32,
        id_light: f32,
    ) -> FrameOut {
        for f in &mut self.flares {
            f.added = false;
        }
        // 0x4d8fd0 -> 0x4d8ca0, per light
        for (id, &(clip, color)) in lights.iter().enumerate().take(MAX_DLIGHTS) {
            let ndc = clip.truncate() / clip.w;
            let window = [(ndc.x * 0.5 + 0.5) * width, (ndc.y * 0.5 + 0.5) * height];
            let at = match self.flares.iter().position(|f| f.id == id) {
                Some(i) => i,
                None => {
                    // a new flare must sit strictly inside the clip volume
                    // and its window on the screen
                    let w = clip.w;
                    let inside = clip.x.abs() < w && clip.y.abs() < w && clip.z > 0.0 && clip.z < w;
                    let on_screen = window[0] >= 0.0
                        && window[0] < width
                        && window[1] >= 0.0
                        && window[1] < height;
                    if !inside || !on_screen {
                        continue;
                    }
                    self.flares.insert(
                        0,
                        Flare {
                            id,
                            intensity: 0.0,
                            last_ms: now_ms - FIRST_STEP_MS,
                            window: [0, 0],
                            depth: 0.0,
                            color,
                            off_screen_visible: true,
                            added: true,
                        },
                    );
                    0
                }
            };
            let f = &mut self.flares[at];
            f.window = window.map(|v| v as i32);
            f.depth = ndc.z;
            f.color = color;
            f.off_screen_visible = true;
            f.added = true;
        }
        // 0x4d9770's walk
        let mut out = FrameOut::default();
        let (w, h) = (width as i32, height as i32);
        let half = p.size / VIRTUAL_WIDTH * width;
        let measured = self.measured;
        self.flares.retain_mut(|f| {
            if !f.added {
                if f.intensity <= 0.0 {
                    return false;
                }
                f.off_screen_visible = false;
                f.depth = GONE_DEPTH;
            }
            // 0x4d9310 with a window radius of 0: the light's own pixel
            let [x, y] = f.window;
            let vis = if x < 0 || x >= w || y < 0 || y >= h {
                if f.off_screen_visible { 1.0 } else { 0.0 }
            } else if f.depth > 1.0 {
                0.0
            } else {
                out.probes.push(Probe {
                    id: f.id,
                    window: f.window,
                    depth: f.depth,
                });
                measured[f.id]
            };
            f.intensity = fade(
                f.intensity,
                vis,
                p.fade_in_ms,
                p.fade_out_ms,
                now_ms - f.last_ms,
            );
            f.last_ms = now_ms;
            if f.intensity == 0.0 {
                return false;
            }
            // 0x4d94b0: colour bytes `c * identityLight`, then `rgbGen
            // vertex` scales them by identityLight again
            let rgb = (f.color * id_light)
                .to_array()
                .map(|c| colour_byte(c * 255.0) * id_light);
            out.draws.push(Draw {
                center: f.window.map(|v| v as f32),
                half,
                color: [rgb[0], rgb[1], rgb[2], colour_byte(f.intensity * 255.0)],
            });
            true
        });
        out
    }
}

// ---- GPU side ----

/// One mappable copy of the frame's probe results, the slots they were
/// for and the full sample count of one probe.
struct Readback {
    back: gpu_util::Readback,
    ids: Vec<usize>,
    samples: u64,
}

pub struct LightFlareGpu {
    sim: LightFlareSim,
    pipes: Pipelines,
    scene_samples: u32,
    image: wgpu::BindGroup,
    image_view: wgpu::TextureView,
    /// The probes' quads, then the flares'.
    verts: wgpu::Buffer,
    resolve: wgpu::Buffer,
    readbacks: Vec<Readback>,
    /// This frame's readback slot and the probes' queue slots.
    issued: Option<(usize, Vec<usize>)>,
    draws: u32,
}

impl LightFlareGpu {
    /// `image` is `flareShader`'s (0x4fdb94); the pipelines draw into the
    /// scene's format at its sample count.
    pub fn new(
        device: &wgpu::Device,
        (format, scene_samples): (wgpu::TextureFormat, u32),
        image: &wgpu::TextureView,
        samplers: &TexSamplers,
    ) -> Self {
        let pipes = Pipelines::new(device, (format, scene_samples));
        let image_view = image.clone();
        let image = image_group(device, &pipes.image_layout, &image_view, samplers);
        let verts = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("light flare vertices"),
            size: (2 * MAX_DLIGHTS * 6 * std::mem::size_of::<Vert>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bytes = (MAX_DLIGHTS * 8) as u64;
        let resolve = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("light flare probe resolve"),
            size: bytes,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readbacks = (0..3)
            .map(|_| Readback {
                back: gpu_util::Readback::new(device, "light flare probe readback", bytes),
                ids: Vec::new(),
                samples: 1,
            })
            .collect();
        LightFlareGpu {
            sim: LightFlareSim::default(),
            pipes,
            scene_samples,
            image,
            image_view,
            verts,
            resolve,
            readbacks,
            issued: None,
            draws: 0,
        }
    }

    /// Before the scene pass: collects finished probes, steps the flares
    /// and writes this frame's quads. `lights` is the frame's dlight queue,
    /// empty below `r_flares` 2.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view_proj: glam::Mat4,
        now_ms: f32,
        (width, height): (f32, f32),
        id_light: f32,
        params: &Params,
        lights: &[Dlight],
    ) {
        let _ = device.poll(wgpu::PollType::Poll);
        for rb in &mut self.readbacks {
            let passed = rb.back.take(|view| {
                view.map(|v| {
                    v.as_chunks::<8>()
                        .0
                        .iter()
                        .map(|c| u64::from_le_bytes(*c))
                        .collect::<Vec<_>>()
                })
            });
            if let Some(Some(passed)) = passed {
                for (&id, &n) in rb.ids.iter().zip(&passed) {
                    self.sim.measured[id] = (n as f32 / rb.samples as f32).min(1.0);
                }
            }
        }
        let lights: Vec<(Vec4, Vec3)> = lights
            .iter()
            .map(|l| (view_proj * l.origin.extend(1.0), l.color))
            .collect();
        let out = self
            .sim
            .step(params, &lights, (width, height), now_ms, id_light);
        let slot = self.readbacks.iter().position(|rb| rb.back.is_free());
        self.issued = None;
        let mut quads = Vec::with_capacity(out.probes.len() + out.draws.len());
        if let Some(slot) = slot.filter(|_| !out.probes.is_empty()) {
            for pr in &out.probes {
                let [x, y] = pr.window.map(|v| v as f32);
                quads.push(quad(
                    [x, y, x + 1.0, y + 1.0],
                    pr.depth,
                    [0.0; 4],
                    width,
                    height,
                ));
            }
            self.issued = Some((slot, out.probes.iter().map(|p| p.id).collect()));
        }
        self.draws = out.draws.len() as u32;
        for d in &out.draws {
            let [cx, cy] = d.center;
            quads.push(quad(
                [cx - d.half, cy - d.half, cx + d.half, cy + d.half],
                0.0,
                d.color,
                width,
                height,
            ));
        }
        if !quads.is_empty() {
            queue.write_buffer(&self.verts, 0, bytemuck::cast_slice(&quads));
        }
    }

    /// `r_textureMode` changed: a mipmapped image samples through its new
    /// sampler.
    pub fn set_samplers(&mut self, device: &wgpu::Device, samplers: &TexSamplers) {
        self.image = image_group(device, &self.pipes.image_layout, &self.image_view, samplers);
    }

    /// Probes run this frame: the scene pass needs the flare queries.
    pub fn probes(&self) -> bool {
        self.issued.is_some()
    }

    /// Inside the scene pass, after the sun's flare: each probe in its
    /// query (1 on), then the flare quads.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        let probes = self.issued.as_ref().map_or(0, |(_, ids)| ids.len() as u32);
        if probes == 0 && self.draws == 0 {
            return;
        }
        pass.set_vertex_buffer(0, self.verts.slice(..));
        if probes > 0 {
            pass.set_pipeline(&self.pipes.probe);
            for i in 0..probes {
                pass.begin_occlusion_query(1 + i);
                pass.draw(i * 6..i * 6 + 6, 0..1);
                pass.end_occlusion_query();
            }
        }
        if self.draws > 0 {
            pass.set_pipeline(&self.pipes.flare);
            pass.set_bind_group(0, &self.image, &[]);
            pass.draw(probes * 6..(probes + self.draws) * 6, 0..1);
        }
    }

    /// After the scene pass: copies the probes' counts out of `queries`.
    pub fn resolve(&mut self, encoder: &mut wgpu::CommandEncoder, queries: &wgpu::QuerySet) {
        let Some((slot, ids)) = &self.issued else {
            return;
        };
        let n = ids.len() as u32;
        let rb = &mut self.readbacks[*slot];
        rb.ids = ids.clone();
        // a one-pixel window: every sample of it
        rb.samples = u64::from(self.scene_samples);
        encoder.resolve_query_set(queries, 1..1 + n, &self.resolve, 0);
        encoder.copy_buffer_to_buffer(&self.resolve, 0, &rb.back.buf, 0, u64::from(n) * 8);
    }

    /// After the submit: maps this frame's copy.
    pub fn after_submit(&mut self) {
        let Some((slot, _)) = self.issued.take() else {
            return;
        };
        self.readbacks[slot].back.map();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (f32, f32) = (640.0, 480.0);

    /// A light at the screen's centre pixel, depth 0.5.
    fn centre() -> Vec4 {
        Vec4::new(0.001, 0.001, 0.5, 1.0)
    }

    fn step(sim: &mut LightFlareSim, lights: &[(Vec4, Vec3)], t: f32) -> FrameOut {
        sim.step(&Params::default(), lights, SIZE, t, 0.5)
    }

    #[test]
    fn a_visible_light_fades_in_over_r_flare_fade_in() {
        let mut sim = LightFlareSim::default();
        let lights = [(centre(), Vec3::new(1.0, 0.5, 0.25))];
        let out = step(&mut sim, &lights, 1000.0);
        assert_eq!(
            out.probes,
            [Probe {
                id: 0,
                window: [320, 240],
                depth: 0.5
            }]
        );
        // nothing measured yet: the new flare's first step reads 0
        assert!(out.draws.is_empty() && sim.flares.is_empty());
        let out = step(&mut sim, &lights, 1100.0);
        assert!(
            out.draws.is_empty(),
            "unmeasured, it is made again and dropped"
        );
        sim.measured[0] = 1.0;
        step(&mut sim, &lights, 1200.0);
        let out = step(&mut sim, &lights, 1300.0);
        // 10 ms then 100 ms of a 200 ms fade
        let d = &out.draws[0];
        assert_eq!(d.color[3], colour_byte(0.55 * 255.0));
        // r_flareSize 96 is the half size in 640-wide pixels
        assert_eq!(d.center, [320.0, 240.0]);
        assert!((d.half - 96.0).abs() < 1e-4, "{}", d.half);
        // bytes of c * 0.5, then * 0.5 again
        assert_eq!(d.color[0], colour_byte(127.5) * 0.5);
        assert_eq!(d.color[2], colour_byte(31.875) * 0.5);
    }

    #[test]
    fn an_occluded_or_dropped_light_fades_out_and_goes() {
        let mut sim = LightFlareSim::default();
        let lights = [(centre(), Vec3::ONE)];
        step(&mut sim, &lights, 0.0);
        sim.measured[0] = 1.0;
        step(&mut sim, &lights, 0.0);
        step(&mut sim, &lights, 400.0);
        assert_eq!(sim.flares[0].intensity, 1.0);
        // the light leaves the queue: no probe, half the fade out
        let out = step(&mut sim, &[], 500.0);
        assert!(out.probes.is_empty());
        assert_eq!(out.draws[0].color[3], colour_byte(0.5 * 255.0));
        let out = step(&mut sim, &[], 700.0);
        assert!(out.draws.is_empty() && sim.flares.is_empty());
    }

    #[test]
    fn a_new_flare_needs_the_clip_volume_and_the_screen() {
        let mut sim = LightFlareSim::default();
        let behind = Vec4::new(0.0, 0.0, 0.5, -1.0);
        let off = Vec4::new(1.5, 0.0, 0.5, 1.0);
        let out = step(&mut sim, &[(behind, Vec3::ONE), (off, Vec3::ONE)], 0.0);
        assert!(out.probes.is_empty() && sim.flares.is_empty());
        // an old flare whose window slides off the screen reads visible
        sim.measured[0] = 1.0;
        step(&mut sim, &[(centre(), Vec3::ONE)], 0.0);
        let out = step(&mut sim, &[(off, Vec3::ONE)], 100.0);
        assert!(out.probes.is_empty());
        assert_eq!(out.draws[0].color[3], colour_byte(0.55 * 255.0));
    }

    #[test]
    fn colour_bytes_wrap_as_ftol_stores_them() {
        assert_eq!(colour_byte(255.0), 1.0);
        assert_eq!(colour_byte(382.0), 126.0 / 255.0);
    }
}
