//! The sun flare and the blind and glare screen washes of a `.sun` file
//! (docs/research/cod11-shader-scripts.md section 8, CoD2's in cod2-materials.md
//! 9.16). CoD1 measures the flare by reading the depth buffer (0x4d9310); vcod uses
//! the newest finished occlusion query, a frame or two old as CoD2's own, and the
//! fades absorb the lag.

use crate::renderer::gpu_util;
use vcod_common::fguard;
use vcod_common::game::Game;
use vcod_common::material::{Clamp, TexFilter};

use bytemuck::Zeroable;
use vcod_common::sun::{SunFade, SunFile};

use crate::renderer::{DEPTH_FORMAT, Frame, SCENE_FORMAT};
use crate::texture_settings::TexSamplers;

/// Window sizes are in 640-wide virtual pixels (0x568fe4 is 1/640).
const VIRTUAL_WIDTH: f32 = 640.0;
const VIRTUAL_HEIGHT: f32 = 480.0;
/// The depth window is at most 65 pixels across (0x4d9310).
const MAX_WINDOW: i32 = 65;
/// CoD2's window, pixels at any size.
const COD2_WINDOW: i32 = 16;
/// A new flare's first fade step is 10 ms (0x4d8ca0 backdates it).
const FIRST_STEP_MS: f32 = 10.0;

/// Whose rules draw the sun.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Rules {
    #[default]
    Cod1,
    /// CoD2's, which CoD4 keeps (cod2-materials.md 9.16, cod4-world.md 14).
    Cod2 {
        /// The depth the query tests at.
        probe_depth: f32,
        /// CoD4's flare: its shader drops w, so it shrinks and nears the screen's
        /// centre by the cosine of its angle, and a wide window widens it.
        cod4_flare: bool,
    },
}

impl Rules {
    pub fn of(game: Game) -> Self {
        match game {
            Game::Cod1 => Rules::Cod1,
            Game::Cod2 => Rules::Cod2 {
                probe_depth: 0.999,
                cod4_flare: false,
            },
            Game::Cod4 => Rules::Cod2 {
                probe_depth: 0.9995,
                cod4_flare: true,
            },
        }
    }
}

/// How far `dot` (view forward against the sun) sits in an angle band: 0 at
/// `cos_min`, 1 at `cos_max`, linear in the cosine (0x4e81e0, 0x4e8270).
pub fn band(dot: f32, cos_min: f32, cos_max: f32) -> f32 {
    if dot <= cos_min {
        0.0
    } else if dot >= cos_max {
        1.0
    } else {
        (dot - cos_min) / (cos_max - cos_min)
    }
}

/// 0x4d2d90: steps `cur` toward `target` at 1/`in_ms` per ms rising and
/// 1/`out_ms` falling; a time of 0 jumps.
pub fn fade(cur: f32, target: f32, in_ms: f32, out_ms: f32, dt_ms: f32) -> f32 {
    if target > cur {
        if in_ms > 0.0 {
            return (cur + dt_ms / in_ms).min(target);
        }
    } else if target < cur && out_ms > 0.0 {
        return (cur - dt_ms / out_ms).max(target);
    }
    target
}

/// A pixel rectangle, bottom-left origin like GL window coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameOut {
    /// The window to measure and its full side in pixels: the visible fraction
    /// divides by the side squared even where the screen clips the window.
    pub query: Option<(Rect, i32)>,
    pub flare: Option<FlareDraw>,
    /// The blind's darkening and the glare's lightening, 0..max.
    pub darken: f32,
    pub lighten: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FlareDraw {
    /// Window pixels, bottom-left origin.
    pub center: [f32; 2],
    pub half: [f32; 2],
    /// The flare's colour (its rgb all `max_alpha * band`) and faded
    /// visibility, the vertex colour's alpha.
    pub color: f32,
    pub intensity: f32,
}

/// One flare's state across frames (retail's flare list holds one per
/// light and view; the sun's has id -1).
#[derive(Clone, Debug, PartialEq)]
struct Flare {
    intensity: f32,
    last_ms: f32,
    /// Window centre, pixels, as last added.
    center: [f32; 2],
    half: [f32; 2],
    color: f32,
}

/// The flare's logic without the GPU.
#[derive(Clone, Debug, Default)]
pub struct FlareSim {
    rules: Rules,
    flare: Option<Flare>,
    blind: f32,
    glare: f32,
    wash_ms: Option<f32>,
}

/// One frame's view of the sun.
pub struct FrameIn {
    pub now_ms: f32,
    /// View forward against the sprite's sun direction (0x16c57d0).
    pub dot: f32,
    /// The flare direction projected to window pixels (bottom-left
    /// origin), `None` behind the eye.
    pub window: Option<[f32; 2]>,
    pub width: f32,
    pub height: f32,
    /// The newest measured fraction of the window showing sky.
    pub measured: f32,
    /// The sky drew and `r_drawSun` is on, so 0x4e83f0 ran this frame.
    pub sun: bool,
}

impl FlareSim {
    pub fn step(&mut self, p: &SunFile, f: &FrameIn) -> FrameOut {
        if let Rules::Cod2 { cod4_flare, .. } = self.rules {
            return self.step_cod2(p, f, cod4_flare);
        }
        let mut out = FrameOut::default();
        let scale = f.width / VIRTUAL_WIDTH;
        // A .sun file's size is unchecked: held where the window math
        // cannot overflow (the window is capped at MAX_WINDOW anyway).
        let radius = fguard::clamp((p.sprite_size * scale).round(), -1e6, 1e6) as i32;
        // 0x4e81e0 adds the flare inside the band
        let added = f
            .window
            .filter(|_| f.sun && f.dot > p.flare_fade.cos_min)
            .and_then(|c| {
                let frac = band(f.dot, p.flare_fade.cos_min, p.flare_fade.cos_max);
                let r = radius as f32;
                let fresh = self.flare.is_none();
                // 0x4d8ca0 drops a new flare whose window is all off screen
                if fresh
                    && (c[0] + r < 0.0
                        || c[0] - r >= f.width
                        || c[1] + r < 0.0
                        || c[1] - r >= f.height)
                {
                    return None;
                }
                let fl = self.flare.get_or_insert(Flare {
                    intensity: 0.0,
                    last_ms: f.now_ms - FIRST_STEP_MS,
                    center: c,
                    half: [0.0; 2],
                    color: 0.0,
                });
                fl.center = c;
                fl.half = [(p.flare_min_size * 0.5 + frac * p.flare_max_size * 0.5) * scale; 2];
                fl.color = p.flare_fade.max * frac;
                Some(())
            });
        // 0x4d9310: a window off the screen reads 1 while the flare is added, 0
        // once it fades out; a fading flare's depth of 2 fails every pixel
        let mut sun_vis = 0.0;
        if let Some(fl) = &mut self.flare {
            let n = (radius * 2 + 1).clamp(1, MAX_WINDOW);
            let (cx, cy) = (fl.center[0].round() as i32, fl.center[1].round() as i32);
            let off = cx + radius < 0
                || cx - radius >= f.width as i32
                || cy + radius < 0
                || cy - radius >= f.height as i32;
            let vis = if off {
                if added.is_some() { 1.0 } else { 0.0 }
            } else if added.is_some() {
                let rect = Rect {
                    x: cx - n / 2,
                    y: cy - n / 2,
                    w: n,
                    h: n,
                };
                out.query = Some((rect, n));
                f.measured
            } else {
                0.0
            };
            sun_vis = vis;
            fl.intensity = fade(
                fl.intensity,
                vis,
                p.flare_fade.fade_in_ms,
                p.flare_fade.fade_out_ms,
                f.now_ms - fl.last_ms,
            );
            fl.last_ms = f.now_ms;
            if fl.intensity == 0.0 {
                self.flare = None;
            } else {
                out.flare = Some(FlareDraw {
                    center: fl.center,
                    half: fl.half,
                    color: fl.color,
                    intensity: fl.intensity,
                });
            }
        }
        // 0x4e8270, every frame
        let dt = self.wash_step(f.now_ms);
        self.washes(p, f.dot, sun_vis, dt, &mut out);
        out
    }

    /// `RB_DrawSun`'s query (0xdf038) and `RB_DrawSunPostEffects` (0xdeb08). Outside its band the
    /// flare rests as it was, and a sun off the screen reads as covered.
    fn step_cod2(&mut self, p: &SunFile, f: &FrameIn, cod4_flare: bool) -> FrameOut {
        let mut out = FrameOut::default();
        let dt = self.wash_step(f.now_ms);
        if !f.sun {
            return out;
        }
        let r = COD2_WINDOW as f32 * 0.5;
        let seen = |c: f32, size: f32| c + r > 0.0 && c - r < size;
        out.query = (f.window)
            .filter(|c| seen(c[0], f.width) && seen(c[1], f.height))
            .map(|c| {
                let rect = Rect {
                    x: (c[0] - r).round() as i32,
                    y: (c[1] - r).round() as i32,
                    w: COD2_WINDOW,
                    h: COD2_WINDOW,
                };
                (rect, COD2_WINDOW)
            });
        let vis = out.query.map_or(0.0, |_| f.measured);
        if let Some(c) = f.window.filter(|_| f.dot > p.flare_fade.cos_min) {
            let frac = band(f.dot, p.flare_fade.cos_min, p.flare_fade.cos_max);
            let cur = self.flare.as_ref().map_or(0.0, |fl| fl.intensity);
            let y = f.height / VIRTUAL_HEIGHT;
            // retail stretches CoD2's flare too, but vcod widens that view instead
            let (w, x) = if cod4_flare {
                (f.dot, f.width / VIRTUAL_WIDTH)
            } else {
                (1.0, y)
            };
            let half = (p.flare_min_size + frac * p.flare_max_size) * 0.25 * w;
            let fl = Flare {
                intensity: fade(
                    cur,
                    vis,
                    p.flare_fade.fade_in_ms,
                    p.flare_fade.fade_out_ms,
                    dt,
                ),
                last_ms: f.now_ms,
                center: [(c[0], f.width), (c[1], f.height)]
                    .map(|(at, size)| (at - size * 0.5) * w + size * 0.5),
                half: [half * x, half * y],
                color: p.flare_fade.max * frac,
            };
            out.flare = (fl.intensity > 0.0).then_some(FlareDraw {
                center: fl.center,
                half: fl.half,
                color: fl.color,
                intensity: fl.intensity,
            });
            self.flare = Some(fl);
        }
        self.washes(p, f.dot, vis, dt, &mut out);
        // the quad's colour is bytes, cut and not rounded
        for v in [&mut out.darken, &mut out.lighten] {
            *v = (*v * 255.0).floor() / 255.0;
        }
        out
    }

    /// The time the washes step this frame.
    fn wash_step(&mut self, now_ms: f32) -> f32 {
        self.wash_ms
            .replace(now_ms)
            .map_or(FIRST_STEP_MS, |t| now_ms - t)
    }

    fn washes(&mut self, p: &SunFile, dot: f32, sun_vis: f32, dt: f32, out: &mut FrameOut) {
        let wash = |cur: &mut f32, w: &SunFade| {
            if w.max <= 0.0 {
                return 0.0;
            }
            let target = band(dot, w.cos_min, w.cos_max) * sun_vis;
            *cur = fade(*cur, target, w.fade_in_ms, w.fade_out_ms, dt);
            *cur * w.max
        };
        out.darken = wash(&mut self.blind, &p.blind);
        out.lighten = wash(&mut self.glare, &p.glare);
    }
}

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct Vert {
    pos: [f32; 3],
    uv: [f32; 2],
    color: [f32; 4],
}

/// Six vertices per quad: the depth probe, the wash, the flare.
const QUADS: usize = 3;

/// One mappable copy of the query result and the probe's full sample
/// count it is read against.
struct Readback {
    back: gpu_util::Readback,
    samples: u64,
}

/// The flare list's pipelines, the sun's and the dlights' (`light_flare`).
pub(crate) struct Pipelines {
    /// Writes nothing; its samples pass where the quad's depth is at or
    /// before the scene's (0x4d9310 counts `flare <= depth`).
    pub(crate) probe: wgpu::RenderPipeline,
    pub(crate) wash: wgpu::RenderPipeline,
    pub(crate) flare: wgpu::RenderPipeline,
    pub(crate) image_layout: wgpu::BindGroupLayout,
}

impl Pipelines {
    /// The probe into the scene's format at its sample count; the wash and the flare too, or
    /// `after_post` into the 2D's pass.
    pub(crate) fn new(
        device: &wgpu::Device,
        (format, scene_samples): (wgpu::TextureFormat, u32),
        after_post: bool,
    ) -> Self {
        let module = device.create_shader_module(wgpu::include_wgsl!("sun_flare.wgsl"));
        let tex_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sun flare layout"),
            entries: &[
                gpu_util::texture_2d(0),
                gpu_util::filtering_sampler(1),
                gpu_util::filtering_sampler(2),
            ],
        });
        let textured = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sun flare pipeline layout"),
            bind_group_layouts: &[Some(&tex_layout)],
            immediate_size: 0,
        });
        let plain = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sun probe pipeline layout"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        // no depth test: the 2D's pass, which has no depth and one sample
        let pipeline = |label, layout, fs, blend, write_mask, depth: Option<_>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<Vert>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![
                            0 => Float32x3, 1 => Float32x2, 2 => Float32x4
                        ],
                    })],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: depth.map_or(SCENE_FORMAT, |_| format),
                        blend,
                        write_mask,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: depth.map(|compare| wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(compare),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: depth.map_or(1, |_| scene_samples),
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                multiview_mask: None,
                cache: None,
            })
        };
        let blend = |src, dst| {
            let c = wgpu::BlendComponent {
                src_factor: src,
                dst_factor: dst,
                operation: wgpu::BlendOperation::Add,
            };
            Some(wgpu::BlendState { color: c, alpha: c })
        };
        // the sun's probe sits at the cleared far depth: it passes on sky
        let probe = pipeline(
            "sun probe pipeline",
            &plain,
            "fs_wash",
            None,
            wgpu::ColorWrites::empty(),
            Some(wgpu::CompareFunction::LessEqual),
        );
        let over = (!after_post).then_some(wgpu::CompareFunction::Always);
        // state 0x10062: GL_ONE, GL_ONE_MINUS_SRC_ALPHA, no depth test
        let wash = pipeline(
            "sun wash pipeline",
            &plain,
            "fs_wash",
            blend(wgpu::BlendFactor::One, wgpu::BlendFactor::OneMinusSrcAlpha),
            wgpu::ColorWrites::ALL,
            over,
        );
        // the stock flare blocks and `flareShader`: `blendFunc gl_src_alpha gl_one`; CoD2's
        // materials say One One, and their images have no alpha
        let flare = pipeline(
            "sun flare pipeline",
            &textured,
            "fs_flare",
            blend(wgpu::BlendFactor::SrcAlpha, wgpu::BlendFactor::One),
            wgpu::ColorWrites::ALL,
            over,
        );
        Pipelines {
            probe,
            wash,
            flare,
            image_layout: tex_layout,
        }
    }
}

pub struct SunFlareGpu {
    file: SunFile,
    /// Retail aims the flare along the lump-30 sun light (0x4d9250 reads
    /// `world+0x114`'s direction) and gates it on the sprite direction.
    flare_dir: glam::Vec3,
    view_dir: glam::Vec3,
    sim: FlareSim,
    measured: f32,
    pipes: Pipelines,
    /// The scene's sample count, each probe pixel's share of the query.
    scene_samples: u32,
    image: wgpu::BindGroup,
    image_view: wgpu::TextureView,
    verts: wgpu::Buffer,
    resolve: wgpu::Buffer,
    readbacks: Vec<Readback>,
    /// This frame's readback slot and the probe's full sample count.
    issued: Option<(usize, u64)>,
    draw_wash: bool,
    draw_flare: bool,
}

impl SunFlareGpu {
    /// The pipelines draw into the scene's format at its sample count.
    pub fn new(
        device: &wgpu::Device,
        (format, scene_samples): (wgpu::TextureFormat, u32),
        file: SunFile,
        rules: Rules,
        flare_dir: glam::Vec3,
        view_dir: glam::Vec3,
        image: &wgpu::TextureView,
        samplers: &TexSamplers,
    ) -> Self {
        let after_post = rules != Rules::Cod1;
        let pipes = Pipelines::new(device, (format, scene_samples), after_post);
        let image_view = image.clone();
        let image = image_group(device, &pipes.image_layout, &image_view, samplers);
        let verts = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sun flare vertices"),
            size: (QUADS * 6 * std::mem::size_of::<Vert>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let resolve = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sun probe resolve"),
            size: 8,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readbacks = (0..3)
            .map(|_| Readback {
                back: gpu_util::Readback::new(device, "sun probe readback", 8),
                samples: 1,
            })
            .collect();
        SunFlareGpu {
            file,
            flare_dir: flare_dir.normalize_or_zero(),
            view_dir: view_dir.normalize_or_zero(),
            sim: FlareSim {
                rules,
                ..FlareSim::default()
            },
            measured: 0.0,
            pipes,
            scene_samples,
            image,
            image_view,
            verts,
            resolve,
            readbacks,
            issued: None,
            draw_wash: false,
            draw_flare: false,
        }
    }

    /// Before the scene pass: collects finished probes, steps the flare and
    /// writes this frame's quads. `id_light` is the renderer's identityLight.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &Frame,
        (width, height): (f32, f32),
        id_light: f32,
        sun: bool,
    ) {
        let _ = device.poll(wgpu::PollType::Poll);
        for rb in &mut self.readbacks {
            let passed = rb
                .back
                .take(|view| view.map(|v| u64::from_le_bytes(v[..8].try_into().expect("8 bytes"))));
            if let Some(Some(passed)) = passed {
                self.measured = (passed as f32 / rb.samples as f32).min(1.0);
            }
        }
        // the flare direction is a point at infinity (w 0, 0x4d8ca0)
        let clip = frame.view_proj * self.flare_dir.extend(0.0);
        let window = (clip.w > 0.0).then(|| {
            [
                (clip.x / clip.w * 0.5 + 0.5) * width,
                (clip.y / clip.w * 0.5 + 0.5) * height,
            ]
        });
        let out = self.sim.step(
            &self.file,
            &FrameIn {
                now_ms: frame.time as f32 * 1000.0,
                dot: frame.fwd.dot(self.view_dir),
                window,
                width,
                height,
                measured: self.measured,
                sun,
            },
        );
        if self.after_post() && out.query.is_none() {
            // CoD2 asks every frame, and off the screen no pixel passes
            self.measured = 0.0;
        }
        let slot = self.readbacks.iter().position(|rb| rb.back.is_free());
        self.issued = None;
        let mut quads = [[Vert::zeroed(); 6]; QUADS];
        if let (Some((rect, n)), Some(slot)) = (out.query, slot) {
            let samples = (n * n) as u64 * u64::from(self.scene_samples);
            self.issued = Some((slot, samples));
            let (x0, y0) = (rect.x as f32, rect.y as f32);
            let (x1, y1) = (x0 + rect.w as f32, y0 + rect.h as f32);
            let z = match self.sim.rules {
                Rules::Cod1 => 1.0,
                Rules::Cod2 { probe_depth, .. } => probe_depth,
            };
            quads[0] = quad([x0, y0, x1, y1], z, [0.0; 4], width, height);
        }
        self.draw_wash = out.darken != 0.0 || out.lighten != 0.0;
        if self.draw_wash {
            let c = [out.lighten, out.lighten, out.lighten, out.darken];
            quads[1] = quad([0.0, 0.0, width, height], 0.0, c, width, height);
        }
        self.draw_flare = out.flare.is_some();
        if let Some(fl) = &out.flare {
            // vertex rgb is identityLight * colour; `rgbGen vertex` takes
            // identityLight off it again (0x4d94b0, cod11-gamma.md 5)
            let rgb = fl.color * id_light * id_light;
            let ([cx, cy], [hx, hy]) = (fl.center, fl.half);
            quads[2] = quad(
                [cx - hx, cy - hy, cx + hx, cy + hy],
                0.0,
                [rgb, rgb, rgb, fl.intensity],
                width,
                height,
            );
            if self.after_post() {
                // `RB_TessSunBillboard`: s runs down the screen and t to the left
                for v in &mut quads[2] {
                    v.uv = [1.0 - v.uv[1], 1.0 - v.uv[0]];
                }
            }
        }
        queue.write_buffer(&self.verts, 0, bytemuck::cast_slice(&quads));
    }

    /// `r_textureMode` changed: a mipmapped flare samples through its new
    /// sampler.
    pub fn set_samplers(&mut self, device: &wgpu::Device, samplers: &TexSamplers) {
        self.image = image_group(device, &self.pipes.image_layout, &self.image_view, samplers);
    }

    /// The flare's direction, a point at infinity.
    pub fn dir(&self) -> glam::Vec3 {
        self.flare_dir
    }

    /// A probe runs this frame: the scene pass needs the flare queries.
    pub fn probes(&self) -> bool {
        self.issued.is_some()
    }

    /// [`Self::draw`] goes over the glow, into the 2D's pass, as CoD2's does.
    pub fn after_post(&self) -> bool {
        self.sim.rules != Rules::Cod1
    }

    /// The probe (query 0 of the renderer's flare queries), after every 3D draw.
    pub fn probe(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.issued.is_none() {
            return;
        }
        pass.set_vertex_buffer(0, self.verts.slice(..));
        pass.set_pipeline(&self.pipes.probe);
        pass.begin_occlusion_query(0);
        pass.draw(0..6, 0..1);
        pass.end_occlusion_query();
    }

    /// The wash, then the flare (0x4d9770); CoD2's flare comes first.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_vertex_buffer(0, self.verts.slice(..));
        let wash = |pass: &mut wgpu::RenderPass<'_>| {
            pass.set_pipeline(&self.pipes.wash);
            pass.draw(6..12, 0..1);
        };
        if self.draw_wash && !self.after_post() {
            wash(pass);
        }
        if self.draw_flare {
            pass.set_pipeline(&self.pipes.flare);
            pass.set_bind_group(0, &self.image, &[]);
            pass.draw(12..18, 0..1);
        }
        if self.draw_wash && self.after_post() {
            wash(pass);
        }
    }

    /// After the scene pass: copies the probe's count out of `queries`.
    pub fn resolve(&mut self, encoder: &mut wgpu::CommandEncoder, queries: &wgpu::QuerySet) {
        let Some((slot, samples)) = self.issued else {
            return;
        };
        let rb = &mut self.readbacks[slot];
        rb.samples = samples;
        encoder.resolve_query_set(queries, 0..1, &self.resolve, 0);
        encoder.copy_buffer_to_buffer(&self.resolve, 0, &rb.back.buf, 0, 8);
    }

    /// After the submit: maps this frame's copy.
    pub fn after_submit(&mut self) {
        let Some((slot, _)) = self.issued.take() else {
            return;
        };
        self.readbacks[slot].back.map();
    }
}

/// The flare image with `r_textureMode`'s clamp sampler and the `GL_LINEAR`
/// one; the shader picks by the level count, as retail by image flag 1
/// (0x4ec07e).
pub(crate) fn image_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
    samplers: &TexSamplers,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("sun flare image"),
        layout,
        entries: &gpu_util::entries([
            wgpu::BindingResource::TextureView(view),
            wgpu::BindingResource::Sampler(
                samplers.get(TexSamplers::row(TexFilter::Common), Clamp::BOTH),
            ),
            wgpu::BindingResource::Sampler(samplers.get(TexSamplers::UNMIPPED, Clamp::BOTH)),
        ]),
    })
}

/// Two triangles over a window-pixel rectangle `[x0, y0, x1, y1]` (bottom-left
/// origin) at NDC depth `z`, t = 0 at the bottom (0x4d94b0).
pub(crate) fn quad(r: [f32; 4], z: f32, color: [f32; 4], width: f32, height: f32) -> [Vert; 6] {
    let v = |x: f32, y: f32, s: f32, t: f32| Vert {
        pos: [x / width * 2.0 - 1.0, y / height * 2.0 - 1.0, z],
        uv: [s, t],
        color,
    };
    let [x0, y0, x1, y1] = r;
    let (a, b, c, d) = (
        v(x0, y0, 0.0, 0.0),
        v(x0, y1, 0.0, 1.0),
        v(x1, y1, 1.0, 1.0),
        v(x1, y0, 1.0, 0.0),
    );
    [a, b, c, a, c, d]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn harbor() -> SunFile {
        // scripts/mp_harbor.sun
        let sf = SunFile::parse(
            "r_sunsprite_shader \"0\"\nr_sunsprite_size \"16\"\n\
             r_sunflare_shader \"gfx/sun/global_flare\"\nr_sunflare_min_size \"12\"\n\
             r_sunflare_min_angle \"90\"\nr_sunflare_max_size \"600\"\n\
             r_sunflare_max_angle \"2\"\nr_sunflare_max_alpha \".50\"\n\
             r_sunflare_fadein \"1\"\nr_sunflare_fadeout \"1\"\n\
             r_sunblind_min_angle \"30\"\nr_sunblind_max_angle \"5\"\n\
             r_sunblind_max_darken \".3\"\nr_sunblind_fadein \".5\"\n\
             r_sunblind_fadeout \"3\"\nr_sunglare_min_angle \"30\"\n\
             r_sunglare_max_angle \"5\"\nr_sunglare_max_lighten \".1\"\n\
             r_sunglare_fadein \".5\"\nr_sunglare_fadeout \"3\"\n",
            "x",
        );
        sf.expect("mp_harbor.sun sets every cvar")
    }

    fn cod2() -> FlareSim {
        FlareSim {
            rules: Rules::of(Game::Cod2),
            ..FlareSim::default()
        }
    }

    fn frame(now_ms: f32, dot: f32, window: Option<[f32; 2]>, measured: f32) -> FrameIn {
        FrameIn {
            now_ms,
            dot,
            window,
            width: 1280.0,
            height: 960.0,
            measured,
            sun: true,
        }
    }

    #[test]
    fn no_sky_drawn_adds_no_flare_and_the_washes_fade() {
        let p = harbor();
        let mut sim = FlareSim::default();
        let c = [640.0, 480.0];
        sim.step(&p, &frame(0.0, 1.0, Some(c), 1.0));
        sim.step(&p, &frame(1000.0, 1.0, Some(c), 1.0));
        // the sky stage did not run (no sky surface, or r_drawSun 0)
        let out = sim.step(
            &p,
            &FrameIn {
                sun: false,
                ..frame(1250.0, 1.0, Some(c), 1.0)
            },
        );
        assert_eq!(out.query, None);
        assert_eq!(out.flare.expect("fading").intensity, 0.75);
        assert!(sim.glare < 1.0 && sim.blind < 1.0);
        // CoD2's r_drawSun 0 draws nothing at once
        let mut sim = cod2();
        sim.step(&p, &frame(1000.0, 1.0, Some(c), 1.0));
        sim.step(&p, &frame(2000.0, 1.0, Some(c), 1.0));
        let off = FrameIn {
            sun: false,
            ..frame(2250.0, 1.0, Some(c), 1.0)
        };
        assert_eq!(sim.step(&p, &off), FrameOut::default());
    }

    #[test]
    fn a_huge_sprite_size_steps_without_an_overflow() {
        let mut p = harbor();
        p.sprite_size = 1e12;
        let mut sim = FlareSim::default();
        for t in [0.0, 100.0, 200.0] {
            sim.step(&p, &frame(t, 1.0, Some([640.0, 480.0]), 1.0));
        }
    }

    #[test]
    fn band_and_fade_follow_retail() {
        let p = harbor();
        assert_eq!(
            band(
                p.flare_fade.cos_min,
                p.flare_fade.cos_min,
                p.flare_fade.cos_max
            ),
            0.0
        );
        assert_eq!(band(1.0, p.flare_fade.cos_min, p.flare_fade.cos_max), 1.0);
        let mid = (p.flare_fade.cos_min + p.flare_fade.cos_max) * 0.5;
        assert!((band(mid, p.flare_fade.cos_min, p.flare_fade.cos_max) - 0.5).abs() < 1e-6);
        // 1 s in, 1 s out: 250 ms moves a quarter
        assert_eq!(fade(0.0, 1.0, 1000.0, 1000.0, 250.0), 0.25);
        assert_eq!(fade(0.9, 1.0, 1000.0, 1000.0, 250.0), 1.0);
        assert_eq!(fade(1.0, 0.0, 1000.0, 3000.0, 1500.0), 0.5);
        assert_eq!(fade(0.2, 0.7, 0.0, 0.0, 1.0), 0.7);
    }

    #[test]
    fn sun_in_view_and_unoccluded_fades_in_and_probes_its_window() {
        let p = harbor();
        let mut sim = FlareSim::default();
        let c = [640.0, 480.0];
        let out = sim.step(&p, &frame(1000.0, 1.0, Some(c), 1.0));
        // r_sunsprite_size 16 at 1280 wide: radius 32, window 65 (capped)
        let (rect, n) = out.query.expect("on screen");
        assert_eq!((n, rect.x, rect.y, rect.w), (65, 640 - 32, 480 - 32, 65));
        let fl = out.flare.expect("drawn");
        // first step 10 ms of a 1 s fade
        assert!((fl.intensity - 0.01).abs() < 1e-6);
        // dead on the sun: half 6 + 300 virtual pixels, colour max_alpha
        assert_eq!((fl.half, fl.color), ([(6.0 + 300.0) * 2.0; 2], 0.5));
        // glare and blind ride the same visibility
        assert!(out.darken > 0.0 && out.lighten > 0.0);
        let out = sim.step(&p, &frame(2000.0, 1.0, Some(c), 1.0));
        assert_eq!(out.flare.expect("drawn").intensity, 1.0);
        assert!((out.darken - 0.3).abs() < 1e-6 && (out.lighten - 0.1).abs() < 1e-6);
        // CoD2: 16 pixels whatever the disc, a flare half CoD1's size that keeps its shape on a
        // wide window, a hidden one's time counted
        let mut sim = cod2();
        let wide = |now_ms| FrameIn {
            width: 1706.0,
            ..frame(now_ms, 1.0, Some(c), 1.0)
        };
        let out = sim.step(&p, &wide(1000.0));
        let (rect, n) = out.query.expect("on screen");
        assert_eq!((n, rect.x, rect.y, rect.w), (16, 640 - 8, 480 - 8, 16));
        assert_eq!(out.flare.expect("drawn").half, [6.0 + 300.0; 2]);
        let out = sim.step(&p, &wide(2000.0));
        assert_eq!(out.flare.expect("drawn").intensity, 1.0);
        assert_eq!((out.darken, out.lighten), (76.0 / 255.0, 25.0 / 255.0));
        // CoD4's flare: 0.8 the way to the sun its query looks at, as wide as the window
        let mut sim = FlareSim {
            rules: Rules::of(Game::Cod4),
            ..FlareSim::default()
        };
        let aside = FrameIn {
            width: 1600.0,
            ..frame(0.0, 0.8, Some([1200.0, 480.0]), 1.0)
        };
        let out = sim.step(&p, &aside);
        assert_eq!(out.query.expect("on screen").0.x, 1200 - 8);
        let fl = out.flare.expect("drawn");
        let [r, _] = cod2().step(&p, &aside).flare.expect("drawn").half;
        assert_eq!(fl.center, [1120.0, 480.0]);
        assert_eq!(fl.half, [r * 0.8 * 1.25, r * 0.8]);
    }

    #[test]
    fn occluded_sun_fades_out_and_the_flare_goes() {
        let p = harbor();
        let mut sim = FlareSim::default();
        let c = [640.0, 480.0];
        sim.step(&p, &frame(0.0, 1.0, Some(c), 1.0));
        sim.step(&p, &frame(1000.0, 1.0, Some(c), 1.0));
        let out = sim.step(&p, &frame(1500.0, 1.0, Some(c), 0.0));
        assert_eq!(out.flare.expect("fading").intensity, 0.5);
        let out = sim.step(&p, &frame(2500.0, 1.0, Some(c), 0.0));
        assert_eq!(out.flare, None);
        assert!(sim.flare.is_none());
    }

    #[test]
    fn leaving_the_band_fades_without_probing() {
        let p = harbor();
        let mut sim = FlareSim::default();
        let c = [640.0, 480.0];
        sim.step(&p, &frame(0.0, 1.0, Some(c), 1.0));
        sim.step(&p, &frame(1000.0, 1.0, Some(c), 1.0));
        // facing away (dot below cos 90): not added, no probe, fades out
        let out = sim.step(&p, &frame(1250.0, -0.5, None, 1.0));
        assert_eq!(out.query, None);
        assert_eq!(out.flare.expect("fading").intensity, 0.75);
        assert_eq!(out.lighten, sim.glare * 0.1);
        // CoD2's flare is gone at once, and back as bright as it was
        let mut sim = cod2();
        sim.step(&p, &frame(0.0, 1.0, Some(c), 1.0));
        sim.step(&p, &frame(500.0, 1.0, Some(c), 1.0));
        let out = sim.step(&p, &frame(1250.0, -0.5, None, 1.0));
        assert_eq!((out.query, out.flare), (None, None));
        let out = sim.step(&p, &frame(1260.0, 1.0, Some(c), 1.0));
        assert!((out.flare.expect("in the band").intensity - 0.52).abs() < 1e-6);
    }

    #[test]
    fn a_new_flare_off_screen_is_not_added_but_an_old_one_reads_visible() {
        let p = harbor();
        let mut sim = FlareSim::default();
        let out = sim.step(&p, &frame(0.0, 0.5, Some([-200.0, 480.0]), 0.0));
        assert_eq!((out.query, out.flare), (None, None));
        sim.step(&p, &frame(10.0, 1.0, Some([640.0, 480.0]), 1.0));
        // the window slides off screen while the sun stays in the band
        let out = sim.step(&p, &frame(510.0, 0.5, Some([-200.0, 480.0]), 0.0));
        assert_eq!(out.query, None);
        assert!(out.flare.expect("still added").intensity > 0.5);
        // CoD2 reads it as covered
        let mut sim = cod2();
        sim.step(&p, &frame(0.0, 1.0, Some([640.0, 480.0]), 1.0));
        sim.step(&p, &frame(1000.0, 1.0, Some([640.0, 480.0]), 1.0));
        let out = sim.step(&p, &frame(1500.0, 0.5, Some([-200.0, 480.0]), 1.0));
        assert_eq!(out.query, None);
        assert_eq!(out.flare.expect("fading").intensity, 0.5);
    }
}
