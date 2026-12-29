//! The tables and the bundles of the lit world, and its shaders against the maths of the HLSL.

use super::*;
use vcod_common::fguard;
use vcod_common::static_light::SceneLight;

/// The scene target the tests' pipelines draw into.
const TARGET: (wgpu::TextureFormat, u32) = (super::super::SCENE_FORMAT, 4);

/// Both faces, no polygon offset.
const OPAQUE: DrawState = DrawState {
    variant: StageVariant::Opaque,
    two_sided: true,
    offset: None,
};

#[test]
fn weights_sum_to_one_and_favour_up_at_the_centre() {
    let w = lightmap_weights();
    assert_eq!(w.len(), 32 * 32 * 4);
    for t in w.as_chunks::<4>().0 {
        let sum: u32 = t.iter().map(|&b| u32::from(b)).sum();
        assert!((253..=257).contains(&sum), "{t:?}");
    }
    // texel (16, 16) sits a half texel off the pole: mostly up
    let c = &w[(16 * 32 + 16) * 4..][..4];
    assert!(c[0] > 240, "{c:?}");
    // the rim leans on the side lights only
    let rim = &w[(16 * 32) * 4..][..4];
    assert_eq!(rim[0], 0, "{rim:?}");
}

#[test]
fn weights_turn_through_the_three_side_lights() {
    let w = lightmap_weights();
    let at =
        |row: usize, col: usize| -> [u8; 4] { w[(row * 32 + col) * 4..][..4].try_into().unwrap() };
    // azimuth 90 degrees (+y) is all byte 1's light, 210 byte 2's and
    // 330 byte 3's
    let texel = |deg: f32| {
        let (y, x) = deg.to_radians().sin_cos();
        let cell = |v: f32| (((v * 0.95 + 1.0) / 2.0) * 32.0) as usize;
        at(cell(y), cell(x))
    };
    for (deg, byte) in [(90.0, 1), (210.0, 2), (330.0, 3)] {
        let t = texel(deg);
        assert!(t[0] == 0 && t[byte] > 220, "{deg}: {t:?}");
    }
    // halfway between two lights they share
    let t = texel(150.0);
    assert!(t[1].abs_diff(t[2]) < 30 && t[3] == 0, "{t:?}");
}

#[test]
fn specularity_columns_sharpen() {
    let s = specularity_map();
    assert_eq!(s.len(), 32 * 256);
    let at = |row: usize, col: usize| s[row * 32 + col];
    for col in 0..32 {
        assert_eq!(at(255, col), 255);
        assert_eq!(at(0, col), 0);
    }
    // column 0 falls to 0.1 at cos 45 degrees; column 30 is far sharper
    let r = (45f64.to_radians().cos() * 255.0).round() as usize;
    assert!((24..=28).contains(&at(r, 0)), "{}", at(r, 0));
    assert!(at(250, 30) < at(250, 0));
    // column 31's power 30: 0.9^30
    assert_eq!(
        at(230, 31),
        ((230f64 / 255.0).powf(30.0) * 255.0 + 0.5) as u8
    );
}

#[test]
fn uniforms_pack_as_the_wgsl_structs() {
    assert_eq!(std::mem::size_of::<MaterialUniform>(), 64);
    // the sun's three vectors, then a CoD4 model light's four and its
    // 32-texel row
    assert_eq!(std::mem::size_of::<SunUniform>(), 48 + 64 + 512);
    let lit = PhongLit {
        specular: true,
        detail: false,
        alpha: true,
        detail_scale: [8.0, 4.0],
        cod4: None,
    };
    let u = MaterialUniform::new(&lit, false, Some(AlphaFunc::Ge128), 7);
    assert_eq!(u.flags, [M_SPECULAR | M_ALPHA, 3, 7, 0]);
    assert_eq!(u.detail_scale, [8.0, 4.0, 0.0, 0.0]);
}

#[test]
fn tangents_pad_past_the_map() {
    let bsp = MapWorld {
        tangents: vec![[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]; 2],
        ..Default::default()
    };
    let t = tangent_stream(&bsp, 5);
    assert_eq!(t.len(), 5);
    assert_eq!(t[1][1], [0.0, 1.0, 0.0]);
    assert_eq!(t[4], [[0.0; 3]; 2]);
}

/// A world record at the identity for every material and lighting
/// record a test's builder pushed, the tables grown, bound and
/// written; returns a lit draw's instance range for its bind.
fn lit_records(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    tables: &mut Tables,
) -> impl Fn(&LitBind) -> std::ops::Range<u32> + use<> {
    let base = tables.world_records.len();
    let lighting = tables.lighting.len();
    for material in 0..tables.materials.len() {
        for l in 0..lighting {
            tables
                .world_records
                .push(super::super::tables::WorldRecord {
                    material,
                    lighting: l,
                    transform: 0,
                    _pad: 0,
                });
        }
    }
    tables.reserve_world(device);
    tables.prepare(device);
    tables.flush(queue);
    move |b| {
        let r = base + b.material * lighting + b.lightmap;
        r..r + 1
    }
}

/// A device off a headless adapter, `None` where the machine has none.
pub(in crate::renderer) fn headless() -> Option<(wgpu::Device, wgpu::Queue)> {
    super::super::headless::test_device()
}

/// The camera group the shaders read: the uniform and the image
/// samplers (bindings 9..16), as `Renderer::new` lays it out.
pub(in crate::renderer) fn camera_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    // the renderer's camera layout: the Camera block, vc_shadows'
    // receiver (the stage path reads it) and the samplers
    let mut entries = vec![gpu_util::uniform(0, wgpu::ShaderStages::VERTEX_FRAGMENT)];
    entries.extend(crate::shadows::receive_layout_entries());
    for binding in 9..=16 {
        entries.push(gpu_util::filtering_sampler(binding));
    }
    // the dynamic shadow (renderer::cod2_cookie)
    entries.push(gpu_util::texture_2d(super::super::DYNAMIC_SHADOW_BINDING));
    // CoD4's sun shadow map (cod4_sunshadow)
    entries.extend(crate::cod4_sunshadow::layout_entries());
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("test camera layout"),
        entries: &entries,
    })
}

/// For a driver to report what each split path compiles to: a `LIT_REGS`
/// line names it first (cod4-client-perf.md 29).
#[test]
#[ignore = "tool: a driver's shader statistics"]
fn lit_pipeline_register_census() {
    let Some((device, queue)) = headless() else {
        eprintln!("no adapter; skipped");
        return;
    };
    let camera = camera_layout(&device);
    let tables = Tables::new(&device, &queue);
    let base = LitBase::new(&device, TARGET, &camera, &tables.layout);
    let build = |label: &str, entry: LitEntry, path: Option<LitPath>| {
        eprintln!("LIT_REGS {label}");
        let made = MadeKey {
            two_sided: false,
            offset: None,
            fs: (entry, path),
            blend: None,
            depth_write: true,
            points: None,
        };
        build_made(&device, &base, made);
    };
    build("fs_main unsplit", LitEntry::Main, None);
    build("fs_cod4_model unsplit", LitEntry::Cod4Model, None);
    for &(label, entry, flags, light) in super::super::shader_ops::WORLD_PATHS {
        let entry = match entry {
            "fs_main" => LitEntry::Main,
            _ => LitEntry::Cod4Model,
        };
        let light = light.parse::<f32>().expect("a light kind") as i8;
        let path = LitPath {
            flags,
            test: 0,
            light,
        };
        build(&format!("{label} split"), entry, Some(path));
    }
}

/// The other table shaders' for the same report. The cut casters are
/// `fs_cast_cut` and `fs_cast_sun_cut`.
#[test]
#[ignore = "tool: a driver's shader statistics"]
fn table_pipeline_register_census() {
    let Some((device, queue)) = headless() else {
        eprintln!("no adapter; skipped");
        return;
    };
    let camera = camera_layout(&device);
    let tables = Tables::new(&device, &queue);
    eprintln!("LIT_REGS casters");
    let sun = crate::cod4_sunshadow::SunShadowPass::new(&device, &queue, &tables.layout);
    eprintln!("LIT_REGS entities");
    let textures = crate::texture_settings::TextureSettings::default();
    let tex = super::super::TexSamplers::new(&device, &textures.filter);
    let vm = super::super::dynamic::create_vm_pass(&device, &tex, &sun);
    let _ = super::super::dynamic::create_dynamic_pass(
        &device,
        &queue,
        TARGET,
        &camera,
        &tables.layout,
        &vm,
        textures,
        wgpu::Face::Back,
    );
    eprintln!("LIT_REGS end");
}

#[test]
fn lit_and_sky_pipelines_build_on_a_device() {
    let Some((device, queue)) = headless() else {
        eprintln!("no adapter; skipped");
        return;
    };
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let camera = camera_layout(&device);
    let bsp = MapWorld {
        lightmap_basis: vec![LightmapBasis {
            coeffs: std::array::from_fn(|_| vec![128; 512 * 512 * 4]),
            sun: vec![255; 1024 * 1024],
        }],
        tangents: vec![[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]; 3],
        ..Default::default()
    };
    let fs = Pk3Fs::empty();
    let mut views = BundleViews {
        views: HashMap::new(),
        table: None,
        store: Default::default(),
        prefetched: None,
    };
    let mut tables = Tables::new(&device, &queue);
    let mut b = Cod2Builder::new(&device, &queue, &mut tables, TARGET, &camera, &bsp);
    let sh = Material {
        phong: Some(PhongLit {
            specular: true,
            detail: true,
            alpha: false,
            detail_scale: [8.0, 8.0],
            cod4: None,
        }),
        ..Material::from_shader(&vcod_common::shader::Shader::default())
    };
    let mut pipe = 0;
    for variant in [
        StageVariant::Opaque,
        StageVariant::Blend,
        StageVariant::BlendDepthWrite,
    ] {
        for two_sided in [false, true] {
            for offset in [
                None,
                Some(PolygonOffset::Range),
                Some(PolygonOffset::RangeDouble),
            ] {
                assert!(draws_lit(&sh, 0, b.page_count(), variant));
                let state = DrawState {
                    variant,
                    two_sided,
                    offset,
                };
                let opaque = variant == StageVariant::Opaque && offset.is_none();
                let want = LitBind {
                    material: 0,
                    lightmap: 0,
                    entry: match opaque {
                        true => LitEntry::Opaque,
                        false => LitEntry::Main,
                    },
                    water: false,
                    pipe,
                    prepass: opaque,
                    floatz: None,
                    waves: false,
                };
                // a state asked for again takes the pipeline it has
                for _ in 0..2 {
                    let bind = b.bind(&fs, &mut views, ImageRule::FULL, &sh, 0, state);
                    assert_eq!(bind, want);
                }
                pipe += 1;
            }
        }
    }
    assert!(!draws_lit(&sh, 1, b.page_count(), StageVariant::Opaque));
    assert!(!draws_lit(
        &sh,
        0,
        b.page_count(),
        StageVariant::AdditiveFixed
    ));
    let world = b.finish(&tangent_stream(&bsp, 3));
    assert_eq!(world.pipes.len(), usize::from(pipe));

    let faces: Vec<Image> = (0..6)
        .map(|_| Image {
            width: 4,
            height: 4,
            data: ImageData::Rgba8(vec![200; 64]),
        })
        .collect();
    let view = upload_cube(&device, &queue, "test cube", &faces, &[]).unwrap();
    assert_eq!(view.texture().depth_or_array_layers(), 6);
    let tex = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[gpu_util::texture_float(0, wgpu::TextureViewDimension::Cube)],
    });
    make_sky_pipeline(&device, TARGET, &camera, &tex);
    let err = pollster::block_on(scope.pop());
    assert!(err.is_none(), "{err:?}");
    let err = pollster::block_on(internal.pop());
    assert!(err.is_none(), "{err:?}");
}

#[test]
fn floatz_writers_build_only_for_a_floatz_draw() {
    let Some((device, queue)) = headless() else {
        eprintln!("no adapter; skipped");
        return;
    };
    let camera = camera_layout(&device);
    let bsp = MapWorld {
        lightmap_basis: vec![LightmapBasis {
            coeffs: std::array::from_fn(|_| vec![128; 512 * 512 * 4]),
            sun: vec![255; 1024 * 1024],
        }],
        tangents: vec![[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]; 3],
        ..Default::default()
    };
    let fs = Pk3Fs::empty();
    let writers = |floatz: Option<bool>| {
        let mut views = BundleViews {
            views: HashMap::new(),
            table: None,
            store: Default::default(),
            prefetched: None,
        };
        let mut tables = Tables::new(&device, &queue);
        let mut b = Cod2Builder::new(&device, &queue, &mut tables, TARGET, &camera, &bsp);
        let sh = Material {
            phong: Some(PhongLit {
                specular: false,
                detail: false,
                alpha: false,
                detail_scale: [8.0, 8.0],
                cod4: None,
            }),
            floatz,
            ..Material::from_shader(&vcod_common::shader::Shader::default())
        };
        b.bind(&fs, &mut views, ImageRule::FULL, &sh, 0, OPAQUE);
        b.finish(&tangent_stream(&bsp, 3)).floatz.len()
    };
    assert_eq!(writers(None), 0);
    assert_eq!(writers(Some(false)), 4);
}

/// The camera uniform's bytes (shader.wgsl's `Camera`): `view_proj`,
/// identityLight 1, the eye, `exp_fog` (colour, density, radial as
/// CoD2's) or none, an identity model.
pub(in crate::renderer) fn camera_bytes(
    view_proj: glam::Mat4,
    eye: glam::Vec3,
    exp_fog: Option<([f32; 3], f32)>,
) -> Vec<u8> {
    let mut f: Vec<f32> = view_proj.to_cols_array().to_vec();
    f.extend([0.0, 1.0, 0.0, 0.0]);
    let ([r, g, b], density) = exp_fog.unwrap_or_default();
    f.extend([eye.x, eye.y, eye.z, f32::from(u8::from(exp_fog.is_some()))]);
    f.extend([r, g, b, density]);
    // fog_range.z: CoD2's radial fog distance
    f.extend([0.0, 0.0, f32::from(u8::from(exp_fog.is_some())), 0.0]);
    f.extend([0.0; 4]);
    f.extend(glam::Mat4::IDENTITY.to_cols_array());
    // no point lights
    f.resize(crate::renderer::CAMERA_FLOATS, 0.0);
    bytemuck::cast_slice(&f).to_vec()
}

pub(in crate::renderer) fn camera_group(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    bytes: &[u8],
) -> wgpu::BindGroup {
    camera_group_sun(device, queue, layout, bytes, None)
}

/// [`camera_group`] reading `sun`'s sun shadow map (none drawn without).
pub(in crate::renderer) fn camera_group_sun(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    bytes: &[u8],
    sun: Option<&crate::cod4_sunshadow::SunShadowPass>,
) -> wgpu::BindGroup {
    let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytes,
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let sampler = gpu_util::linear_clamp_sampler(device, None);
    let off = crate::shadows::ReceiveOff::new(device);
    let recv = off.receive();
    let mut entries = vec![wgpu::BindGroupEntry {
        binding: 0,
        resource: buf.as_entire_binding(),
    }];
    entries.extend(recv.entries());
    for binding in 9..=16 {
        entries.push(wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::Sampler(&sampler),
        });
    }
    // no shadow cookie: a fresh dynamic shadow takes nothing
    let unshadowed = super::super::cod2_cookie::DynamicShadows::new(device, queue, 1, 1);
    entries.push(tex_entry(
        super::super::DYNAMIC_SHADOW_BINDING,
        unshadowed.view(),
    ));
    // no sun shadow map drawn, or `sun`'s
    let (sun_view, sun_buf) =
        crate::cod4_sunshadow::off_resources(device, bytemuck::Zeroable::zeroed());
    let sun_sampler = crate::cod4_sunshadow::receive_sampler(device);
    match sun {
        Some(sun) => entries.extend(sun.entries()),
        None => entries.extend(crate::cod4_sunshadow::entries(
            &sun_view,
            &sun_buf,
            &sun_sampler,
        )),
    }
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout,
        entries: &entries,
    })
}

/// Runs `draw` into an 8 x 8 multisampled scene-format target and
/// returns its resolved centre texel.
fn centre_texel(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    draw: impl FnOnce(&mut wgpu::RenderPass<'_>),
) -> [u8; 4] {
    let target = |samples, format, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: 8,
                height: 8,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    };
    let att = wgpu::TextureUsages::RENDER_ATTACHMENT;
    let msaa = target(TARGET.1, TARGET.0, att);
    let depth = target(TARGET.1, DEPTH_FORMAT, att);
    let resolved = target(
        1,
        super::super::SCENE_FORMAT,
        att | wgpu::TextureUsages::COPY_SRC,
    );
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 256 * 8,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let (mv, dv, rv) = (
        msaa.create_view(&Default::default()),
        depth.create_view(&Default::default()),
        resolved.create_view(&Default::default()),
    );
    let mut enc = device.create_command_encoder(&Default::default());
    {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &mv,
                depth_slice: None,
                resolve_target: Some(&rv),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &dv,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        draw(&mut pass);
    }
    enc.copy_texture_to_buffer(
        resolved.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(8),
            },
        },
        wgpu::Extent3d {
            width: 8,
            height: 8,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([enc.finish()]);
    readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = readback.slice(..).get_mapped_range().unwrap();
    let at = 4 * 256 + 4 * 4;
    [data[at], data[at + 1], data[at + 2], data[at + 3]]
}

/// The basis weights sum to one, the sun stands straight overhead.
#[test]
fn lit_surface_shades_lightmap_plus_sun() {
    let Some((device, queue)) = headless() else {
        eprintln!("no adapter; skipped");
        return;
    };
    let camera = camera_layout(&device);
    let coeff = |v: u8| vec![v; 512 * 512 * 4];
    let bsp = MapWorld {
            lightmap_basis: vec![LightmapBasis {
                coeffs: [coeff(200), coeff(100), coeff(0)],
                sun: vec![255; 1024 * 1024],
            }],
            tangents: vec![[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]; 3],
            entities: "{\n\"classname\" \"worldspawn\"\n\"sundirection\" \"-90 0 0\"\n\"sunlight\" \"0.4\"\n\"suncolor\" \"1 1 1\"\n}\n".into(),
            ..Default::default()
        };
    let fs = Pk3Fs::empty();
    let mut views = BundleViews {
        views: HashMap::new(),
        table: None,
        store: Default::default(),
        prefetched: None,
    };
    let mut tables = Tables::new(&device, &queue);
    let mut b = Cod2Builder::new(&device, &queue, &mut tables, TARGET, &camera, &bsp);
    let sh = Material {
        phong: Some(PhongLit {
            specular: false,
            detail: false,
            alpha: false,
            detail_scale: [1.0, 1.0],
            cod4: None,
        }),
        ..Material::from_shader(&vcod_common::shader::Shader::default())
    };
    let bind = b.bind(&fs, &mut views, ImageRule::FULL, &sh, 0, OPAQUE);
    let tangents = tangent_stream(&bsp, 3);
    let world = b.finish(&tangents);
    let rec = lit_records(&device, &queue, &mut tables);
    // clip-space positions under an identity view_proj
    let verts: Vec<vcod_common::mapworld::DrawVert> = [[-1.0, -1.0], [3.0, -1.0], [-1.0, 3.0]]
        .map(|[x, y]| vcod_common::mapworld::DrawVert {
            pos: [x, y, 0.5],
            uv: [0.5, 0.5],
            lm_uv: [0.5, 0.5],
            normal: [0.0, 0.0, 1.0],
            color: [255; 4],
        })
        .to_vec();
    let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let eye = glam::Vec3::new(0.0, 0.0, 10.0);
    let shade_under = |fog, light: Option<SceneLight>| {
        let mut bytes = camera_bytes(glam::Mat4::IDENTITY, eye, fog);
        let points = crate::cod2_light::point_lights(&[], light.as_slice());
        bytes[52 * 4..].copy_from_slice(bytemuck::cast_slice(points.as_flattened()));
        let cam = camera_group(&device, &queue, &camera, &bytes);
        centre_texel(&device, &queue, |pass| {
            pass.set_pipeline(world.pipeline(&bind, false));
            pass.set_bind_group(0, &cam, &[]);
            pass.set_bind_group(1, &tables.group, &[]);
            pass.set_vertex_buffer(0, vbuf.slice(..));
            pass.set_vertex_buffer(1, world.tangent_buf.slice(..));
            pass.draw(0..3, rec(&bind));
            pass.set_pipeline(world.points_pipeline(&bind).unwrap());
            pass.draw(0..3, rec(&bind));
        })
    };
    let close = |px: [u8; 4], want: [f32; 3]| {
        for k in 0..3 {
            assert!(
                (f32::from(px[k]) - want[k]).abs() <= 3.0,
                "{px:?} vs {want:?}"
            );
        }
    };
    let shade = |fog| shade_under(fog, None);
    // lightmap (200, 100, 0) plus the sun's 0.2 * 255 = 51 on each
    let lit = [251.0, 151.0, 51.0];
    close(shade(None), lit);
    // the centre texel, (0, 0) at barycentrics (1/2, 1/4, 1/4), keeps the
    // vertices' keeps so weighted (cod2-client-perf.md 9)
    let k = |x: f32, y: f32| (-0.1 * (glam::Vec3::new(x, y, 0.5) - eye).length()).exp();
    let keep = 0.5 * k(-1.0, -1.0) + 0.25 * k(3.0, -1.0) + 0.25 * k(-1.0, 3.0);
    let fogged = [0.0, 0.0, 255.0].map(|f: f32| f * (1.0 - keep));
    close(
        shade(Some(([0.0, 0.0, 1.0], 0.1))),
        [0, 1, 2].map(|k| lit[k] * keep + fogged[k]),
    );
    // A light straight over the surface at half its radius: falloff 0.5 (`l_point`).
    let light = SceneLight {
        origin: glam::Vec3::new(0.0, 0.0, 50.5),
        color: glam::Vec3::new(0.0, 0.4, 0.8),
        intensity: 100.0,
    };
    close(shade_under(None, Some(light)), [251.0, 202.0, 153.0]);
    // and one that does not reach it
    let far = SceneLight {
        intensity: 50.0,
        ..light
    };
    close(shade_under(None, Some(far)), lit);
}

/// A 4 x 4 `.iwi` of one A8R8G8B8 texel `rgba`, unmipped.
fn flat_iwi(rgba: [u8; 4]) -> Vec<u8> {
    let mut f = b"IWi".to_vec();
    f.extend([5, 1, 0x3]);
    f.extend([4u16, 4, 1].iter().flat_map(|v| v.to_le_bytes()));
    f.extend([0u8; 16]);
    for _ in 0..16 {
        f.extend([rgba[2], rgba[1], rgba[0], rgba[3]]);
    }
    f
}

/// `tex` (`w` x `h`, `stride` bytes a texel) filtered linearly with
/// clamped edges at (`u`, `v`), byte `comp` of each texel, in [0, 1].
fn bilinear(tex: &[u8], (w, h): (usize, usize), stride: usize, comp: usize, u: f32, v: f32) -> f32 {
    let at = |x: f32, y: f32| {
        let (x, y) = (
            fguard::clamp(x, 0.0, (w - 1) as f32),
            fguard::clamp(y, 0.0, (h - 1) as f32),
        );
        f32::from(tex[(y as usize * w + x as usize) * stride + comp]) / 255.0
    };
    let (x, y) = (u * w as f32 - 0.5, v * h as f32 - 0.5);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let top = at(x0, y0) * (1.0 - fx) + at(x0 + 1.0, y0) * fx;
    let bottom = at(x0, y0 + 1.0) * (1.0 - fx) + at(x0 + 1.0, y0 + 1.0) * fx;
    top * (1.0 - fy) + bottom * fy
}

/// `lmap_s_dtl` against lightmap.hlsl, normalmap.hlsl, shade.hlsl and
/// phong.hlsl (cod2-materials.md 9, 9.1).
#[test]
fn detail_and_normal_mapped_surface_matches_the_hlsl() {
    let Some((device, queue)) = headless() else {
        eprintln!("no adapter; skipped");
        return;
    };
    let camera = camera_layout(&device);
    // four different coefficients per channel, so the weights matter
    let basis = |c: [u8; 4]| c.repeat(512 * 512);
    let coeffs = [[90, 30, 50, 70], [70, 20, 40, 60], [40, 10, 30, 50]];
    let bsp = MapWorld {
            lightmap_basis: vec![LightmapBasis {
                coeffs: coeffs.map(basis),
                sun: vec![255; 1024 * 1024],
            }],
            tangents: vec![[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]; 3],
            // the sun 45 degrees up along +x, colour (0.8 - 0) * 0.5
            entities: "{\n\"classname\" \"worldspawn\"\n\"sundirection\" \"-45 0 0\"\n\"sunlight\" \"0.8\"\n\"suncolor\" \"1 1 1\"\n}\n".into(),
            ..Default::default()
        };
    let (color, detail, normal, spec) = (
        [153u8, 102, 51, 255],
        [191u8, 191, 191, 255],
        // x 0.75 in alpha, y 0.5 in green
        [128u8, 128, 128, 191],
        [128u8, 128, 128, 128],
    );
    let mut fs = Pk3Fs::empty();
    for (name, rgba) in [("c", color), ("d", detail), ("n", normal), ("s", spec)] {
        fs.overlay(&format!("images/{name}.iwi"), flat_iwi(rgba));
    }
    let mut views = BundleViews {
        views: HashMap::new(),
        table: None,
        store: Default::default(),
        prefetched: None,
    };
    let mut tables = Tables::new(&device, &queue);
    let mut b = Cod2Builder::new(&device, &queue, &mut tables, TARGET, &camera, &bsp);
    let bind_tex = |semantic, name: &str| vcod_common::material::TextureBinding {
        semantic,
        image: ImageRef::Path(format!("images/{name}.iwi")),
        filter: Default::default(),
    };
    let sh = Material {
        phong: Some(PhongLit {
            specular: true,
            detail: true,
            alpha: false,
            detail_scale: [8.0, 8.0],
            cod4: None,
        }),
        textures: vec![
            bind_tex(TexSemantic::Color, "c"),
            bind_tex(TexSemantic::Detail, "d"),
            bind_tex(TexSemantic::Normal, "n"),
            bind_tex(TexSemantic::Specular, "s"),
        ],
        ..Material::from_shader(&vcod_common::shader::Shader::default())
    };
    let bind = b.bind(&fs, &mut views, ImageRule::FULL, &sh, 0, OPAQUE);
    let world = b.finish(&tangent_stream(&bsp, 3));
    let rec = lit_records(&device, &queue, &mut tables);
    let vcolor = [255u8, 204, 255, 255];
    let corners = [[-1.0f32, -1.0], [3.0, -1.0], [-1.0, 3.0]];
    let verts: Vec<vcod_common::mapworld::DrawVert> = corners
        .map(|[x, y]| vcod_common::mapworld::DrawVert {
            pos: [x, y, 0.5],
            uv: [0.5, 0.5],
            lm_uv: [0.5, 0.5],
            normal: [0.0, 0.0, 1.0],
            color: vcolor,
        })
        .to_vec();
    let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let eye = glam::Vec3::new(0.0, 0.0, 10.0);
    let cam = camera_group(
        &device,
        &queue,
        &camera,
        &camera_bytes(glam::Mat4::IDENTITY, eye, None),
    );
    let px = centre_texel(&device, &queue, |pass| {
        pass.set_pipeline(world.pipeline(&bind, false));
        pass.set_bind_group(0, &cam, &[]);
        pass.set_bind_group(1, &tables.group, &[]);
        pass.set_vertex_buffer(0, vbuf.slice(..));
        pass.set_vertex_buffer(1, world.tangent_buf.slice(..));
        pass.draw(0..3, rec(&bind));
    });

    // the HLSL by hand
    let unit = |b: u8| f32::from(b) / 255.0;
    let diffuse: [f32; 3] =
        std::array::from_fn(|k| (unit(color[k]) + unit(detail[k]) - 0.5) * unit(vcolor[k]));
    let (nx, ny) = (unit(normal[3]), unit(normal[1]));
    let weights = lightmap_weights();
    let w: [f32; 4] = std::array::from_fn(|c| bilinear(&weights, (32, 32), 4, c, nx, ny));
    let lm: [f32; 3] =
        std::array::from_fn(|k| (0..4).map(|c| unit(coeffs[k][c]) * w[c]).sum::<f32>());
    let n = glam::Vec3::new(2.0 * nx - 1.0, 2.0 * ny - 1.0, 1.0).normalize();
    let sun = glam::Vec3::new(1.0, 0.0, 1.0).normalize();
    let sun_colour = 0.4;
    let n_dot_l = n.dot(sun).max(0.0);
    // the half angle per vertex, interpolated to the centre texel at
    // clip (0.125, -0.125) and renormalized
    let half = |p: glam::Vec3| ((eye - p).normalize() + sun).normalize();
    let [h0, h1, h2] = corners.map(|[x, y]| half(glam::Vec3::new(x, y, 0.5)));
    let (cx, cy) = (0.125f32, -0.125f32);
    let (b1, b2) = ((cx + 1.0) / 4.0, (cy + 1.0) / 4.0);
    let h = (h0 * (1.0 - b1 - b2) + h1 * b1 + h2 * b2).normalize();
    let strength = bilinear(&specularity_map(), (32, 256), 1, 0, unit(spec[3]), h.dot(n));
    let want: [f32; 3] = std::array::from_fn(|k| {
        let rgb =
            diffuse[k] * (lm[k] + sun_colour * n_dot_l) + sun_colour * unit(spec[k]) * strength;
        rgb * 255.0
    });
    eprintln!("got {px:?}, want {want:?} (weights {w:?}, N.L {n_dot_l}, strength {strength})");
    // the tilt is real: a flat normal would read byte 0's coefficient
    assert!(w[0] < 0.6 && w[1] + w[2] + w[3] > 0.4, "{w:?}");
    for k in 0..3 {
        assert!(
            (f32::from(px[k]) - want[k]).abs() <= 3.0,
            "{px:?} vs {want:?}"
        );
    }
}

/// `wc_l_sm_r0c0n0s0` against `lm_sun_r0c0n0s0_sm3.hlsl` (cod4-world.md
/// 9.6), without a reflection probe.
#[test]
fn cod4_normal_and_specular_mapped_surface_matches_the_hlsl() {
    let Some((device, queue)) = headless() else {
        eprintln!("no adapter; skipped");
        return;
    };
    let camera = camera_layout(&device);
    let (a, b) = ([90u8, 60, 40, 150], [120u8, 100, 70, 110]);
    let sun_dir = glam::Vec3::new(-0.65, 0.65, 0.33).normalize();
    let bsp = MapWorld {
        lightmap_basis: vec![LightmapBasis {
            coeffs: [
                a.repeat(512 * 512),
                b.repeat(512 * 512),
                vec![0; 4 * 512 * 512],
            ],
            sun: vec![204; 1024 * 1024],
        }],
        tangents: vec![[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]; 3],
        sun: Some(vcod_common::mapworld::MapSun {
            dir: sun_dir.to_array(),
            colour: [0.6, 0.5, 0.4],
        }),
        ..Default::default()
    };
    let (color, normal, spec) = (
        [153u8, 102, 51, 255],
        // x in alpha, y in green
        [128u8, 160, 128, 100],
        [200u8, 180, 160, 170],
    );
    let mut fs = Pk3Fs::empty();
    for (name, rgba) in [("c", color), ("n", normal), ("s", spec)] {
        fs.overlay(&format!("images/{name}.iwi"), flat_iwi(rgba));
    }
    let mut views = BundleViews {
        views: HashMap::new(),
        table: None,
        store: Default::default(),
        prefetched: None,
    };
    let mut tables = Tables::new(&device, &queue);
    let mut builder = Cod2Builder::new(&device, &queue, &mut tables, TARGET, &camera, &bsp);
    let bind_tex = |semantic, name: &str| vcod_common::material::TextureBinding {
        semantic,
        image: ImageRef::Path(format!("images/{name}.iwi")),
        filter: Default::default(),
    };
    let env = [0.25, 0.9, 3.0, 1.5];
    let sh = Material {
        phong: Some(PhongLit {
            specular: true,
            detail: false,
            alpha: false,
            detail_scale: [1.0, 1.0],
            cod4: Some(vcod_common::material::Cod4Lit {
                normal_map: true,
                env,
                light: vcod_common::material::Cod4Light::Lightmap,
                water_color: [0.0; 4],
                flag: false,
                sun_shadow: false,
                glass: false,
            }),
        }),
        textures: vec![
            bind_tex(TexSemantic::Color, "c"),
            bind_tex(TexSemantic::Normal, "n"),
            bind_tex(TexSemantic::Specular, "s"),
        ],
        ..Material::from_shader(&vcod_common::shader::Shader::default())
    };
    let bind = builder.bind(&fs, &mut views, ImageRule::FULL, &sh, 0, OPAQUE);
    let world = builder.finish(&tangent_stream(&bsp, 3));
    let rec = lit_records(&device, &queue, &mut tables);
    let vcolor = [255u8, 204, 255, 255];
    let corners = [[-1.0f32, -1.0], [3.0, -1.0], [-1.0, 3.0]];
    let verts: Vec<vcod_common::mapworld::DrawVert> = corners
        .map(|[x, y]| vcod_common::mapworld::DrawVert {
            pos: [x, y, 0.5],
            uv: [0.5, 0.5],
            lm_uv: [0.5, 0.5],
            normal: [0.0, 0.0, 1.0],
            color: vcolor,
        })
        .to_vec();
    let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let eye = glam::Vec3::new(0.4, -0.2, 3.0);
    let cam = camera_group(
        &device,
        &queue,
        &camera,
        &camera_bytes(glam::Mat4::IDENTITY, eye, None),
    );
    let px = centre_texel(&device, &queue, |pass| {
        pass.set_pipeline(world.pipeline(&bind, false));
        pass.set_bind_group(0, &cam, &[]);
        pass.set_bind_group(1, &tables.group, &[]);
        pass.set_vertex_buffer(0, vbuf.slice(..));
        pass.set_vertex_buffer(1, world.tangent_buf.slice(..));
        pass.draw(0..3, rec(&bind));
    });

    // the HLSL by hand
    let unit = |b: u8| f32::from(b) / 255.0;
    let dir = glam::Vec2::new(unit(a[3]) * 4.08 - 2.08, unit(b[3]) * 4.064_516 - 2.064_516);
    let nt = glam::Vec2::new(
        unit(normal[3]) * 4.08 - 2.08,
        unit(normal[1]) * 4.064_516 - 2.064_516,
    );
    let (rl, rn) = (
        1.0 / (dir.length_squared() + 1.0).sqrt(),
        1.0 / (nt.length_squared() + 1.0).sqrt(),
    );
    let cosine = fguard::clamp((dir.dot(nt) + 1.0) * rl * rn, 0.0, 1.0);
    let n = glam::Vec3::new(nt.x, nt.y, 1.0).normalize();
    let vis = unit(204);
    let sun_colour = [0.6f32, 0.5, 0.4];
    let n_dot_l = fguard::clamp(n.dot(sun_dir), 0.0, 1.0);
    // the centre texel at clip (0.125, -0.125), z 0.5
    let v = (glam::Vec3::new(0.125, -0.125, 0.5) - eye).normalize();
    let vn = v.dot(n);
    let r = v - 2.0 * vn * n;
    let power = (unit(spec[3]) * 9.377_518).exp2() + 7.0;
    let glint = fguard::clamp(((r.dot(sun_dir) - 0.99925) * power).exp(), 0.0, 1.0);
    let fresnel = env[0] + (env[1] - env[0]) * (1.0 - vn.abs()).powf(env[2]);
    let want: [f32; 3] = std::array::from_fn(|k| {
        let diffuse = unit(color[k]) * unit(vcolor[k]);
        let light = unit(a[k]) * rn + unit(b[k]) * cosine + vis * sun_colour[k] * n_dot_l;
        let specular = vis * glint * env[3] * sun_colour[k] * unit(spec[k]) * fresnel;
        (diffuse * light + specular) * 255.0
    });
    eprintln!("got {px:?}, want {want:?} (cos {cosine}, glint {glint}, fresnel {fresnel})");
    assert!(glint > 0.05, "{glint}");
    for k in 0..3 {
        assert!(
            (f32::from(px[k]) - want[k]).abs() <= 3.0,
            "{px:?} vs {want:?}"
        );
    }
}

/// Techniques 9 and 11, `lm_hsm_sun_r0c0_sm3.hlsl` and `lm_hsm_spot_r0c0_sm3.hlsl`
/// (cod4-world.md 3.6.2). At the shadow's edge part of the taps fall in it.
#[test]
fn cod4_floor_takes_the_shadow_maps_as_the_hlsl_does() {
    use crate::cod4_sunshadow::SunShadowPass;
    use vcod_cod4::sunshadow::{self, PARTITION, View};
    use vcod_common::mapworld::{
        MapSun, Model, ModelLightSource, SpotCasters, SunCaster, TriangleSoup,
    };
    use vcod_common::material::{Cod4Light, Cod4Lit};
    let Some((device, queue)) = headless() else {
        eprintln!("no adapter; skipped");
        return;
    };
    let camera = camera_layout(&device);
    let to_sun = glam::Vec3::new(0.3, 0.1, 1.0).normalize();
    let vert = |x: f32, y: f32, z: f32| vcod_common::mapworld::DrawVert {
        pos: [x, y, z],
        uv: [0.5, 0.5],
        lm_uv: [0.5, 0.5],
        normal: [0.0, 0.0, 1.0],
        color: [255; 4],
    };
    let quad = |x0: f32, x1: f32, z: f32| {
        [
            vert(x0, -512.0, z),
            vert(x1, -512.0, z),
            vert(x1, 512.0, z),
            vert(x0, 512.0, z),
        ]
    };
    let soup = |material: u16, first_vertex: u32| TriangleSoup {
        material,
        lightmap: 0,
        first_vertex,
        vertex_count: 4,
        index_count: 6,
        first_index: 0,
    };
    let caster = Some(SunCaster {
        alpha_test: false,
        image: String::new(),
    });
    let mut verts = quad(-512.0, 512.0, 0.0).to_vec();
    verts.extend(quad(-512.0, 0.0, 32.0));
    let spot = ModelLightSource {
        spot: true,
        can_shadow: true,
        origin: [38.4, 0.0, 160.0],
        inv_radius: 1.0 / 400.0,
        colour: [1.0; 3],
        dir: [0.0, 0.0, 1.0],
        spot_factors: [2.5, -1.75, 0.0],
        attenuation: vec![[255; 4]; 32],
    };
    let bsp = MapWorld {
        model_lights: vec![None, None, Some(spot.clone())],
        spot_casters: vec![
            SpotCasters::default(),
            SpotCasters::default(),
            SpotCasters {
                soups: vec![1],
                static_lods: Vec::new(),
            },
        ],
        lightmap_basis: vec![LightmapBasis {
            coeffs: [
                [0, 0, 0, 130].repeat(512 * 512),
                [0, 0, 0, 130].repeat(512 * 512),
                vec![0; 4 * 512 * 512],
            ],
            sun: vec![255; 1024 * 1024],
        }],
        tangents: vec![[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]; 8],
        sun: Some(MapSun {
            dir: to_sun.to_array(),
            colour: [0.5, 0.5, 0.5],
        }),
        soups: vec![soup(0, 0), soup(1, 4)],
        indices: vec![0, 1, 2, 0, 2, 3],
        verts: verts.clone(),
        sun_casters: vec![caster.clone(), caster],
        models: vec![Model {
            mins: [-512.0, -512.0, 0.0],
            maxs: [512.0, 512.0, 32.0],
            first_soup: 0,
            num_soups: 2,
            first_brush: 0,
            num_brushes: 0,
            partitions: (0, 0),
        }],
        ..Default::default()
    };
    let mut fs = Pk3Fs::empty();
    fs.overlay("images/c.iwi", flat_iwi([255; 4]));
    let mut views = BundleViews {
        views: HashMap::new(),
        table: None,
        store: Default::default(),
        prefetched: None,
    };
    let mut tables = Tables::new(&device, &queue);
    let mut builder = Cod2Builder::new(&device, &queue, &mut tables, TARGET, &camera, &bsp);
    let sh = Material {
        phong: Some(PhongLit {
            specular: false,
            detail: false,
            alpha: false,
            detail_scale: [1.0, 1.0],
            cod4: Some(Cod4Lit {
                normal_map: false,
                env: [0.0; 4],
                light: Cod4Light::Lightmap,
                water_color: [0.0; 4],
                flag: false,
                sun_shadow: true,
                glass: false,
            }),
        }),
        textures: vec![vcod_common::material::TextureBinding {
            semantic: TexSemantic::Color,
            image: ImageRef::Path("images/c.iwi".into()),
            filter: Default::default(),
        }],
        ..Material::from_shader(&vcod_common::shader::Shader::default())
    };
    let [bind, spot_bind] = [1u8, 2]
        .map(|light| builder.bind_in(&fs, &mut views, ImageRule::FULL, &sh, (0, 0, light), OPAQUE));
    let world = builder.finish(&tangent_stream(&bsp, verts.len()));
    let rec = lit_records(&device, &queue, &mut tables);
    let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let ibuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&[0u32, 1, 2, 0, 2, 3]),
        usage: wgpu::BufferUsages::INDEX,
    });
    let mut pass = SunShadowPass::new(&device, &queue, &tables.layout);
    let draws = std::cell::RefCell::new(crate::renderer::FrameDraws::new(&device, 64));
    let cf = crate::renderer::CastFrame {
        tables: &tables.group,
        records: &tables.ent_records,
        draws: &draws,
    };
    let casters = pass
        .casters(&device, &queue, &bsp, &[0, 0], |_, _| {
            unreachable!("no cut")
        })
        .expect("both soups cast");

    // eye 48 up, looking down 50 degrees toward `at` on the floor
    let proj = glam::camera::rh::proj::directx::perspective(
        80f32.to_radians(),
        1.0,
        crate::camera::Z_NEAR,
        60000.0,
    );
    // A card blends a compare's four tests in its own steps, on Apple's 1/32 off the exact mix.
    let slack = |vis: f32, full: f32| match vis {
        0.0 | 1.0 => 2.0,
        _ => 2.0 + 0.04 * full,
    };
    let mut seen = Vec::new();
    for at_x in [-60.0f32, 40.0, -16.55] {
        let at = glam::Vec3::new(at_x, 0.0, 0.0);
        let eye = at + glam::Vec3::new(40.0, 6.0, 48.0);
        let fwd = (at - eye).normalize();
        let view_proj = proj * glam::camera::rh::view::look_to_mat4(eye, fwd, glam::Vec3::Z);
        let mut enc = device.create_command_encoder(&Default::default());
        draws.borrow_mut().begin();
        pass.encode(
            &device,
            &queue,
            &mut enc,
            Some((&casters, &vbuf)),
            (None, &cf),
            (view_proj, eye, fwd, crate::camera::Z_NEAR),
            to_sun,
            &Default::default(),
        );
        pass.encode_spot(
            &device,
            &queue,
            &mut enc,
            Some((&casters, &vbuf)),
            (None, &cf),
            (&bsp.model_lights, &[false, false, true]),
            (eye, fwd, 1.0),
            &Default::default(),
        );
        // the atlas as written, whole (a depth copy takes no part): the
        // partitions, then the spot's tile
        let width = PARTITION + crate::cod4_spotshadow::TILE;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(width * PARTITION * 2 * 4),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: pass.atlas(),
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::DepthOnly,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: Some(2 * PARTITION),
                },
            },
            wgpu::Extent3d {
                width,
                height: 2 * PARTITION,
                depth_or_array_layers: 1,
            },
        );
        draws.borrow().flush(&queue);
        queue.submit([enc.finish()]);
        readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let atlas: Vec<f32> =
            bytemuck::cast_slice(&readback.slice(..).get_mapped_range().unwrap()).to_vec();
        // the same view again: the partitions' static layers come out
        // of their caches, the atlas bit for bit the same
        let redraws = pass.sun_redraws();
        let mut enc = device.create_command_encoder(&Default::default());
        draws.borrow_mut().begin();
        pass.encode(
            &device,
            &queue,
            &mut enc,
            Some((&casters, &vbuf)),
            (None, &cf),
            (view_proj, eye, fwd, crate::camera::Z_NEAR),
            to_sun,
            &Default::default(),
        );
        pass.encode_spot(
            &device,
            &queue,
            &mut enc,
            Some((&casters, &vbuf)),
            (None, &cf),
            (&bsp.model_lights, &[false, false, true]),
            (eye, fwd, 1.0),
            &Default::default(),
        );
        assert_eq!(pass.sun_redraws(), redraws, "a still view redrew");
        let first = atlas;
        let width = PARTITION + crate::cod4_spotshadow::TILE;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(width * PARTITION * 2 * 4),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: pass.atlas(),
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::DepthOnly,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: Some(2 * PARTITION),
                },
            },
            wgpu::Extent3d {
                width,
                height: 2 * PARTITION,
                depth_or_array_layers: 1,
            },
        );
        draws.borrow().flush(&queue);
        queue.submit([enc.finish()]);
        readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let atlas: Vec<f32> =
            bytemuck::cast_slice(&readback.slice(..).get_mapped_range().unwrap()).to_vec();
        assert!(first == atlas, "the cached atlas differs");

        let [open, shadowed] = [None, Some(&pass)].map(|maps| {
            let bytes = camera_bytes(view_proj, eye, None);
            camera_group_sun(&device, &queue, &camera, &bytes, maps)
        });
        let floor = |cam: &wgpu::BindGroup, bind: &LitBind| {
            centre_texel(&device, &queue, |p| {
                p.set_pipeline(world.pipeline(bind, false));
                p.set_bind_group(0, cam, &[]);
                p.set_bind_group(1, &tables.group, &[]);
                p.set_vertex_buffer(0, vbuf.slice(..));
                p.set_vertex_buffer(1, world.tangent_buf.slice(..));
                p.set_index_buffer(ibuf.slice(..), wgpu::IndexFormat::Uint32);
                p.draw_indexed(0..6, 0, rec(bind));
            })
        };
        let px = floor(&shadowed, &bind);

        // the centre texel's floor point, clip (0.125, -0.125)
        let inv = view_proj.inverse();
        let (a, b) = (
            inv.project_point3(glam::Vec3::new(0.125, -0.125, 0.0)),
            inv.project_point3(glam::Vec3::new(0.125, -0.125, 1.0)),
        );
        let p = a + (b - a) * (a.z / (a.z - b.z));
        let sh = sunshadow::setup(
            &View::of(view_proj, eye, fwd, crate::camera::Z_NEAR),
            to_sun,
            (
                glam::Vec3::new(-512.0, -512.0, 0.0),
                glam::Vec3::new(512.0, 512.0, 32.0),
            ),
            &Default::default(),
        );
        let s = sh.lookup * p.extend(1.0);
        let vis = sunshadow::visibility(&sh, s, 1.0, |x, y| atlas[(y * width + x) as usize]);
        let full = 0.5 * to_sun.z * 255.0;
        let want = vis * full;
        eprintln!("floor at {p}: lookup {s}, visibility {vis}, got {px:?}, want {want}");
        assert!(s.w < 0.75, "the near partition alone: {s}");
        for k in 0..3 {
            let off = (f32::from(px[k]) - want).abs();
            assert!(off <= slack(vis, full), "{px:?} vs {want}");
        }
        // technique 11's: the same test on the light's tile of its own map
        let v = crate::cod4_spotshadow::light_view(&spot, 0);
        let s = v.lookup * p.extend(1.0);
        let [a, b, c, d] = crate::cod4_spotshadow::PIXEL_ADJUST;
        let (xy, zw) = (glam::Vec2::new(a, b), glam::Vec2::new(c, d));
        let spot_vis = sunshadow::pcf(
            s.truncate().truncate() / s.w,
            s.z * v.inv_far,
            [xy, -xy, zw, -zw],
            glam::Vec2::new(512.0, 2048.0),
            |x, y| atlas[(y * width + PARTITION + x) as usize],
        );
        let (lit, px) = (floor(&open, &spot_bind), floor(&shadowed, &spot_bind));
        eprintln!("the spot's visibility {spot_vis}, got {px:?} of {lit:?}");
        assert!(lit[0] > 100, "{lit:?}");
        for k in 0..3 {
            let full = f32::from(lit[k]);
            let off = (f32::from(px[k]) - spot_vis * full).abs();
            assert!(
                off <= slack(spot_vis, full),
                "{px:?} vs {spot_vis} of {full}"
            );
        }
        seen.push([vis, spot_vis]);
    }
    // the slab shades its side of the floor and leaves the other lit,
    // and the taps part on its edge, between the quarters point taps give
    assert_eq!(&seen[..2], &[[0.0; 2], [1.0; 2]]);
    for part in seen[2].map(|vis| vis * 4.0) {
        assert!((part - part.round()).abs() > 0.3, "{seen:?}");
    }
}

/// Techniques 12 (omni), 10 (spot), 8 (sun) and 7 (none) against
/// `lm_*_r0c0_sm3.hlsl` (cod4-world.md 3.5).
#[test]
fn cod4_world_surface_takes_its_primary_light_as_the_hlsl_does() {
    use vcod_common::mapworld::{MapSun, ModelLightSource};
    use vcod_common::material::{Cod4Light, Cod4Lit};
    let Some((device, queue)) = headless() else {
        eprintln!("no adapter; skipped");
        return;
    };
    let camera = camera_layout(&device);
    let (a, b) = ([90u8, 60, 40, 150], [120u8, 100, 70, 110]);
    let sun_dir = glam::Vec3::new(-0.65, 0.65, 0.33).normalize();
    let sun_colour = [0.6f32, 0.5, 0.4];
    // the centre texel at clip (0.125, -0.125), z 0.5
    let p = glam::Vec3::new(0.125, -0.125, 0.5);
    let row: Vec<[u8; 4]> = (0..32u8)
        .map(|i| [250 - 6 * i, 240 - 4 * i, 230 - 7 * i, 255])
        .collect();
    let origin = p + glam::Vec3::new(20.0, -30.0, 25.0);
    let (outer, inner) = (0.9f32, 0.99f32);
    let scale = 1.0 / (inner - outer);
    let omni = ModelLightSource {
        spot: false,
        can_shadow: true,
        origin: origin.to_array(),
        inv_radius: 1.0 / 100.0,
        colour: [0.8, 0.6, 0.4],
        dir: (origin - p - glam::Vec3::new(15.0, 0.0, 0.0))
            .normalize()
            .to_array(),
        spot_factors: [scale, -scale * outer, 2.0],
        attenuation: row.clone(),
    };
    let spot = ModelLightSource {
        spot: true,
        can_shadow: true,
        ..omni.clone()
    };
    let bsp = MapWorld {
        lightmap_basis: vec![LightmapBasis {
            coeffs: [
                a.repeat(512 * 512),
                b.repeat(512 * 512),
                vec![0; 4 * 512 * 512],
            ],
            sun: vec![204; 1024 * 1024],
        }],
        tangents: vec![[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]; 3],
        model_lights: vec![None, None, Some(omni.clone()), Some(spot.clone())],
        sun: Some(MapSun {
            dir: sun_dir.to_array(),
            colour: sun_colour,
        }),
        ..Default::default()
    };
    let color = [153u8, 102, 51, 255];
    let mut fs = Pk3Fs::empty();
    fs.overlay("images/c.iwi", flat_iwi(color));
    let mut views = BundleViews {
        views: HashMap::new(),
        table: None,
        store: Default::default(),
        prefetched: None,
    };
    let mut tables = Tables::new(&device, &queue);
    let mut builder = Cod2Builder::new(&device, &queue, &mut tables, TARGET, &camera, &bsp);
    let sh = Material {
        phong: Some(PhongLit {
            specular: false,
            detail: false,
            alpha: false,
            detail_scale: [1.0, 1.0],
            cod4: Some(Cod4Lit {
                normal_map: false,
                env: [0.0; 4],
                light: Cod4Light::Lightmap,
                water_color: [0.0; 4],
                flag: false,
                sun_shadow: false,
                glass: false,
            }),
        }),
        textures: vec![vcod_common::material::TextureBinding {
            semantic: TexSemantic::Color,
            image: ImageRef::Path("images/c.iwi".into()),
            filter: Default::default(),
        }],
        ..Material::from_shader(&vcod_common::shader::Shader::default())
    };
    let binds = [0u8, 1, 2, 3]
        .map(|light| builder.bind_in(&fs, &mut views, ImageRule::FULL, &sh, (0, 0, light), OPAQUE));
    let world = builder.finish(&tangent_stream(&bsp, 3));
    let rec = lit_records(&device, &queue, &mut tables);
    let vcolor = [255u8, 204, 255, 255];
    let verts: Vec<vcod_common::mapworld::DrawVert> = [[-1.0f32, -1.0], [3.0, -1.0], [-1.0, 3.0]]
        .map(|[x, y]| vcod_common::mapworld::DrawVert {
            pos: [x, y, 0.5],
            uv: [0.5, 0.5],
            lm_uv: [0.5, 0.5],
            normal: [0.0, 0.0, 1.0],
            color: vcolor,
        })
        .to_vec();
    let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let cam = camera_group(
        &device,
        &queue,
        &camera,
        &camera_bytes(glam::Mat4::IDENTITY, glam::Vec3::new(0.4, -0.2, 3.0), None),
    );

    // the HLSL by hand
    let unit = |v: u8| f32::from(v) / 255.0;
    let dir = glam::Vec2::new(unit(a[3]) * 4.08 - 2.08, unit(b[3]) * 4.064_516 - 2.064_516);
    let cosine = fguard::clamp(1.0 / (dir.length_squared() + 1.0).sqrt(), 0.0, 1.0);
    let vis = unit(204);
    let n = glam::Vec3::Z;
    let lit = |k: usize, primary: f32| {
        let light = unit(a[k]) + unit(b[k]) * cosine + primary;
        unit(color[k]) * unit(vcolor[k]) * light * 255.0
    };
    let source = |l: &ModelLightSource, k: usize| {
        let lv = glam::Vec3::from(l.origin) - p;
        let ld = lv.normalize();
        let x = fguard::clamp(
            fguard::clamp(lv.length() * l.inv_radius, 0.0, 1.0) * 32.0 - 0.5,
            0.0,
            31.0,
        );
        let (i0, f) = (x.floor() as usize, x.fract());
        let i1 = (i0 + 1).min(31);
        let att = unit(row[i0][k]) * (1.0 - f) + unit(row[i1][k]) * f;
        let mut cone = 1.0;
        if l.spot {
            let s = fguard::clamp(
                ld.dot(glam::Vec3::from(l.dir)) * l.spot_factors[0] + l.spot_factors[1],
                0.0,
                1.0,
            );
            cone = if s <= 0.0 {
                0.0
            } else {
                s.powf(l.spot_factors[2])
            };
            assert!(cone > 0.05 && cone < 0.95, "{cone}");
        }
        vis * att * cone * l.colour[k] * fguard::clamp(n.dot(ld), 0.0, 1.0)
    };
    let wants: [[f32; 3]; 4] = [
        std::array::from_fn(|k| lit(k, 0.0)),
        std::array::from_fn(|k| {
            lit(
                k,
                vis * sun_colour[k] * fguard::clamp(n.dot(sun_dir), 0.0, 1.0),
            )
        }),
        std::array::from_fn(|k| lit(k, source(&omni, k))),
        std::array::from_fn(|k| lit(k, source(&spot, k))),
    ];
    for (bind, want) in binds.iter().zip(wants) {
        let px = centre_texel(&device, &queue, |pass| {
            pass.set_pipeline(world.pipeline(bind, false));
            pass.set_bind_group(0, &cam, &[]);
            pass.set_bind_group(1, &tables.group, &[]);
            pass.set_vertex_buffer(0, vbuf.slice(..));
            pass.set_vertex_buffer(1, world.tangent_buf.slice(..));
            pass.draw(0..3, rec(bind));
        });
        eprintln!("got {px:?}, want {want:?}");
        for k in 0..3 {
            assert!(
                (f32::from(px[k]) - want[k]).abs() <= 3.0,
                "{px:?} vs {want:?}"
            );
        }
    }
    // four groups: no light, the sun, the omni and the spot
    let mut groups: Vec<u32> = binds.iter().map(|b| b.lightmap).collect();
    groups.dedup();
    assert_eq!(groups.len(), 4);
}

/// `mc_l_sm_r0c0n0s0` and `mc_ambient_t0c0` (cod4-world.md 3.2, 3.5). The
/// neighbouring blocks are white, so a lookup that bleeds shows.
#[test]
fn cod4_model_shades_its_volume_block_as_the_hlsl_does() {
    use vcod_common::mapworld::{MapSun, ModelLightVolume};
    use vcod_common::material::{Cod4Light, Cod4Lit};
    let Some((device, queue)) = headless() else {
        eprintln!("no adapter; skipped");
        return;
    };
    let camera = camera_layout(&device);
    // a 256 x 4 slice, blocks 0 and 2 white, block 1 every texel apart
    let (w, h) = (256usize, 4usize);
    let mut rgba = vec![255u8; w * h * 4 * 4];
    let texel = |x: usize, y: usize, z: usize| -> [u8; 4] {
        [
            (20 + 30 * x + 9 * y + 3 * z) as u8,
            (200 - 25 * y - 7 * z - 2 * x) as u8,
            (40 + 35 * z + 5 * x + 11 * y) as u8,
            (60 + 40 * x + 10 * z) as u8,
        ]
    };
    for z in 0..4 {
        for y in 0..4 {
            for x in 0..4 {
                let at = 4 * ((z * h + y) * w + 4 + x);
                rgba[at..at + 4].copy_from_slice(&texel(x, y, z));
            }
        }
    }
    let sun_dir = glam::Vec3::new(0.3, -0.5, 0.8).normalize();
    let sun_colour = [0.7f32, 0.6, 0.5];
    // the probe: each face one colour on every level
    let face_colour = |f: usize| [30 + 8 * f as u8, 60 - 5 * f as u8, 20 + 6 * f as u8, 128];
    let probe = vcod_common::mapworld::ProbeCube {
        size: 4,
        faces: (0..6)
            .map(|f| {
                (0..3)
                    .map(|l| face_colour(f).repeat(16 >> (2 * l)))
                    .collect()
            })
            .collect(),
    };
    // an omni and a spot light near the centre texel (cod4-world.md 3.5)
    let p = glam::Vec3::new(0.125, -0.125, 0.5);
    let row: Vec<[u8; 4]> = (0..32u8)
        .map(|i| [250 - 6 * i, 240 - 4 * i, 230 - 7 * i, 255])
        .collect();
    let origin = p + glam::Vec3::new(20.0, -30.0, 25.0);
    let (outer, inner) = (0.9f32, 0.99f32);
    let scale = 1.0 / (inner - outer);
    let omni = vcod_common::mapworld::ModelLightSource {
        spot: false,
        can_shadow: true,
        origin: origin.to_array(),
        inv_radius: 1.0 / 100.0,
        colour: [0.8, 0.6, 0.4],
        dir: (origin - p - glam::Vec3::new(15.0, 0.0, 0.0))
            .normalize()
            .to_array(),
        spot_factors: [scale, -scale * outer, 2.0],
        attenuation: row.clone(),
    };
    let spot = vcod_common::mapworld::ModelLightSource {
        spot: true,
        can_shadow: true,
        ..omni.clone()
    };
    let bsp = MapWorld {
        model_lights: vec![None, None, Some(omni.clone()), Some(spot.clone())],
        reflection_probes: vec![probe],
        sun: Some(MapSun {
            dir: sun_dir.to_array(),
            colour: sun_colour,
        }),
        model_lighting: Some(ModelLightVolume {
            width: w as u32,
            height: h as u32,
            rgba,
        }),
        ..Default::default()
    };
    let (color, normal, spec) = (
        [153u8, 102, 51, 255],
        // x in alpha, y in green
        [128u8, 112, 128, 150],
        [200u8, 180, 160, 170],
    );
    let mut fs = Pk3Fs::empty();
    let clear = [color[0], color[1], color[2], 64];
    for (name, rgba) in [("c", color), ("n", normal), ("s", spec), ("g", clear)] {
        fs.overlay(&format!("images/{name}.iwi"), flat_iwi(rgba));
    }
    let mut views = BundleViews {
        views: HashMap::new(),
        table: None,
        store: Default::default(),
        prefetched: None,
    };
    let mut tables = Tables::new(&device, &queue);
    let mut b = Cod2Builder::new(&device, &queue, &mut tables, TARGET, &camera, &bsp);
    assert!(b.has_model_volume());
    let bind_tex = |semantic, name: &str| vcod_common::material::TextureBinding {
        semantic,
        image: ImageRef::Path(format!("images/{name}.iwi")),
        filter: Default::default(),
    };
    let env = [0.25, 0.9, 3.0, 1.5];
    let material = |name: &str, light, normal_map, specular| Material {
        name: name.into(),
        phong: Some(PhongLit {
            specular,
            detail: false,
            alpha: false,
            detail_scale: [1.0, 1.0],
            cod4: Some(Cod4Lit {
                normal_map,
                env,
                light,
                water_color: [0.0; 4],
                flag: false,
                sun_shadow: false,
                glass: false,
            }),
        }),
        textures: vec![
            bind_tex(TexSemantic::Color, "c"),
            bind_tex(TexSemantic::Normal, "n"),
            bind_tex(TexSemantic::Specular, "s"),
        ],
        ..Material::from_shader(&vcod_common::shader::Shader::default())
    };
    let lit = material("lit", Cod4Light::Grid, true, true);
    let amb = material("amb", Cod4Light::GridAmbient, false, false);
    let mut pane = lit.clone();
    pane.name = "pane".into();
    pane.textures[0] = bind_tex(TexSemantic::Color, "g");
    let phong = pane.phong.as_mut().unwrap();
    phong.alpha = true;
    phong.cod4.as_mut().unwrap().glass = true;
    assert!(draws_cod4_model(&lit, StageVariant::Opaque));
    assert!(!draws_lit(&lit, 0, 1, StageVariant::Opaque));
    let bl = b.bind_cod4_model(&fs, &mut views, ImageRule::FULL, &lit, (0, 1), OPAQUE);
    let ba = b.bind_cod4_model(&fs, &mut views, ImageRule::FULL, &amb, (0, 1), OPAQUE);
    let bo = b.bind_cod4_model(&fs, &mut views, ImageRule::FULL, &lit, (0, 2), OPAQUE);
    let bs = b.bind_cod4_model(&fs, &mut views, ImageRule::FULL, &lit, (0, 3), OPAQUE);
    let bp = b.bind_cod4_model(
        &fs,
        &mut views,
        ImageRule::FULL,
        &pane,
        (0, 1),
        DrawState {
            variant: StageVariant::Blend,
            ..OPAQUE
        },
    );
    // the ambient set keeps the sun whatever its batch's light
    let bao = b.bind_cod4_model(&fs, &mut views, ImageRule::FULL, &amb, (0, 2), OPAQUE);
    assert_eq!(bao.lightmap, ba.lightmap);
    assert_ne!(bo.lightmap, bl.lightmap);
    // index 0 is no primary light at all (technique 7), the sun's own
    // group not
    let bn0 = b.bind_cod4_model(&fs, &mut views, ImageRule::FULL, &lit, (0, 0), OPAQUE);
    assert_ne!(bn0.lightmap, bl.lightmap);
    assert_eq!((bl.entry, bl.lightmap), (LitEntry::Cod4Model, ba.lightmap));
    let (t, bn) = (
        glam::Vec3::new(0.8660254, 0.5, 0.0),
        glam::Vec3::new(-0.5, 0.8660254, 0.0),
    );
    let world = b.finish(&[[t.to_array(), bn.to_array()]; 3]);
    let rec = lit_records(&device, &queue, &mut tables);
    let vcolor = [255u8, 204, 255, 255];
    let base = [6.0 / 256.0, 2.0 / 4.0];
    let verts: Vec<vcod_common::mapworld::DrawVert> = [[-1.0f32, -1.0], [3.0, -1.0], [-1.0, 3.0]]
        .map(|[x, y]| vcod_common::mapworld::DrawVert {
            pos: [x, y, 0.5],
            uv: [0.5, 0.5],
            lm_uv: base,
            normal: [0.0, 0.0, 1.0],
            color: vcolor,
        })
        .to_vec();
    let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let unit = |b: u8| f32::from(b) / 255.0;
    let nt = glam::Vec2::new(
        unit(normal[3]) * 4.08 - 2.08,
        unit(normal[1]) * 4.064_516 - 2.064_516,
    );
    let n = (glam::Vec3::Z + nt.x * t + nt.y * bn).normalize();
    // the eye where the sun's reflection off the centre texel meets it
    let eye = p - 3.0 * (sun_dir - 2.0 * sun_dir.dot(n) * n).normalize();
    let cam = camera_group(
        &device,
        &queue,
        &camera,
        &camera_bytes(glam::Mat4::IDENTITY, eye, None),
    );
    let shade = |bind: LitBind| {
        centre_texel(&device, &queue, |pass| {
            pass.set_pipeline(world.pipeline(&bind, false));
            pass.set_bind_group(0, &cam, &[]);
            pass.set_bind_group(1, &tables.group, &[]);
            pass.set_vertex_buffer(0, vbuf.slice(..));
            pass.set_vertex_buffer(1, world.tangent_buf.slice(..));
            pass.draw(0..3, rec(&bind));
        })
    };

    // the HLSL by hand: the volume's linear filter in texels, centres
    // at i + 0.5, the block from x 4
    let volume = |p: glam::Vec3| -> [f32; 4] {
        let at = |x: i32, y: i32, z: i32| texel((x - 4) as usize, y as usize, z as usize);
        let q = p - 0.5;
        let (x0, y0, z0) = (q.x.floor(), q.y.floor(), q.z.floor());
        let f = q - glam::Vec3::new(x0, y0, z0);
        std::array::from_fn(|c| {
            let mut sum = 0.0;
            for (dx, dy, dz) in (0..8).map(|i| (i & 1, (i >> 1) & 1, i >> 2)) {
                let wt = [f.x, f.y, f.z]
                    .iter()
                    .zip([dx, dy, dz])
                    .map(|(&f, d)| if d == 1 { f } else { 1.0 - f })
                    .product::<f32>();
                let v = at(x0 as i32 + dx, y0 as i32 + dy, z0 as i32 + dz)[c];
                sum += wt * unit(v);
            }
            sum
        })
    };
    let centre = glam::Vec3::new(6.0, 2.0, 2.0);
    let diffuse: [f32; 3] = std::array::from_fn(|k| unit(color[k]) * unit(vcolor[k]));
    let ml = volume(centre + 1.5 * n / n.abs().max_element());
    let n_dot_l = fguard::clamp(n.dot(sun_dir), 0.0, 1.0);
    let v = (p - eye).normalize();
    let vn = v.dot(n);
    let r = v - 2.0 * vn * n;
    let power = (unit(spec[3]) * 9.377_518).exp2() + 7.0;
    let glint = fguard::clamp(((r.dot(sun_dir) - 0.99925) * power).exp(), 0.0, 1.0);
    let fresnel = env[0] + (env[1] - env[0]) * (1.0 - vn.abs()).powf(env[2]);
    // the cube's face along the reflection's longest axis, D3D's order
    let ar = r.abs();
    let face = if ar.x >= ar.y && ar.x >= ar.z {
        usize::from(r.x < 0.0)
    } else if ar.y >= ar.z {
        2 + usize::from(r.y < 0.0)
    } else {
        4 + usize::from(r.z < 0.0)
    };
    let pc = face_colour(face);
    // over black at a diffuse alpha
    let shaded = |a: f32| -> [f32; 3] {
        std::array::from_fn(|k| {
            let light = 2.0 * ml[k] + ml[3] * sun_colour[k] * n_dot_l;
            let reflected = ml[3] * glint * env[3] * sun_colour[k] + unit(pc[k]) * unit(pc[3]);
            let specular = reflected * unit(spec[k]) * fresnel;
            (diffuse[k] * a * light + specular) * 255.0
        })
    };
    let want = shaded(1.0);
    // clear glass keeps its reflection whole (cod4-world.md 8.1)
    let (pane, clear) = (shade(bp), shaded(unit(clear[3])));
    for k in 0..3 {
        assert!(
            (f32::from(pane[k]) - clear[k]).abs() <= 3.0,
            "glass: {pane:?} vs {clear:?}"
        );
    }
    assert!(glint > 0.05, "{glint}");
    let px = shade(bl);
    eprintln!(
        "lit: got {px:?}, want {want:?} (volume {ml:?}, N.L {n_dot_l}, glint {glint}, face {face})"
    );
    for k in 0..3 {
        assert!(
            (f32::from(px[k]) - want[k]).abs() <= 3.0,
            "{px:?} vs {want:?}"
        );
    }
    // the ambient set: the centre's eight inner texels, the sun whole
    let mc = volume(centre);
    let want: [f32; 3] = std::array::from_fn(|k| {
        (diffuse[k] * (2.0 * mc[k] + mc[3] * sun_colour[k]) * 255.0).min(255.0)
    });
    let px = shade(ba);
    eprintln!("ambient: got {px:?}, want {want:?} (volume {mc:?})");
    for k in 0..3 {
        assert!(
            (f32::from(px[k]) - want[k]).abs() <= 3.0,
            "{px:?} vs {want:?}"
        );
    }
    for (bind, l) in [(bo, &omni), (bs, &spot)] {
        let lv = glam::Vec3::from(l.origin) - p;
        let ld = lv.normalize();
        let x = fguard::clamp(
            fguard::clamp(lv.length() * l.inv_radius, 0.0, 1.0) * 32.0 - 0.5,
            0.0,
            31.0,
        );
        let (i0, f) = (x.floor() as usize, x.fract());
        let i1 = (i0 + 1).min(31);
        let mut cone = 1.0;
        if l.spot {
            let s = fguard::clamp(
                ld.dot(glam::Vec3::from(l.dir)) * l.spot_factors[0] + l.spot_factors[1],
                0.0,
                1.0,
            );
            cone = if s <= 0.0 {
                0.0
            } else {
                s.powf(l.spot_factors[2])
            };
            assert!(cone > 0.05 && cone < 0.95, "{cone}");
        }
        let n_dot_l = fguard::clamp(n.dot(ld), 0.0, 1.0);
        let glint = fguard::clamp(((r.dot(ld) - 0.99925) * power).exp(), 0.0, 1.0);
        let want: [f32; 3] = std::array::from_fn(|k| {
            let att = unit(row[i0][k]) * (1.0 - f) + unit(row[i1][k]) * f;
            let col = att * cone * l.colour[k];
            let light = 2.0 * ml[k] + ml[3] * col * n_dot_l;
            let reflected = ml[3] * glint * env[3] * col + unit(pc[k]) * unit(pc[3]);
            ((diffuse[k] * light + reflected * unit(spec[k]) * fresnel) * 255.0).min(255.0)
        });
        let px = shade(bind);
        eprintln!("spot {}: got {px:?}, want {want:?}", l.spot);
        for k in 0..3 {
            assert!(
                (f32::from(px[k]) - want[k]).abs() <= 3.0,
                "{px:?} vs {want:?}"
            );
        }
    }
}

/// `water_l_sun.hlsl` (cod4-world.md 9.8). The glint is next to nothing:
/// the fresnel to the 64th.
#[test]
fn cod4_water_shades_as_water_l_sun() {
    use vcod_common::mapworld::{MapSun, ProbeCube};
    use vcod_common::material::{Cod4Light, Cod4Lit};
    let Some((device, queue)) = headless() else {
        eprintln!("no adapter; skipped");
        return;
    };
    let camera = camera_layout(&device);
    let face_colour = |f: usize| [40 + 20 * f as u8, 90 - 9 * f as u8, 30 + 15 * f as u8, 150];
    let sun_dir = glam::Vec3::new(0.2, 0.3, 0.9).normalize();
    let sun_colour = [0.8f32, 0.7, 0.6];
    let bsp = MapWorld {
        reflection_probes: vec![ProbeCube {
            size: 2,
            faces: (0..6)
                .map(|f| {
                    (0..2)
                        .map(|l| face_colour(f).repeat(4 >> (2 * l)))
                        .collect()
                })
                .collect(),
        }],
        sun: Some(MapSun {
            dir: sun_dir.to_array(),
            colour: sun_colour,
        }),
        // a second material's stored spectrum: one wave on a 4 x 4
        waters: vec![(
            "sim".into(),
            vcod_common::mapworld::WaterSpectrum {
                width: 4,
                h0: (0..16)
                    .map(|i| if i == 5 { [9.0, 5.0] } else { [0.0; 2] })
                    .collect(),
                omega: (0..16).map(|i| if i == 5 { 3.3 } else { 0.0 }).collect(),
            },
        )],
        ..Default::default()
    };
    // red heights over a 4 x 4, B G R A as the iwi stores them
    let red = |x: usize, y: usize| (30 + 50 * x + 13 * y + 7 * (x * y)) as u8;
    let mut iwi = b"IWi".to_vec();
    iwi.extend([5, 1, 0x3]);
    iwi.extend([4u16, 4, 1].iter().flat_map(|v| v.to_le_bytes()));
    iwi.extend([0u8; 16]);
    for y in 0..4 {
        for x in 0..4 {
            iwi.extend([128, 128, red(x, y), 255]);
        }
    }
    let mut fs = Pk3Fs::empty();
    fs.overlay("images/w.iwi", iwi);
    let mut views = BundleViews {
        views: HashMap::new(),
        table: None,
        store: Default::default(),
        prefetched: None,
    };
    let mut tables = Tables::new(&device, &queue);
    let mut b = Cod2Builder::new(&device, &queue, &mut tables, TARGET, &camera, &bsp);
    let env = [0.2, 0.8, 2.0, 2.5];
    let water_color = [0.4, 0.35, 0.3, 1.0];
    let sh = Material {
        phong: Some(PhongLit {
            specular: true,
            detail: false,
            alpha: true,
            detail_scale: [1.0, 1.0],
            cod4: Some(Cod4Lit {
                normal_map: true,
                env,
                light: Cod4Light::Water,
                water_color,
                flag: false,
                sun_shadow: false,
                glass: false,
            }),
        }),
        textures: vec![vcod_common::material::TextureBinding {
            semantic: TexSemantic::Normal,
            image: ImageRef::Path("images/w.iwi".into()),
            filter: Default::default(),
        }],
        ..Material::from_shader(&vcod_common::shader::Shader::default())
    };
    assert!(draws_cod4_water(&sh, StageVariant::Opaque));
    assert!(!draws_cod4_model(&sh, StageVariant::Opaque));
    assert!(!draws_lit(&sh, 0, 1, StageVariant::Opaque));
    let bind = b.bind_cod4_water(&fs, &mut views, ImageRule::FULL, &sh, 0, OPAQUE);
    let sim = Material {
        name: "sim".into(),
        ..sh.clone()
    };
    let sim_bind = b.bind_cod4_water(&fs, &mut views, ImageRule::FULL, &sim, 0, OPAQUE);
    assert_ne!(sim_bind.material, bind.material);
    let mut world = b.finish(&tangent_stream(&bsp, 3));
    let rec = lit_records(&device, &queue, &mut tables);
    // the spectrum's height map is made and runs on the view's time
    assert_eq!(world.cod4_waters.len(), 1);
    world.cod4_waters[0].update(&queue, &tables.images, 2.5);
    let (uv, alpha) = ([0.3f32, 0.55], 200u8);
    let verts: Vec<vcod_common::mapworld::DrawVert> = [[-1.0f32, -1.0], [3.0, -1.0], [-1.0, 3.0]]
        .map(|[x, y]| vcod_common::mapworld::DrawVert {
            pos: [x, y, 0.5],
            uv,
            lm_uv: [0.0; 2],
            normal: [0.0, 0.0, 1.0],
            color: [255, 255, 255, alpha],
        })
        .to_vec();
    let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let eye = glam::Vec3::new(-0.6, 0.9, 2.5);
    let cam = camera_group(
        &device,
        &queue,
        &camera,
        &camera_bytes(glam::Mat4::IDENTITY, eye, None),
    );
    let px = centre_texel(&device, &queue, |pass| {
        pass.set_pipeline(world.pipeline(&bind, false));
        pass.set_bind_group(0, &cam, &[]);
        pass.set_bind_group(1, &tables.group, &[]);
        pass.set_vertex_buffer(0, vbuf.slice(..));
        pass.set_vertex_buffer(1, world.tangent_buf.slice(..));
        pass.draw(0..3, rec(&bind));
    });

    // the HLSL by hand: the test sampler clamps to the edge
    let tex: Vec<u8> = (0..16).flat_map(|i| [red(i % 4, i / 4), 0, 0, 0]).collect();
    let height = |u: f32, v: f32| bilinear(&tex, (4, 4), 4, 0, u, v);
    let octaves = |u: f32, v: f32| {
        (0..3)
            .map(|i| height(u * 3.7f32.powi(i), v * 3.7f32.powi(i)) * 0.6f32.powi(i))
            .sum::<f32>()
    };
    let unit = |b: u8| f32::from(b) / 255.0;
    let v = (glam::Vec3::new(0.125, -0.125, 0.5) - eye).normalize();
    let lift = 0.5 - height(0.5 * uv[0], 0.5 * uv[1]);
    let (u0, v0) = (
        uv[0] + lift * v.x * 0.0234375,
        uv[1] + lift * v.y * 0.0234375,
    );
    let h0 = octaves(u0, v0);
    let n = glam::Vec3::new(
        octaves(u0 + 1.0 / 256.0, v0) - h0,
        octaves(u0, v0 + 1.0 / 256.0) - h0,
        1.0,
    )
    .normalize();
    let vn = v.dot(n);
    let r = v - 2.0 * vn * n;
    let q = glam::Vec3::new(r.x, r.y, r.z.abs());
    let aq = q.abs();
    let face = if aq.x >= aq.y && aq.x >= aq.z {
        usize::from(q.x < 0.0)
    } else if aq.y >= aq.z {
        2 + usize::from(q.y < 0.0)
    } else {
        4
    };
    let pc = face_colour(face);
    let fresnel = fguard::clamp(
        env[0] + (env[1] - env[0]) * (1.0 - vn.abs()).powf(env[2]),
        0.0,
        1.0,
    );
    let glint = (fresnel * (r.dot(sun_dir) + 0.00075).max(0.0)).powf(64.0);
    let want: [f32; 3] = std::array::from_fn(|k| {
        let reflected = (unit(pc[k]) * unit(pc[3]) * 4.0).min(1.0);
        let base = water_color[k] * n.z;
        let rgb = base + (reflected - base) * fresnel + glint * sun_colour[k] * env[3];
        rgb * 255.0
    });
    eprintln!(
        "got {px:?}, want {want:?} (normal {n}, face {face}, fresnel {fresnel}, glint {glint})"
    );
    assert!(n.x > 1e-3, "the heights tilt the normal: {n}");
    for k in 0..3 {
        assert!(
            (f32::from(px[k]) - want[k]).abs() <= 3.0,
            "{px:?} vs {want:?}"
        );
    }
    assert_eq!(px[3], alpha);
}

/// `lprobe_smc_s` against `lib/lightprobe_sm.hlsl` (cod2-materials.md 9.6).
/// The neighbouring blocks are bright, so a lookup that bleeds shows.
#[test]
fn static_model_shades_its_cached_block_as_the_hlsl_does() {
    use crate::cod2_light::SmodelCache;
    use vcod_cod2::lightgrid::{self, GridSample};
    let Some((device, queue)) = headless() else {
        eprintln!("no adapter; skipped");
        return;
    };
    let camera = camera_layout(&device);
    let bsp = MapWorld {
            lightmap_basis: vec![LightmapBasis {
                coeffs: [[0u8; 4]; 3].map(|c| c.repeat(512 * 512)),
                sun: vec![0; 1024 * 1024],
            }],
            entities: "{\n\"classname\" \"worldspawn\"\n\"sundirection\" \"-45 0 0\"\n\"sunlight\" \"0.8\"\n\"suncolor\" \"1 1 1\"\n}\n".into(),
            ..Default::default()
        };
    // eight different corners per channel, the sun 60 percent visible
    let lit = GridSample {
        rgb: [
            [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8],
            [0.8, 0.1, 0.6, 0.2, 0.4, 0.3, 0.5, 0.7],
            [0.3, 0.3, 0.9, 0.1, 0.2, 0.6, 0.4, 0.5],
        ],
        sun: 0.6,
    };
    let bright = GridSample {
        rgb: [[1.0; 8]; 3],
        sun: 1.0,
    };
    let cache = SmodelCache::of(&[Some(bright), Some(lit), Some(bright)]);
    let (color, normal, spec) = (
        [153u8, 102, 51, 255],
        // x 0.75 in alpha, y 0.375 in green
        [128u8, 96, 128, 191],
        [128u8, 160, 96, 128],
    );
    let mut fs = Pk3Fs::empty();
    for (name, rgba) in [("c", color), ("n", normal), ("s", spec)] {
        fs.overlay(&format!("images/{name}.iwi"), flat_iwi(rgba));
    }
    let mut views = BundleViews {
        views: HashMap::new(),
        table: None,
        store: Default::default(),
        prefetched: None,
    };
    let mut tables = Tables::new(&device, &queue);
    let mut b = Cod2Builder::new(&device, &queue, &mut tables, TARGET, &camera, &bsp);
    b.set_smodel_cache(&cache);
    let bind_tex = |semantic, name: &str| vcod_common::material::TextureBinding {
        semantic,
        image: ImageRef::Path(format!("images/{name}.iwi")),
        filter: Default::default(),
    };
    let sm = vcod_common::material::ProbeLit {
        specular: true,
        alpha: false,
        detail: false,
        scroll: false,
        flag: false,
        detail_scale: [1.0, 1.0],
    };
    let sh = Material {
        model_light: ModelLight::Probe,
        smodel: Some(sm),
        textures: vec![
            bind_tex(TexSemantic::Color, "c"),
            bind_tex(TexSemantic::Normal, "n"),
            bind_tex(TexSemantic::Specular, "s"),
        ],
        ..Material::from_shader(&vcod_common::shader::Shader::default())
    };
    assert!(draws_smodel(&sh, StageVariant::Opaque));
    assert!(!draws_smodel(&sh, StageVariant::AdditiveFixed));
    let bind = b.bind_smodel(&fs, &mut views, ImageRule::FULL, &sh, OPAQUE);
    assert_eq!(bind.entry, LitEntry::Smodel);
    // `ambient_*`: the corners' mean and the whole sun, whatever the normal
    let ambient = Material {
        name: "ambient".into(),
        model_light: ModelLight::Ambient,
        smodel: Some(vcod_common::material::ProbeLit {
            specular: false,
            ..sm
        }),
        ..sh.clone()
    };
    let ambient = b.bind_smodel(&fs, &mut views, ImageRule::FULL, &ambient, OPAQUE);
    // a prop's frame: normal up, tangent along +x turned 30 degrees
    // about z, binormal across it
    let (t, bn) = (
        glam::Vec3::new(0.8660254, 0.5, 0.0),
        glam::Vec3::new(-0.5, 0.8660254, 0.0),
    );
    let world = b.finish(&[[t.to_array(), bn.to_array()]; 3]);
    let rec = lit_records(&device, &queue, &mut tables);
    let vcolor = [255u8, 204, 255, 255];
    let corners = [[-1.0f32, -1.0], [3.0, -1.0], [-1.0, 3.0]];
    let base = cache.centre(1);
    let verts: Vec<vcod_common::mapworld::DrawVert> = corners
        .map(|[x, y]| vcod_common::mapworld::DrawVert {
            pos: [x, y, 0.5],
            uv: [0.5, 0.5],
            lm_uv: base,
            normal: [0.0, 0.0, 1.0],
            color: vcolor,
        })
        .to_vec();
    let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let eye = glam::Vec3::new(0.0, 0.0, 10.0);
    let cam = camera_group(
        &device,
        &queue,
        &camera,
        &camera_bytes(glam::Mat4::IDENTITY, eye, None),
    );
    let [px, ambient_px] = [bind, ambient].map(|bind| {
        centre_texel(&device, &queue, |pass| {
            pass.set_pipeline(world.pipeline(&bind, false));
            pass.set_bind_group(0, &cam, &[]);
            pass.set_bind_group(1, &tables.group, &[]);
            pass.set_vertex_buffer(0, vbuf.slice(..));
            pass.set_vertex_buffer(1, world.tangent_buf.slice(..));
            pass.draw(0..3, rec(&bind));
        })
    });

    // the HLSL by hand: the cache holds bytes, the lookup weights its
    // corners linearly
    let unit = |b: u8| f32::from(b) / 255.0;
    let diffuse: [f32; 3] = std::array::from_fn(|k| unit(color[k]) * unit(vcolor[k]));
    let (nx, ny) = (unit(normal[3]), unit(normal[1]));
    let up = glam::Vec3::Z;
    let n = (up + (2.0 * nx - 1.0) * t + (2.0 * ny - 1.0) * bn).normalize();
    let w = lightgrid::static_weights(n);
    let texel = |j: usize| crate::cod2_light::smodel_texel(&lit, j);
    let probe: [f32; 3] =
        std::array::from_fn(|k| (0..8).map(|j| unit(texel(j)[k]) * w[j]).sum::<f32>());
    let vis = unit(texel(0)[3]);
    let sun = glam::Vec3::new(1.0, 0.0, 1.0).normalize();
    let sun_colour = 0.4;
    let n_dot_l = n.dot(sun).max(0.0);
    let half = |p: glam::Vec3| ((eye - p).normalize() + sun).normalize();
    let [h0, h1, h2] = corners.map(|[x, y]| half(glam::Vec3::new(x, y, 0.5)));
    let (cx, cy) = (0.125f32, -0.125f32);
    let (b1, b2) = ((cx + 1.0) / 4.0, (cy + 1.0) / 4.0);
    let h = (h0 * (1.0 - b1 - b2) + h1 * b1 + h2 * b2).normalize();
    let strength = bilinear(&specularity_map(), (32, 256), 1, 0, unit(spec[3]), h.dot(n));
    let spec_vis = 0.3 + 0.7 * vis;
    let want: [f32; 3] = std::array::from_fn(|k| {
        let rgb = diffuse[k] * (probe[k] + vis * sun_colour * n_dot_l)
            + spec_vis * sun_colour * unit(spec[k]) * strength;
        rgb * 255.0
    });
    eprintln!("got {px:?}, want {want:?} (weights {w:?}, N.L {n_dot_l}, strength {strength})");
    // the tilt spreads the weight over several corners
    assert!(w.iter().filter(|&&x| x > 0.05).count() >= 3, "{w:?}");
    let ambient_want: [f32; 3] = std::array::from_fn(|k| {
        let mean = (0..8).map(|j| unit(texel(j)[k])).sum::<f32>() / 8.0;
        diffuse[k] * (mean + vis * sun_colour) * 255.0
    });
    for (px, want) in [(px, want), (ambient_px, ambient_want)] {
        for k in 0..3 {
            assert!(
                (f32::from(px[k]) - want[k]).abs() <= 2.0,
                "{px:?} vs {want:?}"
            );
        }
    }
}

/// Looking down +x reads face 0, +y face 2, -z face 5.
#[test]
fn sky_cube_reads_the_face_the_view_looks_at() {
    let Some((device, queue)) = headless() else {
        eprintln!("no adapter; skipped");
        return;
    };
    let faces: Vec<Image> = (0..6u8)
        .map(|f| Image {
            width: 4,
            height: 4,
            data: ImageData::Rgba8([f * 40, 0, 0, 255].repeat(16)),
        })
        .collect();
    let view = upload_cube(&device, &queue, "test cube", &faces, &[]).unwrap();
    let camera = camera_layout(&device);
    let tex = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[gpu_util::texture_float(0, wgpu::TextureViewDimension::Cube)],
    });
    let pipeline = make_sky_pipeline(&device, TARGET, &camera, &tex);
    let cube_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &tex,
        entries: &[tex_entry(0, &view)],
    });
    let size = sky::box_size(Z_FAR, Z_NEAR);
    let mut verts = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    for axis in 0..6 {
        let side = sky::box_side(axis, size);
        indices.extend(side.indices.iter().map(|&i| i + verts.len() as u32));
        verts.extend(side.verts);
    }
    let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let ibuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    // yaw and pitch in degrees, `camera::basis`'s (a positive pitch
    // looks up)
    for (yaw, pitch, face) in [
        (0.0, 0.0, 0u8),
        (180.0, 0.0, 1),
        (90.0, 0.0, 2),
        (-90.0, 0.0, 3),
        (0.0, 89.0, 4),
        (0.0, -89.0, 5),
    ] {
        let (y, p) = (f32::to_radians(yaw), f32::to_radians(pitch));
        // off the box at the origin: the box has to follow the eye
        let eye = glam::Vec3::splat(1.0e5);
        let vp = crate::camera::view_proj_from(eye, y, p, 0.0, 90.0, 1.0);
        let cam = camera_group(&device, &queue, &camera, &camera_bytes(vp, eye, None));
        let px = centre_texel(&device, &queue, |pass| {
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &cam, &[]);
            pass.set_bind_group(1, &cube_bg, &[]);
            pass.set_vertex_buffer(0, vbuf.slice(..));
            pass.set_index_buffer(ibuf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..indices.len() as u32, 0, 0..1);
        });
        assert_eq!(px[0], face * 40, "yaw {yaw} pitch {pitch}: {px:?}");
    }
}

#[test]
fn toujane_draws_lit_and_has_a_cube_sky() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let lib = vcod_cod2::materials::load_lib(&fs).unwrap();
    let data = fs.read("maps/mp/mp_toujane.d3dbsp").unwrap();
    let bsp = vcod_cod2::world::from_bytes(&data).unwrap();
    assert_eq!(bsp.lightmap_basis.len(), bsp.lightmaps.len());
    let (mut lit, mut lightmapped) = (0usize, 0usize);
    let mut sky = None;
    for s in &bsp.soups {
        let name = &bsp.materials[s.material as usize].name;
        let Some(sh) = lib.get(name) else { continue };
        if sh.sky.is_some() {
            sky = sh.sky.clone();
        }
        if s.lightmap == NO_LIGHTMAP || sh.stages.is_empty() {
            continue;
        }
        lightmapped += usize::from(s.index_count);
        let v = super::super::stage_draw_facts(sh, 0).unwrap().variant;
        if draws_lit(sh, s.lightmap, bsp.lightmap_basis.len(), v) {
            lit += usize::from(s.index_count);
        }
    }
    assert!(lit * 10 > lightmapped * 7, "{lit} of {lightmapped}");
    let sky = sky.expect("toujane has a sky");
    let faces = load_cube_faces(&fs, &sky.env).expect("the cube loads");
    assert_eq!(faces.len(), 6);
    assert!(faces.iter().all(|f| f.width == faces[0].width));
}

#[test]
fn stage_variant_order_is_the_discriminant_order() {
    for (i, v) in super::super::STAGE_VARIANT_ORDER.iter().enumerate() {
        assert_eq!(*v as usize, i, "{v:?}");
    }
}

/// A world material as `vcod_cod2::materials::compile` builds it for
/// `technique` under the pass bits `bits` and `sort_key`, colour map
/// white (no textures).
fn compiled(technique: &str, bits: [u32; 2], sort_key: u8) -> Material {
    use vcod_cod2::material::{MaterialFile, TechniqueType};
    use vcod_cod2::materials::{LitPass, compile};
    let file = MaterialFile {
        name: technique.into(),
        ref_image_name: String::new(),
        hash_index: 0,
        sorted_index: 0,
        game_flags: 3,
        sort_key,
        atlas_rows: 1,
        atlas_columns: 1,
        max_deform_move: 0.0,
        deform_flags: 0,
        usage: 0,
        tool_flags: 0,
        locale: 0,
        auto_tex_scale: [0; 2],
        tess_size: 0.0,
        surface_flags: 0,
        contents: 1,
        state_bits: bits,
        technique_set: String::new(),
        textures: Vec::new(),
        constants: Vec::new(),
    };
    let ty = if technique.starts_with("lmap") {
        TechniqueType::LightmapNoFog
    } else {
        TechniqueType::EmissiveNoFog
    };
    let pass = LitPass {
        ty,
        technique: technique.into(),
        bits,
        fogs: bits[0] & vcod_cod2::materials::FOG_BIT != 0,
    };
    compile(&file, Some(&pass), &mut Default::default()).0
}

/// `lmap_a` over a lit base, and `vertcol_mul` (mul.hlsl). Under lavapipe
/// set `GALLIVM_PERF=nopt`, or llvmpipe spends minutes on shader.wgsl.
#[test]
fn blend_layers_weigh_by_vertex_alpha_and_decals_multiply() {
    let Some((device, queue)) = headless() else {
        eprintln!("no adapter; skipped");
        return;
    };
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let camera = camera_layout(&device);
    // every coefficient 200 and no sun: a white surface lights to 200
    let bsp = MapWorld {
        lightmap_basis: vec![LightmapBasis {
            coeffs: std::array::from_fn(|_| vec![200; 512 * 512 * 4]),
            sun: vec![0; 1024 * 1024],
        }],
        tangents: vec![[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]; 3],
        ..Default::default()
    };
    let fs = Pk3Fs::empty();
    let mut views = BundleViews {
        views: HashMap::new(),
        table: None,
        store: Default::default(),
        prefetched: None,
    };
    // stock words (cod2-materials.md 3, 6); the bit 0x20000000 fogs the first and the last
    let base = compiled("lmap", [0x2812_8812, 0x0000_0005], 3);
    let layer = compiled("lmap_a", [0x0812_9965, 0x0000_0014], 8);
    let decal = compiled("vertcol_mul", [0x2812_8931, 0x0000_0014], 11);
    let facts = |sh: &Material| super::super::stage_draw_facts(sh, 0).unwrap();
    assert_eq!(facts(&base).variant, StageVariant::Opaque);
    assert_eq!(facts(&layer).variant, StageVariant::Blend);
    assert!(layer.phong.is_some_and(|p| p.alpha));
    assert_eq!(facts(&decal).variant, StageVariant::Multiply);
    assert!(base.sort < layer.sort && layer.sort < decal.sort);

    let mut tables = Tables::new(&device, &queue);
    let mut b = Cod2Builder::new(&device, &queue, &mut tables, TARGET, &camera, &bsp);
    let base_bind = b.bind(&fs, &mut views, ImageRule::FULL, &base, 0, facts(&base));
    assert!(draws_lit(&layer, 0, b.page_count(), facts(&layer).variant));
    let layer_bind = b.bind(&fs, &mut views, ImageRule::FULL, &layer, 0, facts(&layer));
    // the same two as CoD4's `wc_l_sm_r0c0` and `_b0c0`
    let mut bind4 = |sh: &Material| {
        let cod4 = Some(vcod_common::material::Cod4Lit {
            normal_map: false,
            env: [0.0; 4],
            light: Cod4Light::Lightmap,
            water_color: [0.0; 4],
            flag: false,
            sun_shadow: false,
            glass: false,
        });
        let sh = Material {
            name: format!("{} cod4", sh.name),
            phong: sh.phong.map(|p| PhongLit { cod4, ..p }),
            ..sh.clone()
        };
        b.bind(&fs, &mut views, ImageRule::FULL, &sh, 0, facts(&sh))
    };
    let (base4, layer4) = (bind4(&base), bind4(&layer));
    let world = b.finish(&tangent_stream(&bsp, 3));
    let rec = lit_records(&device, &queue, &mut tables);

    // the decal through the renderer's own stage pipeline and groups
    let material_layout = super::super::material_layout(&device);
    let stage_layout = super::super::stage_layout(&device);
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(super::super::WORLD_WGSL.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&camera), Some(&material_layout), Some(&stage_layout)],
        immediate_size: 0,
    });
    let white = super::super::upload_rgba(&device, &queue, "white", 1, 1, &[255; 4]);
    let page = crate::lightmap_blocks::LightmapPage {
        view: white.clone(),
        edges: crate::lightmap_blocks::upload_edges(&device, &queue, "edges", 1, &[[0; 4]]),
    };
    let lm_sampler = device.create_sampler(&Default::default());
    let decal_stages = [0, 1].map(|si| {
        let state = super::super::stage_draw_facts(&decal, si).unwrap();
        let (fs_entry, blend, depth_write) = super::super::stage_variant_state(state.variant);
        let decal_pipeline = super::super::scene_pipeline(
            &device,
            &shader,
            TARGET,
            "test multiply",
            &layout,
            ("vs_stage", fs_entry),
            state.offset.map_or_else(Default::default, depth_bias),
            false,
            blend,
            depth_write,
            wgpu::CompareFunction::LessEqual,
            (!state.two_sided).then_some(wgpu::Face::Back),
        );
        let params = super::super::stage_params(&decal, si, 0.0).unwrap();
        let params_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::bytes_of(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let (mat_bg, stage_bg) = super::super::stage_bind_groups(
            &device,
            &queue,
            &fs,
            &material_layout,
            &stage_layout,
            &params_buf,
            super::super::STAGE_PARAMS_SIZE,
            &white,
            &page,
            &lm_sampler,
            &mut views,
            ImageRule::FULL,
            &decal.stages[si],
        );
        (decal_pipeline, mat_bg, stage_bg)
    });

    let tri = |z: f32, rgba: [u8; 4]| {
        let verts: Vec<vcod_common::mapworld::DrawVert> =
                // clockwise on screen: the map's front face
                [[-1.0, -1.0], [-1.0, 3.0], [3.0, -1.0]]
                    .map(|[x, y]| vcod_common::mapworld::DrawVert {
                        pos: [x, y, z],
                        uv: [0.5, 0.5],
                        lm_uv: [0.5, 0.5],
                        normal: [0.0, 0.0, 1.0],
                        color: rgba,
                    })
                    .to_vec();
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&verts),
            usage: wgpu::BufferUsages::VERTEX,
        })
    };
    let eye = glam::Vec3::new(0.0, 0.0, 10.0);
    // 9.5 units to the middle: 35% fog
    let fog = [0.4, 0.6, 0.2];
    let [cam, fogged] = [None, Some((fog, 0.04535))].map(|f| {
        let bytes = camera_bytes(glam::Mat4::IDENTITY, eye, f);
        camera_group(&device, &queue, &camera, &bytes)
    });
    // at half its radius over the middle: falloff 0.5
    let [lamp, bright] = [0.2, 1.0].map(|c| {
        let light = SceneLight {
            origin: glam::Vec3::new(0.0, 0.0, 50.5),
            color: glam::Vec3::splat(c),
            intensity: 100.0,
        };
        let points = crate::cod2_light::point_lights(&[], &[light]);
        let mut bytes = camera_bytes(glam::Mat4::IDENTITY, eye, None);
        bytes[52 * 4..].copy_from_slice(bytemuck::cast_slice(points.as_flattened()));
        camera_group(&device, &queue, &camera, &bytes)
    });
    let lit_draw = |pass: &mut wgpu::RenderPass<'_>,
                    cam: &wgpu::BindGroup,
                    bind: LitBind,
                    vbuf: &wgpu::Buffer| {
        pass.set_pipeline(world.pipeline(&bind, false));
        pass.set_bind_group(0, cam, &[]);
        pass.set_bind_group(1, &tables.group, &[]);
        pass.set_vertex_buffer(0, vbuf.slice(..));
        pass.set_vertex_buffer(1, world.tangent_buf.slice(..));
        pass.draw(0..3, rec(&bind));
    };
    let close = |px: [u8; 4], want: [f32; 3]| {
        for k in 0..3 {
            assert!(
                (f32::from(px[k]) - want[k]).abs() <= 3.0,
                "{px:?} vs {want:?}"
            );
        }
    };
    let red = tri(0.5, [255, 0, 0, 255]);
    // half a polygon offset 1 behind the wall (cod2-materials.md 3.1)
    let behind = 0.5 + 0.5 / 65536.0;
    // the layer's own colour is green; its vertex alpha is its weight
    for (a, want) in [
        (0u8, [200.0, 0.0, 0.0]),
        (255, [0.0, 200.0, 0.0]),
        (102, [120.0, 80.0, 0.0]),
    ] {
        let green = tri(behind, [0, 255, 0, a]);
        // a light adds 25.5 to the base whatever the layer hides of it
        let under_lamp = [want[0] + 25.5, want[1] + f32::from(a) * 0.1, 0.0];
        for (cam, want) in [(&cam, want), (&lamp, under_lamp)] {
            let px = centre_texel(&device, &queue, |pass| {
                lit_draw(pass, cam, base_bind, &red);
                lit_draw(pass, cam, layer_bind, &green);
                pass.set_pipeline(world.points_pipeline(&base_bind).unwrap());
                pass.set_vertex_buffer(0, red.slice(..));
                pass.draw(0..3, rec(&base_bind));
            });
            close(px, want);
        }
        // on CoD4 the layer takes its weight of the light too, and the base what that leaves:
        // half its radius is 0.555 of a light there
        let (red, green) = (tri(0.5, [64, 0, 0, 255]), tri(behind, [0, 64, 0, a]));
        let [dark, lit] = [&cam, &bright].map(|cam| {
            centre_texel(&device, &queue, |pass| {
                lit_draw(pass, cam, base4, &red);
                lit_draw(pass, cam, layer4, &green);
                pass.set_pipeline(world.clear_alpha.as_ref().unwrap());
                pass.draw(0..3, 0..1);
                for (bind, vbuf) in [(layer4, &green), (base4, &red)] {
                    pass.set_pipeline(world.points_pipeline(&bind).unwrap());
                    pass.set_vertex_buffer(0, vbuf.slice(..));
                    pass.draw(0..3, rec(&bind));
                }
            })
        });
        let (share, light) = (f32::from(a) / 255.0, 0.555 * 64.0);
        let gain = [0, 1, 2].map(|k| lit[k].saturating_sub(dark[k]));
        close(
            [gain[0], gain[1], gain[2], 0],
            [light * (1.0 - share), light * share, 0.0],
        );
    }
    // a grey 200 wall times the decal's (0.5, 0.25, 1) faded by its alpha
    let grey = tri(0.5, [255; 4]);
    for (a, want) in [
        (0u8, [200.0, 200.0, 200.0]),
        (255, [100.4, 50.2, 200.0]),
        (128, [150.0, 125.1, 200.0]),
    ] {
        let stain = tri(behind, [128, 64, 255, a]);
        // in fog the wall is multiplied first and fogged after
        let hazy = std::array::from_fn(|k| want[k] * 0.65 + fog[k] * 255.0 * 0.35);
        for (cam, want) in [(&cam, want), (&fogged, hazy)] {
            let px = centre_texel(&device, &queue, |pass| {
                lit_draw(pass, cam, base_bind, &grey);
                for (pipeline, mat_bg, stage_bg) in &decal_stages {
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(0, cam, &[]);
                    pass.set_bind_group(1, mat_bg.bind_group(0.0), &[]);
                    pass.set_bind_group(2, stage_bg.bind_group(0.0), &[0]);
                    pass.set_vertex_buffer(0, stain.slice(..));
                    pass.draw(0..3, 0..1);
                }
            });
            close(px, want);
        }
    }
    let err = pollster::block_on(scope.pop());
    assert!(err.is_none(), "{err:?}");
}

/// `setExpFog(0.0001, 0.55, 0.6, 0.55)`. The view forward is zero, so only
/// the radial distance fogs. Under lavapipe set `GALLIVM_PERF=nopt`.
#[test]
fn carentan_fog_keeps_82_percent_at_2000_units() {
    let Some((device, queue)) = headless() else {
        eprintln!("no adapter; skipped");
        return;
    };
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let camera = camera_layout(&device);
    let bsp = MapWorld {
        lightmap_basis: vec![LightmapBasis {
            coeffs: std::array::from_fn(|_| vec![200; 512 * 512 * 4]),
            sun: vec![0; 1024 * 1024],
        }],
        tangents: vec![[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]; 3],
        ..Default::default()
    };
    let fs = Pk3Fs::empty();
    let mut views = BundleViews {
        views: HashMap::new(),
        table: None,
        store: Default::default(),
        prefetched: None,
    };
    // stock words after `fogged` with the material's fog bit, and
    // after `nofog` (cod2-materials.md 3, 6)
    let lit = compiled("lmap", [0x2812_8812, 5], 3);
    let stage = compiled("vertcol_simple", [0x2812_8812, 5], 3);
    let clear = compiled("vertcol_simple", [0x0812_8812, 5], 3);
    assert!(!lit.nofog && !stage.nofog && clear.nofog);

    let mut tables = Tables::new(&device, &queue);
    let mut b = Cod2Builder::new(&device, &queue, &mut tables, TARGET, &camera, &bsp);
    let state = super::super::stage_draw_facts(&lit, 0).unwrap();
    let lit_bind = b.bind(&fs, &mut views, ImageRule::FULL, &lit, 0, state);
    let world = b.finish(&tangent_stream(&bsp, 3));
    let rec = lit_records(&device, &queue, &mut tables);

    let material_layout = super::super::material_layout(&device);
    let stage_layout = super::super::stage_layout(&device);
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(super::super::WORLD_WGSL.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&camera), Some(&material_layout), Some(&stage_layout)],
        immediate_size: 0,
    });
    let (fs_entry, blend, depth_write) = super::super::stage_variant_state(
        super::super::stage_draw_facts(&stage, 0).unwrap().variant,
    );
    let pipeline = super::super::scene_pipeline(
        &device,
        &shader,
        TARGET,
        "test fog",
        &layout,
        ("vs_stage", fs_entry),
        Default::default(),
        false,
        blend,
        depth_write,
        wgpu::CompareFunction::LessEqual,
        None,
    );
    let white = super::super::upload_rgba(&device, &queue, "white", 1, 1, &[255; 4]);
    let page = crate::lightmap_blocks::LightmapPage {
        view: white.clone(),
        edges: crate::lightmap_blocks::upload_edges(&device, &queue, "edges", 1, &[[0; 4]]),
    };
    let lm_sampler = device.create_sampler(&Default::default());
    let groups = |sh: &Material, views: &mut BundleViews| {
        let params = super::super::stage_params(sh, 0, 0.0).unwrap();
        // the binding spans a whole slot
        let mut contents = bytemuck::bytes_of(&params).to_vec();
        contents.resize(super::super::STAGE_PARAMS_SIZE as usize, 0);
        let params_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: &contents,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        super::super::stage_bind_groups(
            &device,
            &queue,
            &fs,
            &material_layout,
            &stage_layout,
            &params_buf,
            super::super::STAGE_PARAMS_SIZE,
            &white,
            &page,
            &lm_sampler,
            views,
            ImageRule::FULL,
            &sh.stages[0],
        )
    };
    let fogged_groups = groups(&stage, &mut views);
    let clear_groups = groups(&clear, &mut views);

    let tri = |rgba: [u8; 4]| {
        // clockwise on screen: the map's front face
        let verts: Vec<vcod_common::mapworld::DrawVert> = [[-1.0, -1.0], [-1.0, 3.0], [3.0, -1.0]]
            .map(|[x, y]| vcod_common::mapworld::DrawVert {
                pos: [x, y, 0.5],
                uv: [0.5, 0.5],
                lm_uv: [0.5, 0.5],
                normal: [0.0, 0.0, 1.0],
                color: rgba,
            })
            .to_vec();
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&verts),
            usage: wgpu::BufferUsages::VERTEX,
        })
    };
    // the centre texel sits at (0, 0, 0.5), 2000 from the eye
    let fog = Some(([0.55, 0.6, 0.55], 0.0001));
    let cam = camera_group(
        &device,
        &queue,
        &camera,
        &camera_bytes(glam::Mat4::IDENTITY, glam::Vec3::new(0.0, 0.0, 2000.5), fog),
    );
    let keep = (-0.2f32).exp();
    assert!((keep - 0.8187).abs() < 1e-4);
    let fogged =
        |c: [f32; 3]| [0, 1, 2].map(|k| c[k] * keep + [0.55, 0.6, 0.55][k] * 255.0 * (1.0 - keep));
    let close = |px: [u8; 4], want: [f32; 3]| {
        for k in 0..3 {
            assert!(
                (f32::from(px[k]) - want[k]).abs() <= 3.0,
                "{px:?} vs {want:?}"
            );
        }
    };
    // lit: white under every coefficient 200
    let white_tri = tri([255; 4]);
    let px = centre_texel(&device, &queue, |pass| {
        pass.set_pipeline(world.pipeline(&lit_bind, false));
        pass.set_bind_group(0, &cam, &[]);
        pass.set_bind_group(1, &tables.group, &[]);
        pass.set_vertex_buffer(0, white_tri.slice(..));
        pass.set_vertex_buffer(1, world.tangent_buf.slice(..));
        pass.draw(0..3, rec(&lit_bind));
    });
    close(px, fogged([200.0; 3]));
    // stage: the vertex colour, exactVertex
    let col = tri([200, 100, 50, 255]);

    for (g, want) in [
        (&fogged_groups, fogged([200.0, 100.0, 50.0])),
        (&clear_groups, [200.0, 100.0, 50.0]),
    ] {
        let px = centre_texel(&device, &queue, |pass| {
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &cam, &[]);
            pass.set_bind_group(1, g.0.bind_group(0.0), &[]);
            pass.set_bind_group(2, g.1.bind_group(0.0), &[0]);
            pass.set_vertex_buffer(0, col.slice(..));
            pass.draw(0..3, 0..1);
        });
        close(px, want);
    }
    // mp_crash's `setExpFog(500, 3500, ...)`: the fog starts 500 out, so at
    // 2000 it keeps exp(-1500 ln 2 / 3500) (cod4-world.md 11.1)
    let density = 0.000_198_042_f32;
    let mut crash = camera_bytes(
        glam::Mat4::IDENTITY,
        glam::Vec3::new(0.0, 0.0, 2000.5),
        Some(([0.5, 0.5, 0.45], density)),
    );
    crash[31 * 4..32 * 4].copy_from_slice(&500.0f32.to_le_bytes());
    let cam = camera_group(&device, &queue, &camera, &crash);
    let keep = (-density * 1500.0).exp();
    assert!((keep - 0.743).abs() < 1e-3);
    let want = [200.0, 100.0, 50.0].map(|c| c * keep);
    let px = centre_texel(&device, &queue, |pass| {
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &cam, &[]);
        pass.set_bind_group(1, fogged_groups.0.bind_group(0.0), &[]);
        pass.set_bind_group(2, fogged_groups.1.bind_group(0.0), &[0]);
        pass.set_vertex_buffer(0, col.slice(..));
        pass.draw(0..3, 0..1);
    });
    close(
        px,
        [0, 1, 2].map(|k| want[k] + [0.5, 0.5, 0.45][k] * 255.0 * (1.0 - keep)),
    );
    let px = centre_texel(&device, &queue, |pass| {
        pass.set_pipeline(world.pipeline(&lit_bind, false));
        pass.set_bind_group(0, &cam, &[]);
        pass.set_bind_group(1, &tables.group, &[]);
        pass.set_vertex_buffer(0, white_tri.slice(..));
        pass.set_vertex_buffer(1, world.tangent_buf.slice(..));
        pass.draw(0..3, rec(&lit_bind));
    });
    close(
        px,
        [0.5, 0.5, 0.45].map(|f| 200.0 * keep + f * 255.0 * (1.0 - keep)),
    );
    let err = pollster::block_on(scope.pop());
    assert!(err.is_none(), "{err:?}");
}
