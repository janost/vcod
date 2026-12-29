//! CoD4's shader tests, and the draw harness `cod2_light`'s share with them.

use glam::Vec3;

use crate::entity_light::GpuLightSet;
use crate::renderer::gpu_util;
use vcod_common::fguard;

/// Vulkan or Metal; `None` where the machine has no adapter.
pub(crate) fn headless() -> Option<(wgpu::Device, wgpu::Queue)> {
    crate::renderer::headless::test_device()
}

/// What a test splices into its own shader.
pub(crate) fn region<'a>(src: &'a str, name: &str) -> &'a str {
    let (open, close) = (format!("// @region {name}\n"), format!("// @end {name}\n"));
    let a = src
        .find(&open)
        .unwrap_or_else(|| panic!("no `{open}` in the shader"))
        + open.len();
    let b = a + src[a..]
        .find(&close)
        .unwrap_or_else(|| panic!("no `{close}` in the shader"));
    &src[a..b]
}

pub(crate) const W: u32 = 128;
pub(crate) const H: u32 = 64;

/// Of a `H` x `H` half, seen from -y: screen right +x, screen up +z. `None` off the sphere.
pub(crate) fn sphere_normal(x: u32, y: u32) -> Option<Vec3> {
    let u = ((x % H) as f32 + 0.5) / H as f32 * 2.0 - 1.0;
    let v = 1.0 - (y as f32 + 0.5) / H as f32 * 2.0;
    let r = u * u + v * v;
    (r < 0.9).then(|| Vec3::new(u, -(1.0 - r).sqrt(), v))
}

/// Draws `wgsl`'s full-screen `fs` into a `W` x `H` RGBA8 target: group 0 binding 0 the light
/// sets, 9..16 one linear sampler; group 3 binding 0 a zeroed stage params block but `eye_off`
/// (1), 1..4 the textures, each `(w, h, format, bytes)`.
pub(crate) fn draw_harness(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    wgsl: &str,
    sets: &[GpuLightSet],
    maps: [(u32, u32, wgpu::TextureFormat, Vec<u8>); 4],
) -> Vec<u8> {
    let mut params: crate::renderer::StageParams = bytemuck::Zeroable::zeroed();
    params.eye_off = [1.0, 1.0, 0.0, 0.0];
    draw_harness_with(device, queue, wgsl, sets, maps, params)
}

/// [`draw_harness`] under the stage params `params`.
pub(crate) fn draw_harness_with(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    wgsl: &str,
    sets: &[GpuLightSet],
    maps: [(u32, u32, wgpu::TextureFormat, Vec<u8>); 4],
    params: crate::renderer::StageParams,
) -> Vec<u8> {
    draw_harness_probes(device, queue, wgsl, sets, maps, params, &[[[0; 4]; 6]], &[])
}

/// [`draw_harness_with`] with binding 7 the light grid weight cubes, `probes[layer][face]` in
/// D3D's face order (8 x 8 of one colour, as one texel would blend its neighbours across the
/// seams) and the entity volume holding `blocks`.
pub(crate) fn draw_harness_probes(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    wgsl: &str,
    sets: &[GpuLightSet],
    maps: [(u32, u32, wgpu::TextureFormat, Vec<u8>); 4],
    params: crate::renderer::StageParams,
    probes: &[[[u8; 4]; 6]],
    blocks: &[[[u8; 4]; 64]],
) -> Vec<u8> {
    use crate::entity_light::{COD4_VOLUME_BLOCKS, COD4_VOLUME_ROW, COD4_VOLUME_ROWS};
    use wgpu::util::DeviceExt;
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("cod2 model harness"),
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let pipeline =
        gpu_util::Fullscreen::new(None, None, &module, "vs", "fs", format.into()).build(device);
    let set_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(sets),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let sampler = gpu_util::linear_clamp_sampler(device, None);
    let mut entries = vec![wgpu::BindGroupEntry {
        binding: 0,
        resource: set_buf.as_entire_binding(),
    }];
    for b in 9..=16 {
        entries.push(wgpu::BindGroupEntry {
            binding: b,
            resource: wgpu::BindingResource::Sampler(&sampler),
        });
    }
    let g0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &entries,
    });
    let params_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::bytes_of(&params),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let views: Vec<_> = maps
        .iter()
        .map(|(w, h, f, data)| {
            device
                .create_texture_with_data(
                    queue,
                    &wgpu::TextureDescriptor {
                        label: None,
                        size: wgpu::Extent3d {
                            width: *w,
                            height: *h,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: *f,
                        usage: wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                        texture_binding_view_dimension: None,
                    },
                    wgpu::util::TextureDataOrder::LayerMajor,
                    data,
                )
                .create_view(&Default::default())
        })
        .collect();
    let cube = device
        .create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: 8,
                    height: 8,
                    depth_or_array_layers: 6 * probes.len() as u32,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: Some(wgpu::TextureViewDimension::CubeArray),
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &probes
                .as_flattened()
                .iter()
                .flat_map(|c| c.repeat(64))
                .collect::<Vec<u8>>(),
        )
        .create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::CubeArray),
            ..Default::default()
        });
    let mut full = blocks.to_vec();
    full.resize(COD4_VOLUME_BLOCKS as usize, [[0; 4]; 64]);
    let volume = device
        .create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: 4 * COD4_VOLUME_ROW,
                    height: 4 * COD4_VOLUME_ROWS,
                    depth_or_array_layers: 4,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D3,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &crate::entity_light::cod4_volume_rows(&full).1,
        )
        .create_view(&Default::default());
    let mut entries = vec![wgpu::BindGroupEntry {
        binding: 0,
        resource: params_buf.as_entire_binding(),
    }];
    let weights = crate::entity_material::grid_weight_cubes(device, queue);
    for (i, v) in views.iter().chain([&cube, &volume, &weights]).enumerate() {
        entries.push(wgpu::BindGroupEntry {
            binding: i as u32 + 1,
            resource: wgpu::BindingResource::TextureView(v),
        });
    }
    let g3 = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(3),
        entries: &entries,
    });
    let target = gpu_util::plain_texture(
        device,
        None,
        (W, H),
        format,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(W * 4 * H),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let view = target.create_view(&Default::default());
    let mut enc = device.create_command_encoder(&Default::default());
    {
        let mut pass = gpu_util::color_pass(
            &mut enc,
            None,
            &view,
            wgpu::LoadOp::Clear(wgpu::Color::BLACK),
        );
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &g0, &[]);
        pass.set_bind_group(3, &g3, &[]);
        pass.draw(0..3, 0..1);
    }
    enc.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(W * 4),
                rows_per_image: Some(H),
            },
        },
        wgpu::Extent3d {
            width: W,
            height: H,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([enc.finish()]);
    readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let err = pollster::block_on(scope.pop());
    assert!(err.is_none(), "{err:?}");
    readback.slice(..).get_mapped_range().unwrap().to_vec()
}

/// What the view model gives cod2_model.wgsl (its stage as a group 3 uniform), and the image
/// samplers.
pub(crate) fn harness_wgsl(fs: &str) -> String {
    let dm = include_str!("dynamic_model.wgsl");
    format!(
        "{}{}\n@group(0) @binding(0) var<storage, read> light_sets: array<LightSet>;\n{}\n{}\n{}{}{}{}",
        region(dm, "ent_light"),
        concat!(
            include_str!("stage_uniform.wgsl"),
            include_str!("deform_stage.wgsl")
        ),
        region(dm, "light_float"),
        "@group(1) @binding(0) var t_unused: texture_2d<f32>;",
        concat!(
            include_str!("cod2_model.wgsl"),
            include_str!("cod2_point.wgsl"),
            // no shadow map bound: the baked visibility
            "fn frame_point(i: i32) -> PointLight { return PointLight(vec4(0.0), vec4(0.0)); }\n",
            "fn cod4_sun_visibility(p: vec3<f32>, baked: f32) -> f32 { return baked; }\n",
            "fn cod4_spot_visibility(p: vec3<f32>, l: vec3<f32>, baked: f32) -> f32 { return baked; }\n"
        ),
        include_str!("tex_samplers.wgsl"),
        r#"
@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}
"#,
        fs
    )
}

/// The tangent round the z axis, the binormal completing it, both unit.
pub(crate) fn sphere_frame(n: Vec3) -> (Vec3, Vec3) {
    let t = Vec3::Z.cross(n).normalize_or(Vec3::X);
    (t, n.cross(t))
}

/// `lp_sun_r0c0n0s0_sm3.hlsl` (cod4-world.md 3.2, 3.3) under a CoD4 entity's set. Every texel
/// of the block and every face of the probe differs, so a misplaced word shows.
#[test]
fn cod4_entity_set_lights_a_normal_mapped_sphere_as_the_hlsl_does() {
    let Some((device, queue)) = headless() else {
        eprintln!("no adapter; skipped");
        return;
    };
    let texel = |x: usize, y: usize, z: usize| -> [u8; 4] {
        [
            (20 + 30 * x + 9 * y + 3 * z) as u8,
            (200 - 25 * y - 7 * z - 2 * x) as u8,
            (40 + 35 * z + 5 * x + 11 * y) as u8,
            180,
        ]
    };
    let block: [[u8; 4]; 64] = std::array::from_fn(|t| texel(t & 3, (t >> 2) & 3, t >> 4));
    let sun_dir = Vec3::new(0.3, -0.8, 0.5).normalize();
    let sun = Vec3::new(0.7, 0.6, 0.5);
    let light = vcod_common::mapworld::EntityLight {
        texels: block,
        probe: 1,
        primary: 1,
    };
    let set = crate::entity_light::pack_cod4(&light, 0, sun_dir, sun, None, 1.0);
    // layer 0 white, so a wrong layer shows; layer 1 a colour a face
    let faces: [[u8; 4]; 6] = std::array::from_fn(|f| {
        let f = f as u8;
        [10 + 30 * f, 120 - 15 * f, 60 + 20 * f, 255 - 30 * f]
    });
    let probes = [[[255; 4]; 6], faces];
    let env = [0.25f32, 0.9, 3.0, 1.5];
    let mut params: crate::renderer::StageParams = bytemuck::Zeroable::zeroed();
    params.eye_off = [1.0, 1.0, 0.0, 0.0];
    params.vec0_s = env;
    params.vec0_t = [1.0, 0.0, 0.0, 0.0];
    let (nx, ny) = (150u8, 112u8);
    let spec = [200u8, 180, 160, 140];
    let vcol = [255u8, 204, 153, 255];
    // the plain set, then a `b0` one under its texture's and vertex's alpha
    for (glass, tex_a, vcol_a) in [(false, 1.0f32, 1.0f32), (true, 0.4, 0.6)] {
        params.vec0_t[3] = f32::from(u8::from(glass));
        let fs = format!(
            r#"
@fragment
fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {{
let h = 64.0;
let half = u32(at.x / h);
let u = (at.x - f32(half) * h) / h * 2.0 - 1.0;
let v = 1.0 - at.y / h * 2.0;
let r = u * u + v * v;
let n = vec3<f32>(u, -sqrt(max(1.0 - r, 0.0)), v);
var t = cross(vec3<f32>(0.0, 0.0, 1.0), n);
t = select(vec3<f32>(1.0, 0.0, 0.0), normalize(t), dot(t, t) > 1e-12);
let b = cross(n, t);
let flags = F_COD2_ALPHA | select(F_COD2_PROBE | F_COD2_SPEC, F_COD2_PROBE, half == 1u);
let vcol = vec4<f32>({}, {}, {}, {vcol_a});
let c = cod2_probe(light_sets[0], vec4<f32>(vec3<f32>(1.0), {tex_a}), vcol, vec2<f32>(0.5), cod2_frame(n, t, b), vec3<f32>(0.0, 2.0, 0.0), flags);
if (r >= 0.9) {{
    return vec4<f32>(0.0, 0.0, 0.0, 1.0);
}}
return vec4<f32>(c.rgb, 1.0);
}}
"#,
            f32::from(vcol[0]) / 255.0,
            f32::from(vcol[1]) / 255.0,
            f32::from(vcol[2]) / 255.0,
        );
        use wgpu::TextureFormat as F;
        let px = draw_harness_probes(
            &device,
            &queue,
            &harness_wgsl(&fs),
            &[set],
            [
                (1, 1, F::Rgba8Unorm, vec![0, ny, 0, nx]),
                (1, 1, F::Rgba8Unorm, spec.to_vec()),
                (1, 1, F::Rgba8Unorm, vec![128; 4]),
                (32, 256, F::R8Unorm, crate::renderer::specularity_map()),
            ],
            params,
            &probes,
            &[block],
        );
        let unorm = |b: u8| f32::from(b) / 255.0;
        let nt = (unorm(nx) * 4.08 - 2.08, unorm(ny) * 4.064_516 - 2.064_516);
        // the block's linear filter in texels, centres at i + 0.5, clamped
        // to the block (a lookup along an axis sits on its outer centres)
        let volume = |p: Vec3| -> [f32; 4] {
            let q = (p - 0.5).clamp(Vec3::ZERO, Vec3::splat(3.0));
            let i0 = q.floor().min(Vec3::splat(2.0));
            let f = q - i0;
            std::array::from_fn(|c| {
                let mut sum = 0.0;
                for (dx, dy, dz) in (0..8).map(|i| (i & 1, (i >> 1) & 1, i >> 2)) {
                    let w = [f.x, f.y, f.z]
                        .iter()
                        .zip([dx, dy, dz])
                        .map(|(&f, d)| if d == 1 { f } else { 1.0 - f })
                        .product::<f32>();
                    let at = |k: f32, d: usize| k as usize + d;
                    sum += w * unorm(texel(at(i0.x, dx), at(i0.y, dy), at(i0.z, dz))[c]);
                }
                sum
            })
        };
        let v = Vec3::Y;
        let (mut checked, mut spec_seen) = (0, 0.0f32);
        for y in 0..H {
            for x in 0..W {
                let Some(n) = sphere_normal(x, y) else {
                    continue;
                };
                if n.y > -0.2 || n.x.abs() + n.y.abs() < 0.05 {
                    continue;
                }
                let (t, b) = sphere_frame(n);
                let nm = (n + nt.0 * t + nt.1 * b).normalize();
                let ml = volume(Vec3::splat(2.0) + 1.5 * nm / nm.abs().max_element());
                let n_dot_l = fguard::clamp(nm.dot(sun_dir), 0.0, 1.0);
                let vn = v.dot(nm);
                let r = v - 2.0 * vn * nm;
                let power = (unorm(spec[3]) * vcol_a * 9.377_518).exp2() + 7.0;
                let env = env.map(|e| e * vcol_a);
                let glint = fguard::clamp(((r.dot(sun_dir) - 0.99925) * power).exp(), 0.0, 1.0);
                let fresnel = env[0] + (env[1] - env[0]) * (1.0 - vn.abs()).powf(env[2]);
                // the cube face along r: +x -x +y -y +z -z; skip its seams
                let ra = r.abs().to_array();
                let major = (0..3).max_by(|&a, &b| ra[a].total_cmp(&ra[b])).unwrap();
                if (0..3).any(|k| k != major && ra[major] - ra[k] < 0.3 * ra[major]) {
                    continue;
                }
                let face = faces[2 * major + usize::from(r[major] < 0.0)];
                let want: [f32; 3] = std::array::from_fn(|k| {
                    let light = 2.0 * ml[k] + ml[3] * sun[k] * n_dot_l;
                    let mut c = unorm(vcol[k]) * tex_a * vcol_a * light;
                    if x < H {
                        let probe = unorm(face[k]) * unorm(face[3]);
                        let glint = ml[3] * glint * env[3] * sun[k];
                        let s = (glint + probe) * unorm(spec[k]) * vcol_a * fresnel;
                        spec_seen = spec_seen.max(s);
                        c += s;
                    }
                    c
                });
                let at = ((y * W + x) * 4) as usize;
                for k in 0..3 {
                    let w = (fguard::clamp(want[k], 0.0, 1.0) * 255.0).round();
                    assert!(
                        (f32::from(px[at + k]) - w).abs() <= 2.0,
                        "({x}, {y}) n {n} mapped {nm}: {:?} vs {want:?}",
                        &px[at..at + 3]
                    );
                }
                checked += 1;
            }
        }
        assert!(checked > 3000, "{checked}");
        assert!(spec_seen > 0.05, "{spec_seen}");
    }
}

/// `lp_spot_r0c0n0s0_sm3.hlsl` and `lp_omni_r0c0n0s0_sm3.hlsl` on the CPU (cod4-world.md 3.5),
/// the eye 200 down -y.
#[test]
fn cod4_spot_and_omni_light_a_sphere_as_the_hlsl_does() {
    let Some((device, queue)) = headless() else {
        eprintln!("no adapter; skipped");
        return;
    };
    use vcod_common::mapworld::{EntityLight, ModelLightSource};
    let block: [[u8; 4]; 64] = [[30, 40, 50, 200]; 64];
    let light = EntityLight {
        texels: block,
        probe: 0,
        primary: 2,
    };
    let row: Vec<[u8; 4]> = (0..32u8)
        .map(|i| [255 - 7 * i, 250 - 6 * i, 240 - 5 * i, 255])
        .collect();
    let origin = [60.0f32, -90.0, 40.0];
    let target = Vec3::new(0.0, -50.0, 0.0);
    let dir = (Vec3::from(origin) - target).normalize().to_array();
    let (outer, inner) = (0.8f32, 0.95f32);
    let scale = 1.0 / (inner - outer);
    let spot = ModelLightSource {
        spot: true,
        can_shadow: true,
        origin,
        inv_radius: 1.0 / 180.0,
        colour: [0.9, 0.7, 0.5],
        dir,
        spot_factors: [scale, -scale * outer, 2.0],
        attenuation: row.clone(),
    };
    let omni = ModelLightSource {
        spot: false,
        can_shadow: true,
        ..spot.clone()
    };
    let sun = (Vec3::Z, Vec3::splat(5.0));
    let sets = [
        crate::entity_light::pack_cod4(&light, 0, sun.0, sun.1, Some(&spot), 1.0),
        crate::entity_light::pack_cod4(&light, 0, sun.0, sun.1, Some(&omni), 1.0),
    ];
    let env = [0.25f32, 0.9, 3.0, 1.5];
    let mut params: crate::renderer::StageParams = bytemuck::Zeroable::zeroed();
    params.eye_off = [1.0, 1.0, 0.0, 0.0];
    params.vec0_s = env;
    params.vec0_t = [1.0, 0.0, 0.0, 0.0];
    let spec = [200u8, 180, 160, 140];
    let fs = r#"
@fragment
fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
let h = 64.0;
let half = u32(at.x / h);
let u = (at.x - f32(half) * h) / h * 2.0 - 1.0;
let v = 1.0 - at.y / h * 2.0;
let r = u * u + v * v;
let n = vec3<f32>(u, -sqrt(max(1.0 - r, 0.0)), v);
var t = cross(vec3<f32>(0.0, 0.0, 1.0), n);
t = select(vec3<f32>(1.0, 0.0, 0.0), normalize(t), dot(t, t) > 1e-12);
let b = cross(n, t);
let flags = select(F_COD2_PROBE | F_COD2_SPEC, F_COD2_PROBE, half == 1u);
let eye = vec3<f32>(0.0, -200.0, 0.0);
frag_light_set = half;
let c = cod2_probe_sided(light_sets[half], vec4<f32>(1.0), vec4<f32>(1.0), vec2<f32>(0.5), cod2_frame(n, t, b), 50.0 * n - eye, flags, false, 1.0, eye, eye);
if (r >= 0.9) {
    return vec4<f32>(0.0, 0.0, 0.0, 1.0);
}
return vec4<f32>(c.rgb, 1.0);
}
"#;
    use wgpu::TextureFormat as F;
    let px = draw_harness_probes(
        &device,
        &queue,
        &harness_wgsl(fs),
        &sets,
        [
            (1, 1, F::Rgba8Unorm, vec![0, 128, 0, 128]),
            (1, 1, F::Rgba8Unorm, spec.to_vec()),
            (1, 1, F::Rgba8Unorm, vec![128; 4]),
            (32, 256, F::R8Unorm, crate::renderer::specularity_map()),
        ],
        params,
        &[[[0; 4]; 6]],
        &[block],
    );
    let unorm = |b: u8| f32::from(b) / 255.0;
    let eye = Vec3::new(0.0, -200.0, 0.0);
    let (mut checked, mut lit_spot, mut lit_omni) = (0, 0, 0);
    for y in 0..H {
        for x in 0..W {
            let Some(n) = sphere_normal(x, y) else {
                continue;
            };
            let left = x < H;
            let l = if left { &spot } else { &omni };
            let world = 50.0 * n;
            // the flat map's (0.5, 0.5) decodes to a hair off zero
            let (t, b) = sphere_frame(n);
            let nt = (unorm(128) * 4.08 - 2.08, unorm(128) * 4.064_516 - 2.064_516);
            let nm = (n + nt.0 * t + nt.1 * b).normalize();
            let lv = Vec3::from(l.origin) - world;
            let ld = lv.normalize();
            let u = fguard::clamp(lv.length() * l.inv_radius, 0.0, 1.0);
            let xa = fguard::clamp(u * 32.0 - 0.5, 0.0, 31.0);
            let (i0, f) = (xa.floor() as usize, xa.fract());
            let i1 = (i0 + 1).min(31);
            let mut att: [f32; 3] =
                std::array::from_fn(|k| unorm(row[i0][k]) * (1.0 - f) + unorm(row[i1][k]) * f);
            if l.spot {
                let s = fguard::clamp(
                    ld.dot(Vec3::from(l.dir)) * l.spot_factors[0] + l.spot_factors[1],
                    0.0,
                    1.0,
                );
                let sf = if s <= 0.0 {
                    0.0
                } else {
                    s.powf(l.spot_factors[2])
                };
                att = att.map(|a| a * sf);
            }
            let vis = unorm(200);
            let n_dot_l = fguard::clamp(nm.dot(ld), 0.0, 1.0);
            let v = (world - eye).normalize();
            let vn = v.dot(nm);
            let r = v - 2.0 * vn * nm;
            let power = (unorm(spec[3]) * 9.377_518).exp2() + 7.0;
            let glint = fguard::clamp(((r.dot(ld) - 0.99925) * power).exp(), 0.0, 1.0);
            let fresnel = env[0] + (env[1] - env[0]) * (1.0 - vn.abs()).powf(env[2]);
            let want: [f32; 3] = std::array::from_fn(|k| {
                let col = vis * att[k] * l.colour[k];
                let mut c = 2.0 * unorm(block[0][k]) + col * n_dot_l;
                if left {
                    c += col * glint * env[3] * unorm(spec[k]) * fresnel;
                }
                c
            });
            let at = ((y * W + x) * 4) as usize;
            for k in 0..3 {
                let w = (fguard::clamp(want[k], 0.0, 1.0) * 255.0).round();
                assert!(
                    (f32::from(px[at + k]) - w).abs() <= 2.0,
                    "({x}, {y}) n {n}: {:?} vs {want:?}",
                    &px[at..at + 3]
                );
            }
            let base = 2.0 * unorm(block[0][0]);
            if want[0] > base + 0.05 {
                if left {
                    lit_spot += 1;
                } else {
                    lit_omni += 1;
                }
            }
            checked += 1;
        }
    }
    assert!(checked > 5000, "{checked}");
    // the cone lights part of its sphere, the omni more of its own
    assert!(
        lit_spot > 100 && lit_omni > lit_spot,
        "{lit_spot} {lit_omni}"
    );
}

/// `lp_flag_sun_s_tc0n0_dtex_sm3.hlsl`'s waves (cod4-world.md 3.4), in the bytecode's own
/// order. Returns the push along the normal and the tilted normal (unnormalized).
fn hlsl_cod4_wave(uv: [f32; 2], a: f32, hand: f32, time: f32) -> (f32, [f32; 3]) {
    use std::f32::consts::{FRAC_1_PI, PI, TAU};
    let (fu, fv) = (1.0 - uv[0], 1.0 - uv[1]);
    let c19 = [3.623_052, 0.253_348_47, 8.250_306, -1.454_751_6];
    let x = fv * c19[1] + fu * c19[0] + time * 5.654_866_7;
    let y = fv * c19[3] + fu * c19[2] + time * 9.424_778;
    let z = fu * 19.577_713 + fv * 5.245_832_4 + time * 7.539_822_6;
    let wrap = |p: f32| (p * FRAC_1_PI / 2.0 + 0.5).fract() * TAU - PI;
    let (sa, ca) = wrap(x).sin_cos();
    let (sb, cb) = wrap(y).sin_cos();
    let (sc, cc) = wrap(z).sin_cos();
    let push = (sb * 3.0 + sa * 7.5 + sc * 1.7) * a;
    let st = (cb * 24.750_92 + ca * 27.172_89 + cc * 33.282_11) * a * 0.025;
    let sbn = (cb * -4.364_254_5 + ca * 1.900_113_5 + cc * 8.917_915) * a * 0.025;
    // N (0, 0, 1), T (1, 0, 0): cross(N, T) is +y
    (push, [st, sbn * hand, 1.0])
}

/// The binormal handed on is cross(tilted N, T) times the handedness.
#[test]
fn cod4_flag_wave_matches_the_hlsl() {
    let Some((device, queue)) = headless() else {
        eprintln!("no adapter; skipped");
        return;
    };
    let fs = format!(
        "{}{}",
        include_str!("cod4_flag.wgsl"),
        r#"
@fragment
fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
let uv = vec2<f32>(at.x / 128.0 * 3.0 - 1.0, (at.y % 32.0) / 32.0);
let a = select(1.0, 0.4, at.x >= 64.0);
let hand = select(1.0, -1.0, at.y >= 32.0);
let n = vec3<f32>(0.0, 0.0, 1.0);
let f = cod4_flag_wave(vec3<f32>(0.0), n, vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, hand, 0.0), uv, a, 1234.37);
// binds what the harness binds
let unused = cod2_probe(light_sets[0], vec4<f32>(1.0), vec4<f32>(1.0), vec2<f32>(0.5), cod2_frame(n, n, n), n, 0u);
let bz = f.binormal.z * hand;
return vec4<f32>(f.pos.z / 32.0 + 0.5, f.normal.x * 0.2 + 0.5, f.normal.y * 0.2 + 0.5, f.binormal.y * hand * 0.25 + bz * 0.2 + 0.5) + unused * 0.0;
}
"#
    );
    use wgpu::TextureFormat as F;
    let px = draw_harness(
        &device,
        &queue,
        &harness_wgsl(&fs),
        &[GpuLightSet::default()],
        [
            (1, 1, F::Rgba8Unorm, vec![128; 4]),
            (1, 1, F::Rgba8Unorm, vec![0; 4]),
            (1, 1, F::Rgba8Unorm, vec![128; 4]),
            (1, 1, F::R8Unorm, vec![0]),
        ],
    );
    let (mut checked, mut lo, mut hi) = (0, f32::MAX, f32::MIN);
    for y in 0..H {
        for x in 0..W {
            let uv = [
                (x as f32 + 0.5) / 128.0 * 3.0 - 1.0,
                ((y % 32) as f32 + 0.5) / 32.0,
            ];
            let a = if x >= 64 { 0.4 } else { 1.0 };
            let hand = if y >= 32 { -1.0 } else { 1.0 };
            let (push, n) = hlsl_cod4_wave(uv, a, hand, 1234.37);
            // cross(n, T) = (0, n.z, -n.y), times the handedness
            let (by, bz) = (n[2] * hand, -n[1] * hand);
            let want = [
                push / 32.0 + 0.5,
                n[0] * 0.2 + 0.5,
                n[1] * 0.2 + 0.5,
                by * hand * 0.25 + bz * hand * 0.2 + 0.5,
            ];
            let at = ((y * W + x) * 4) as usize;
            for c in 0..4 {
                let w = (fguard::clamp(want[c], 0.0, 1.0) * 255.0).round();
                assert!(
                    (f32::from(px[at + c]) - w).abs() <= 1.0,
                    "({x}, {y}) {c}: {:?} vs {want:?}",
                    &px[at..at + 4]
                );
            }
            (lo, hi) = (lo.min(push), hi.max(push));
            checked += 1;
        }
    }
    assert!(checked > 8000, "{checked}");
    assert!(hi - lo > 10.0, "{lo} {hi}");
}
