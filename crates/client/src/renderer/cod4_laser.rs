//! CoD4's laser (cod4-effects.md 23): two runs among the effects', the beam and the light that
//! reads the scene depth copy.

use super::*;
use crate::cod4_laser::Laser;
use crate::fx::cod2_tracer::{Screw, beam};
use glam::Vec3;

pub(super) const LASER_WGSL: &str = concat!(
    include_str!("../cod4_laser.wgsl"),
    include_str!("../fog.wgsl"),
    include_str!("../camera_fog.wgsl"),
    include_str!("../tex_samplers.wgsl")
);

const BEAM: &str = "gfx_laser";
const LIGHT: &str = "gfx_laser_light";
/// One segment and its two caps, two triangles each.
const BEAM_VERTS: usize = 3 * 6;

#[repr(C)]
#[derive(Copy, Clone, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct Vert {
    pos: [f32; 3],
    uv: [f32; 2],
    alpha: f32,
}

/// `Laser` in cod4_laser.wgsl.
#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    begin: [f32; 4],
    dir: [f32; 4],
    light_begin: [f32; 4],
    light_delta: [f32; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum LaserRun {
    /// Its detail map, a key into `FxPass::textures`.
    Beam(String),
    Light,
}

pub(super) struct LaserPass {
    beam: wgpu::RenderPipeline,
    light: wgpu::RenderPipeline,
    verts: wgpu::Buffer,
    params: wgpu::Buffer,
    params_bg: wgpu::BindGroup,
}

impl LaserPass {
    pub(super) fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        camera: &wgpu::BindGroupLayout,
        image: &wgpu::BindGroupLayout,
        soft: &wgpu::BindGroupLayout,
        samples: u32,
    ) -> LaserPass {
        let params_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("laser params layout"),
            entries: &[gpu_util::uniform(0, wgpu::ShaderStages::VERTEX_FRAGMENT)],
        });
        let params =
            gpu_util::uniform_buffer(device, "laser params", std::mem::size_of::<Params>() as u64);
        let params_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("laser params"),
            layout: &params_layout,
            entries: &gpu_util::entries([params.as_entire_binding()]),
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cod4_laser.wgsl"),
            source: wgpu::ShaderSource::Wgsl(LASER_WGSL.into()),
        });
        let make = |label, [vs, fs]: [&str; 2], second, vertex, blend, compare| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[
                    Some(camera),
                    Some(image),
                    Some(second),
                    Some(&params_layout),
                ],
                immediate_size: 0,
            });
            let target = wgpu::ColorTargetState {
                format,
                blend: fx_blend_state(blend),
                write_mask: wgpu::ColorWrites::ALL,
            };
            gpu_util::Pipeline {
                vertex,
                depth: Some(gpu_util::depth_state(DEPTH_FORMAT, false, compare)),
                samples,
                ..gpu_util::Pipeline::new(Some(label), Some(&layout), &module, vs, fs, target)
            }
            .build(device)
        };
        let vertex = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vert>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Float32],
        };
        LaserPass {
            beam: make(
                "laser beam",
                ["vs_beam", "fs_beam"],
                image,
                Some(vertex),
                FxBlend::AddInvDst,
                wgpu::CompareFunction::LessEqual,
            ),
            light: make(
                "laser light",
                ["vs_light", "fs_light"],
                soft,
                None,
                FxBlend::Add,
                wgpu::CompareFunction::Always,
            ),
            verts: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("laser vertices"),
                size: (BEAM_VERTS * std::mem::size_of::<Vert>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            params,
            params_bg,
        }
    }
}

/// The beam's triangles from the eye with its view axes; `None` seen end on or from past it.
fn beam_verts(l: &Laser, view: (Vec3, Vec3, Vec3, Vec3)) -> Option<[Vert; BEAM_VERTS]> {
    // one straight segment (0x43a790, 0x43a7b0)
    let straight = Screw {
        dist: f32::INFINITY,
        radius: 0.0,
    };
    let mut quads = Vec::new();
    beam(
        l.begin,
        l.end,
        l.radius,
        straight,
        view,
        &BEAM.into(),
        &mut quads,
    );
    let [cap, body, tip] = quads.as_slice() else {
        return None;
    };
    let f = l.fade;
    let mut out = [Vert::default(); BEAM_VERTS];
    let faded = [(cap, [1.0; 4]), (body, [1.0, f, f, 1.0]), (tip, [f; 4])];
    for ((q, alpha), out) in faded.iter().zip(out.as_chunks_mut::<6>().0) {
        for (v, i) in out.iter_mut().zip([0, 1, 2, 0, 2, 3]) {
            *v = Vert {
                pos: q.verts[i],
                uv: q.uvs[i],
                alpha: alpha[i],
            };
        }
    }
    Some(out)
}

impl Renderer {
    /// The frame's laser from the eye with its view axes `(eye, forward, right, up)`, after
    /// [`Self::set_fx_quads`], which drops the last frame's.
    pub fn set_laser(&mut self, fs: &dyn AssetSource, l: &Laser, view: (Vec3, Vec3, Vec3, Vec3)) {
        let dir = (l.end - l.begin).normalize_or_zero();
        let light = l.light.map(|s| (s, s.end - s.begin));
        self.queue.write_buffer(
            &self.fx.laser.params,
            0,
            bytemuck::bytes_of(&Params {
                begin: l.begin.extend(0.0).to_array(),
                dir: dir.extend(0.0).to_array(),
                light_begin: light
                    .map_or([0.0; 4], |(s, _)| s.begin.extend(1.0 / s.radius).to_array()),
                light_delta: light.map_or([0.0; 4], |(_, d)| {
                    d.extend(1.0 / d.length_squared()).to_array()
                }),
            }),
        );
        if let Some(verts) = beam_verts(l, view)
            && let Some(detail) = self.laser_image(fs, BEAM, TexSemantic::Detail)
        {
            let verts = bytemuck::bytes_of(&verts);
            self.queue.write_buffer(&self.fx.laser.verts, 0, verts);
            self.laser_run(fs, BEAM, LaserRun::Beam(detail));
        }
        if light.is_some() {
            self.laser_run(fs, LIGHT, LaserRun::Light);
        }
    }

    /// Loads `material`'s image of `semantic`; its key in `FxPass::textures`.
    fn laser_image(
        &mut self,
        fs: &dyn AssetSource,
        material: &str,
        semantic: TexSemantic,
    ) -> Option<String> {
        let sh = self.shader_lib.get(material)?;
        let bound = sh.textures.iter().find(|t| t.semantic == semantic)?;
        let ImageRef::Path(path) = &bound.image else {
            return None;
        };
        if !self.fx.textures.contains_key(path) {
            let bg = self.fx_texture(fs, Some(sh), path, true);
            self.fx.textures.insert(path.clone(), bg);
        }
        Some(path.clone())
    }

    /// Ahead of the effects of its sort, as retail's beams and lights (0x4990ad, 0x4990b8) go
    /// ahead of all sprites.
    fn laser_run(&mut self, fs: &dyn AssetSource, material: &str, laser: LaserRun) {
        let Some(image) = self.laser_image(fs, material, TexSemantic::Color) else {
            return;
        };
        let sort = run_sort(0, self.shader_lib.get(material));
        let light = laser == LaserRun::Light;
        let run = FxRun {
            image,
            blend: if light {
                FxBlend::Add
            } else {
                FxBlend::AddInvDst
            },
            quads: 0,
            sort,
            place: (0, 0),
            feather: light,
            view_depth: light,
            distort: false,
            outdoor: false,
            cloud: None,
            laser: Some(laser),
            filter: TexFilter::Common,
            depth_always: light,
            two_sided: false,
        };
        let at = self.fx.runs.partition_point(|r| r.sort < sort);
        self.fx.runs.insert(at, run);
    }

    /// Groups 0 and 1, the camera and the run's image, are bound.
    pub(super) fn draw_laser(&self, pass: &mut wgpu::RenderPass<'_>, run: &LaserRun) {
        let laser = &self.fx.laser;
        pass.set_bind_group(3, &laser.params_bg, &[]);
        match run {
            LaserRun::Beam(detail) => {
                let Some(Some(detail)) = self.fx.textures.get(detail) else {
                    return;
                };
                pass.set_pipeline(&laser.beam);
                pass.set_bind_group(2, detail, &[]);
                pass.set_vertex_buffer(0, laser.verts.slice(..));
                pass.draw(0..BEAM_VERTS as u32, 0..1);
            }
            LaserRun::Light => {
                pass.set_pipeline(&laser.light);
                pass.set_bind_group(2, self.soft.fx_bind_group(), &[]);
                pass.draw(0..3, 0..1);
            }
        }
    }
}
