//! CoD4's sun shadow map (`sm_enable`, technique 9): each frame two
//! partitions fitted around the view (`vcod_cod4::sunshadow`) take the
//! casting world surfaces' and static models' depth from the sun into one
//! 1024 x 2048 atlas with the entities' casting surfaces, and the lit world,
//! static model and entity shaders read it in place of the baked sun
//! visibility (cod4_sunshadow_recv.wgsl;
//! docs/research/cod4-world.md 3.6).

use crate::renderer::image_buckets::Handle;
use crate::renderer::tables::EntRecord;
use crate::renderer::{
    Args, CastFrame, GeomBuf, Geometry, GeometryBufs, RunEncoder, RunKey, gpu_util,
};
use bytemuck::Zeroable;
use glam::{Mat4, Vec3};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use vcod_cod4::sunshadow::{self, PARTITION, SunShadow, View};
use wgpu::util::DeviceExt;

/// The caster shaders, after the tables.
pub(crate) fn cast_wgsl() -> String {
    crate::renderer::tables::table_shader(&[include_str!("cod4_sunshadow.wgsl")])
}
/// The camera group's bindings of the atlas and its uniform.
pub(crate) const ATLAS_BINDING: u32 = 18;
pub(crate) const UNIFORM_BINDING: u32 = 19;
/// The receivers' comparison sampler over the atlas.
pub(crate) const SAMPLER_BINDING: u32 = 20;
/// Where the spot lights' tiles (crate::cod4_spotshadow) sit in the atlas:
/// the column right of the sun's partitions, four 512 tiles down it, their
/// uniform the tail of binding 19's.
/// One atlas, as the world pipeline has no sampled texture slot left.
pub(crate) const SPOT_X: u32 = PARTITION;
const ATLAS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// The world vertex's stride (`mapworld::DrawVert`).
const VERTEX_STRIDE: u64 = 44;

/// cod4_sunshadow_recv.wgsl's `SunShadow`.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct ReceiveUniform {
    pub lookup: [[f32; 4]; 4],
    pub switch_partition: [f32; 4],
    pub scale: [f32; 4],
    pub on: [f32; 4],
}

impl ReceiveUniform {
    pub fn of(sh: &SunShadow) -> ReceiveUniform {
        ReceiveUniform {
            lookup: sh.lookup.to_cols_array_2d(),
            switch_partition: sh.switch_partition.to_array(),
            scale: sh.scale.to_array(),
            on: [1.0, 0.0, 0.0, 0.0],
        }
    }
}

/// cod4_sunshadow_recv.wgsl's spot fields, past [`ReceiveUniform`] in the
/// same buffer: the pixel adjust, then a shadowed light a tile.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct SpotUniform {
    /// `spotShadowmapPixelAdjust`.
    pub adjust: [f32; 4],
    pub tiles: [SpotTile; crate::cod4_spotshadow::MAX_LIGHTS],
}

/// One shadowed spot light in [`SpotUniform`].
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct SpotTile {
    /// The world to the map's x, y and clip z (not over w).
    pub lookup: [[f32; 4]; 4],
    /// The light's origin, w one over its far plane.
    pub origin: [f32; 4],
    /// x 1 while drawn, y the fade (`lightSpotFactors.w`), z the tile.
    pub on: [f32; 4],
}

/// The receivers' uniform buffer's size: the sun's fields, then the spot's.
const RECEIVE_SIZE: u64 =
    (std::mem::size_of::<ReceiveUniform>() + std::mem::size_of::<SpotUniform>()) as u64;

/// cod4_sunshadow.wgsl's `Partition`.
#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct PartitionUniform {
    view_proj: [[f32; 4]; 4],
    offset: [f32; 4],
}

/// The receivers' camera group entries.
pub(crate) fn layout_entries() -> [wgpu::BindGroupLayoutEntry; 3] {
    [
        gpu_util::depth_2d(ATLAS_BINDING, false),
        gpu_util::uniform(UNIFORM_BINDING, wgpu::ShaderStages::FRAGMENT),
        gpu_util::sampler(SAMPLER_BINDING, wgpu::SamplerBindingType::Comparison),
    ]
}

/// The receivers' sampler: `shadowmapSamplerSun`'s point filter and clamp
/// (cod4-client-perf.md 28), the depth compare in the sampler: a tap is 1
/// where the stored depth is at or past the lookup's.
pub(crate) fn receive_sampler(device: &wgpu::Device) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("cod4 sun shadow compare"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Nearest,
        min_filter: wgpu::FilterMode::Nearest,
        compare: Some(wgpu::CompareFunction::LessEqual),
        ..Default::default()
    })
}

/// A 1 x 1 atlas and a zeroed uniform, the receivers' inputs with no map
/// drawn: a test's camera group (or one that wants a given uniform).
#[cfg(test)]
pub(crate) fn off_resources(
    device: &wgpu::Device,
    uniform: ReceiveUniform,
) -> (wgpu::TextureView, wgpu::Buffer) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("cod4 sun shadow off"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: ATLAS_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let mut contents = bytemuck::bytes_of(&uniform).to_vec();
    contents.resize(RECEIVE_SIZE as usize, 0);
    let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("cod4 sun shadow off"),
        contents: &contents,
        usage: wgpu::BufferUsages::UNIFORM,
    });
    (tex.create_view(&Default::default()), buf)
}

/// The camera group's entries over an atlas view, a uniform and
/// [`receive_sampler`].
pub(crate) fn entries<'a>(
    view: &'a wgpu::TextureView,
    uniform: &'a wgpu::Buffer,
    sampler: &'a wgpu::Sampler,
) -> [wgpu::BindGroupEntry<'a>; 3] {
    [
        wgpu::BindGroupEntry {
            binding: ATLAS_BINDING,
            resource: wgpu::BindingResource::TextureView(view),
        },
        wgpu::BindGroupEntry {
            binding: UNIFORM_BINDING,
            resource: uniform.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: SAMPLER_BINDING,
            resource: wgpu::BindingResource::Sampler(sampler),
        },
    ]
}

/// The casting soups of one loaded world, over its vertex buffer: the
/// solid ones, then each alpha-tested material's run and its colour map.
pub(crate) struct Casters {
    index_buf: wgpu::Buffer,
    solid: Vec<Run>,
    /// Each with its colour map's image handle, the run's first instance.
    cuts: Vec<(Run, u32)>,
    /// The world's bounds, which fix the partitions' depth range.
    bounds: (Vec3, Vec3),
    tris: u32,
    /// Unique per build, so a spot tile's cached static depth knows its
    /// casters.
    id: u64,
    /// The static models, each drawn at the LOD the camera picks
    /// (`sunshadow::smodel_casters`, cod4-world.md 3.6).
    smodels: Vec<SmodelRuns>,
    /// The most draws one static redraw takes: every world run and each
    /// static model's longest LOD.
    max_draws: u32,
}

/// A run of a static model's casting triangles in [`Casters`]' index
/// buffer, and its colour map's image handle when alpha-tested.
type SmodelRun = (std::ops::Range<u32>, Option<u32>);

/// A static model's casting runs per LOD in [`Casters`]' index buffer
/// (each with its colour map's image handle when alpha-tested), its
/// placement's LOD pick and its bounds.
struct SmodelRuns {
    lod: vcod_common::mapworld::StaticLod,
    lods: Vec<Vec<SmodelRun>>,
    lo: Vec3,
    hi: Vec3,
}

impl Casters {
    /// The most draws one static redraw takes; a frame redraws the two
    /// sun partitions and the spot tiles at most.
    pub fn max_draws(&self) -> u32 {
        self.max_draws
    }
}

/// [`Casters::id`]'s source.
static CASTERS_ID: AtomicU64 = AtomicU64::new(1);

/// [`cast_wgsl`] for a device with `features`: without
/// `SHADER_EARLY_DEPTH_TEST` the sun's casters test depth after the
/// shader, which writes the same bytes.
fn cast_source(features: wgpu::Features) -> String {
    let src = cast_wgsl();
    if features.contains(wgpu::Features::SHADER_EARLY_DEPTH_TEST) {
        src
    } else {
        src.replace("@early_depth_test(greater_equal)", "")
    }
}

/// Reorders `indices`' triangles (world vertex indices into `w`) nearest
/// the sun along `to_sun` first, each by its vertex nearest it. A depth
/// pass keeps the nearest depth whatever the order; this order lets the
/// early test reject what lies under it (cod4-client-perf.md 47).
fn nearest_sun_first(indices: &mut Vec<u32>, w: &vcod_common::mapworld::MapWorld, to_sun: Vec3) {
    let height = |i: u32| Vec3::from(w.verts[i as usize].pos).dot(to_sun);
    let mut tris: Vec<(f32, [u32; 3])> = indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|&t| (height(t[0]).max(height(t[1])).max(height(t[2])), t))
        .collect();
    tris.sort_by(|a, b| b.0.total_cmp(&a.0));
    indices.clear();
    indices.extend(tris.into_iter().flat_map(|t| t.1));
}

/// What a spot tile's cached static depth was drawn for: the casters,
/// the light and its view's bits (a light entity moves it),
/// `r_spotLightSModelShadows` and the polygon offset's bits.
#[derive(Clone, Copy, PartialEq)]
struct SpotStatic {
    casters: u64,
    light: usize,
    view_proj: [u32; 16],
    smodels: bool,
    offset: [u32; 2],
}

/// What a sun partition's cached static depth was drawn for: everything
/// that decides its texels, bit for bit.
#[derive(Clone, Copy, PartialEq)]
struct SunStatic {
    casters: u64,
    view_proj: [u32; 16],
    viewport: [u32; 4],
    offset: [u32; 4],
    cull: [[u32; 4]; 20],
    cull_count: usize,
}

impl SunStatic {
    fn of(casters: u64, part: &sunshadow::Partition) -> SunStatic {
        let bits = |v: glam::Vec4| v.to_array().map(f32::to_bits);
        SunStatic {
            casters,
            view_proj: part.view_proj.to_cols_array().map(f32::to_bits),
            viewport: part.viewport,
            offset: bits(part.polygon_offset),
            cull: part.cull.planes.map(bits),
            cull_count: part.cull.count,
        }
    }
}

/// The static models a cached static layer was drawn with: every one
/// whose bounds it keeps, and its LOD pick then. While the layer's other
/// inputs hold, the same models are kept, so the layer holds while their
/// picks do: no cull test and no hash a frame (cod4-client-perf.md 38).
struct Picked(Vec<(u32, Option<u8>)>);

impl Picked {
    fn holds(&self, picks: &[Option<u8>]) -> bool {
        self.0
            .iter()
            .all(|&(i, l)| picks.get(i as usize) == Some(&l))
    }
}

/// The static model runs of `c` to draw at `picks` (each placement's LOD,
/// `None` past its last or its `cullDist`) where `keep` holds for the
/// model's bounds, and which models those are at which LODs.
fn picked_smodels<'a>(
    c: &'a Casters,
    picks: &[Option<u8>],
    keep: impl Fn(Vec3, Vec3) -> bool,
) -> (Vec<&'a SmodelRun>, Picked) {
    let mut kept = Vec::new();
    let mut runs = Vec::new();
    for (i, (m, &pick)) in c.smodels.iter().zip(picks).enumerate() {
        if !keep(m.lo, m.hi) {
            continue;
        }
        kept.push((i as u32, pick));
        if let Some(l) = pick {
            runs.extend(m.lods[usize::from(l)].iter());
        }
    }
    (runs, Picked(kept))
}

/// Draws the world's solid then cut runs that `keep` passes, then the
/// static models' `smodel_runs`, as multi-draws through `cf` into `pass`
/// (its group 0 bound): solid ones through `solid`, alpha-tested ones
/// through `cut`, their first instance their colour map's handle. Returns
/// the triangles.
fn draw_casters(
    pass: &mut wgpu::RenderPass<'_>,
    (c, vertex_buf): (&Casters, &wgpu::Buffer),
    (solid, cut): (&wgpu::RenderPipeline, &wgpu::RenderPipeline),
    cf: &CastFrame<'_>,
    keep: impl Fn(&Run) -> bool,
    smodel_runs: &[&SmodelRun],
) -> u32 {
    pass.set_bind_group(1, cf.tables, &[]);
    let geo = GeometryBufs {
        world: Some(GeomBuf {
            vertices: vertex_buf,
            indices: &c.index_buf,
            format: wgpu::IndexFormat::Uint32,
        }),
        pool: None,
    };
    let keys = [solid, cut].map(|p| RunKey {
        pipeline: p.clone(),
        geometry: Geometry::World,
    });
    let mut enc = RunEncoder::default();
    let mut drawn = 0;
    let mut draw =
        |pass: &mut wgpu::RenderPass<'_>, r: &std::ops::Range<u32>, image: Option<u32>| {
            let a = Args {
                index_count: r.len() as u32,
                instance_count: 1,
                first_index: r.start,
                base_vertex: 0,
                first_instance: image.unwrap_or(0),
            };
            cf.draw(
                pass,
                (&mut enc, &geo),
                &keys[usize::from(image.is_some())],
                a,
            );
            drawn += r.len() as u32 / 3;
        };
    for r in c.solid.iter().filter(|r| keep(r)) {
        draw(pass, &r.range, None);
    }
    for (r, h) in c.cuts.iter().filter(|(r, _)| keep(r)) {
        draw(pass, &r.range, Some(*h));
    }
    for (r, _) in smodel_runs.iter().filter(|r| r.1.is_none()) {
        draw(pass, r, None);
    }
    for (r, h) in smodel_runs.iter().filter_map(|r| Some((&r.0, r.1?))) {
        draw(pass, r, Some(h));
    }
    cf.flush(pass, &mut enc);
    drawn
}

/// Draws the entity casters `keep` passes into `pass` (its group 0 bound)
/// as multi-draws through `cf`, and returns the draws. A depth-only pass
/// keeps the nearest depth whatever the order, so an instance's next
/// surface on the same image, its indices following on, joins the last
/// draw: the same triangles, fewer draws (cod4-client-perf.md 38). The
/// next instance's same draw then joins it as an instance range
/// (cod4-client-perf.md 41.2): a record per instance, each naming the
/// instance and the colour map.
fn draw_entities(
    pass: &mut wgpu::RenderPass<'_>,
    (e, cf): (&Entities<'_>, &CastFrame<'_>),
    [solid, cut]: &[wgpu::RenderPipeline; 2],
    keep: impl Fn(&EntityCaster) -> bool,
) -> usize {
    pass.set_bind_group(1, cf.tables, &[]);
    pass.set_bind_group(2, e.bones, &[]);
    let keys = [solid, cut].map(|p| RunKey {
        pipeline: p.clone(),
        geometry: Geometry::Pool,
    });
    let mut enc = RunEncoder::default();
    let mut calls = 0;
    let casters = e.draws.iter().filter(|d| keep(d)).map(|d| CasterKey {
        instance: d.instance,
        base_vertex: d.base_vertex,
        indices: d.indices.clone(),
        image: d.cut,
    });
    plan_draws(casters, |d| {
        // a solid caster reads no image
        let image = d.image.unwrap_or(0);
        let recs = d.instances.clone().map(|instance| EntRecord {
            instance,
            stage: 0,
            image,
            _pad: 0,
        });
        let key = &keys[usize::from(d.image.is_some())];
        cf.draw_records(
            pass,
            (&mut enc, &e.geo),
            key,
            (d.indices, d.base_vertex),
            recs,
        );
        calls += 1;
    });
    cf.flush(pass, &mut enc);
    calls
}

/// What [`plan_draws`] joins an entity caster's draw on: its instance,
/// base vertex, index range and (alpha-tested) colour map. Separate pool
/// allocs never share rows, so equal indices and base vertex are the same
/// rows: the buffers need no key.
#[derive(Clone, Debug)]
struct CasterKey<I> {
    instance: u32,
    base_vertex: i32,
    indices: std::ops::Range<u32>,
    image: Option<I>,
}

/// One of [`plan_draws`]' joined draws: its indices, base vertex,
/// instances and (alpha-tested) colour map.
#[derive(Clone, Debug, PartialEq)]
struct JoinedDraw<I> {
    indices: std::ops::Range<u32>,
    base_vertex: i32,
    instances: std::ops::Range<u32>,
    image: Option<I>,
}

/// [`draw_entities`]' joined draws over `keys` (each caster's key, in draw
/// order): a caster on the open draw's instance, base vertex and image
/// whose indices follow on extends it. A draw over the last draw's
/// indices, base vertex and image on the next instance extends that
/// draw's instances.
fn plan_draws<I: PartialEq + Copy>(
    keys: impl Iterator<Item = CasterKey<I>>,
    mut out: impl FnMut(JoinedDraw<I>),
) {
    let mut last: Option<JoinedDraw<I>> = None;
    let mut emit = |d: JoinedDraw<I>| {
        if let Some(l) = &mut last
            && l.indices == d.indices
            && l.base_vertex == d.base_vertex
            && l.image == d.image
            && l.instances.end == d.instances.start
        {
            l.instances.end = d.instances.end;
            return;
        }
        if let Some(prev) = last.replace(d) {
            out(prev);
        }
    };
    let mut open: Option<JoinedDraw<I>> = None;
    for d in keys {
        if let Some(o) = &mut open
            && o.instances.start == d.instance
            && o.base_vertex == d.base_vertex
            && o.indices.end == d.indices.start
            && o.image == d.image
        {
            o.indices.end = d.indices.end;
            continue;
        }
        if let Some(o) = open.replace(JoinedDraw {
            indices: d.indices,
            base_vertex: d.base_vertex,
            instances: d.instance..d.instance + 1,
            image: d.image,
        }) {
            emit(o);
        }
    }
    if let Some(o) = open {
        emit(o);
    }
    if let Some(l) = last {
        out(l);
    }
}

// SPOT_BLIT_WGSL writes these out: the spot tiles from x 1024, 512 square,
// below the 1024-square sun partitions.
const _: () = assert!(SPOT_X == 1024 && PARTITION == 1024 && crate::cod4_spotshadow::TILE == 512);

/// Copies a spot tile's cached static depth into the atlas (a fullscreen
/// triangle under the tile's viewport, writing its depth as it stands).
pub(crate) const SPOT_BLIT_WGSL: &str = "
@group(0) @binding(0) var t_static: texture_depth_2d;
@vertex fn vs_blit(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let q = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(q * 2.0 - 1.0, 0.0, 1.0);
}
// the tile is the atlas's 512 square from x 1024 at a multiple of 512 down
@fragment fn fs_blit(@builtin(position) pos: vec4<f32>) -> @builtin(frag_depth) f32 {
    let p = vec2<i32>(i32(pos.x) - 1024, i32(pos.y) % 512);
    return textureLoad(t_static, p, 0);
}
// a sun partition: the atlas's 1024 square from x 0 at a multiple of 1024
@fragment fn fs_blit_sun(@builtin(position) pos: vec4<f32>) -> @builtin(frag_depth) f32 {
    let p = vec2<i32>(i32(pos.x), i32(pos.y) % 1024);
    return textureLoad(t_static, p, 0);
}
";

/// A group's run in [`Casters`]' index buffer and its bounds.
struct Run {
    range: std::ops::Range<u32>,
    lo: Vec3,
    hi: Vec3,
}

/// One entity surface that casts this frame: its index range and base
/// vertex in the geometry pool, and its row in the instances table.
pub(crate) struct EntityCaster {
    pub indices: std::ops::Range<u32>,
    pub base_vertex: i32,
    pub instance: u32,
    /// An alpha-tested surface's colour map, its image handle.
    pub cut: Option<u32>,
    /// The instance's posed world box, when known: a spot tile skips a
    /// surface whose box its light's frustum culls.
    pub bounds: Option<(Vec3, Vec3)>,
}

/// The frame's entity casters and what they draw through: the geometry
/// pool, the bones' group and its layout.
pub(crate) struct Entities<'a> {
    pub draws: &'a [EntityCaster],
    pub geo: GeometryBufs<'a>,
    pub bones: &'a wgpu::BindGroup,
    pub bone_layout: &'a wgpu::BindGroupLayout,
}

/// GPU timestamps around the two partitions' passes.
struct Timer {
    queries: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
    /// Timestamps resolved and not yet read.
    pending: bool,
    /// The readback's map was asked for.
    mapping: bool,
    mapped: Arc<AtomicBool>,
    period_ns: f32,
}

/// The atlas, the receivers' uniform and the caster passes.
pub(crate) struct SunShadowPass {
    /// Read back by a test; the view keeps it alive otherwise.
    #[cfg_attr(not(test), allow(dead_code))]
    atlas: wgpu::Texture,
    atlas_view: wgpu::TextureView,
    uniform: wgpu::Buffer,
    receive_sampler: wgpu::Sampler,
    parts: [(wgpu::Buffer, wgpu::BindGroup); 2],
    part_layout: wgpu::BindGroupLayout,
    /// The tables group's: the cut casters read their colour maps, the
    /// entities their records, through it.
    tables_layout: wgpu::BindGroupLayout,
    module: wgpu::ShaderModule,
    /// The skinned casters, solid and alpha-tested, made the first frame
    /// an entity casts.
    entity: Option<[wgpu::RenderPipeline; 2]>,
    solid: wgpu::RenderPipeline,
    cut: wgpu::RenderPipeline,
    /// The sun's static casters, their depth test early where the device
    /// allows it (`fs_cast_sun`).
    sun_solid: wgpu::RenderPipeline,
    sun_cut: wgpu::RenderPipeline,
    timer: Option<Timer>,
    /// Smoothed GPU ms of both passes; 0 until measured.
    gpu_ms: f32,
    /// Whether this frame drew the map.
    drawn: bool,
    /// The world casters' triangles drawn into both partitions this
    /// frame, and all of them.
    tris: (u32, u32),
    /// Entity surfaces drawn into it this frame.
    entity_draws: usize,
    /// Each spot tile's pass uniform and group.
    spot_parts: [(wgpu::Buffer, wgpu::BindGroup); crate::cod4_spotshadow::MAX_LIGHTS],
    /// The shadowed lights, a tile each.
    spot: crate::cod4_spotshadow::History,
    /// The static casters' triangles the spot tiles redrew this frame.
    spot_tris: u32,
    /// Each spot tile's static casters' depth, drawn when its light (or
    /// what it draws) changes and copied into the atlas every frame
    /// before the entities (`spot_blit`); and what each was drawn for.
    spot_static: [(wgpu::TextureView, wgpu::BindGroup); crate::cod4_spotshadow::MAX_LIGHTS],
    spot_static_key: [Option<(SpotStatic, Picked)>; crate::cod4_spotshadow::MAX_LIGHTS],
    spot_blit: wgpu::RenderPipeline,
    /// Static tiles redrawn since the pass was built (a process total: no
    /// map change resets it).
    spot_redraws: u32,
    /// Each sun partition's static casters' depth, redrawn only when the
    /// partition's matrix, viewport, offset, cull planes or casters change
    /// (the origin is snapped to its texels, so a still view keeps them;
    /// `docs/research/cod4-client-perf.md` 10), copied into the atlas every frame before the entities.
    sun_static: [(wgpu::TextureView, wgpu::BindGroup); 2],
    sun_static_key: [Option<(SunStatic, Picked)>; 2],
    sun_blit: wgpu::RenderPipeline,
    /// Partition static layers redrawn since the pass was built (a process
    /// total, like `spot_redraws`).
    sun_redraws: u32,
    /// Each caster static model's LOD this frame ([`Self::pick_smodel_lods`]).
    picks: Vec<Option<u8>>,
}

impl SunShadowPass {
    /// `tables_layout` is the tables group's.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tables_layout: &wgpu::BindGroupLayout,
    ) -> SunShadowPass {
        let atlas = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("cod4 sun shadow atlas"),
            size: wgpu::Extent3d {
                // the sun's two partitions, then the spot's tile
                width: PARTITION + crate::cod4_spotshadow::TILE,
                height: 2 * PARTITION,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: ATLAS_FORMAT,
            // copied out by a test
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let atlas_view = atlas.create_view(&Default::default());
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("cod4 sun shadow receive"),
            contents: &vec![0u8; RECEIVE_SIZE as usize],
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let part_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cod4 sun shadow partition"),
            entries: &[
                gpu_util::uniform(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                gpu_util::filtering_sampler(1),
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("cod4 sun shadow cut"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        // a partition's or spot tile's uniform and its group
        let part_uniform = |label, group_label| {
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: std::mem::size_of::<PartitionUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(group_label),
                layout: &part_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&sampler),
                    },
                ],
            });
            (buf, bg)
        };
        let spot_parts = [0; crate::cod4_spotshadow::MAX_LIGHTS]
            .map(|_| part_uniform("cod4 spot shadow", "cod4 spot shadow"));
        let static_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cod4 spot static"),
            entries: &[gpu_util::depth_2d(0, false)],
        });
        // a static depth cache, `side` square, and its group for the blit
        let static_cache = |label, side| {
            let view = device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: side,
                        height: side,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: ATLAS_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
                .create_view(&Default::default());
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &static_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                }],
            });
            (view, bg)
        };
        let spot_static = [0; crate::cod4_spotshadow::MAX_LIGHTS]
            .map(|_| static_cache("cod4 spot static", crate::cod4_spotshadow::TILE));
        let blit = |entry: &str| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("cod4 spot blit"),
                source: wgpu::ShaderSource::Wgsl(SPOT_BLIT_WGSL.into()),
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("cod4 spot blit"),
                bind_group_layouts: &[Some(&static_layout)],
                immediate_size: 0,
            });
            gpu_util::Fullscreen::depth(
                Some("cod4 spot blit"),
                Some(&layout),
                &module,
                "vs_blit",
                Some(entry),
                wgpu::DepthStencilState {
                    format: ATLAS_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    stencil: Default::default(),
                    bias: Default::default(),
                },
            )
            .build(device)
        };
        let spot_blit = blit("fs_blit");
        let sun_blit = blit("fs_blit_sun");
        // each sun partition's static casters, as the spot tiles' cache
        let sun_static = [0, 1].map(|_| static_cache("cod4 sun static", PARTITION));
        let parts = [0, 1].map(|p| {
            let label = if p == 0 {
                "cod4 sun shadow near"
            } else {
                "cod4 sun shadow far"
            };
            part_uniform(label, "cod4 sun shadow partition")
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cod4_sunshadow.wgsl"),
            source: wgpu::ShaderSource::Wgsl(cast_source(device.features()).into()),
        });
        let pipeline = |cut: bool, fs: &str| {
            let groups = if cut {
                vec![Some(&part_layout), Some(tables_layout)]
            } else {
                vec![Some(&part_layout)]
            };
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("cod4 sun shadow caster"),
                bind_group_layouts: &groups,
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(if cut {
                    "cod4 sun shadow cut caster"
                } else {
                    "cod4 sun shadow caster"
                }),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_cast"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: VERTEX_STRIDE,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2],
                    })],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[],
                }),
                // every stock caster's state draws both faces (`Cull::None`)
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: ATLAS_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        SunShadowPass {
            atlas,
            atlas_view,
            uniform,
            receive_sampler: receive_sampler(device),
            parts,
            solid: pipeline(false, "fs_cast"),
            cut: pipeline(true, "fs_cast_cut"),
            sun_solid: pipeline(false, "fs_cast_sun"),
            sun_cut: pipeline(true, "fs_cast_sun_cut"),
            part_layout,
            tables_layout: tables_layout.clone(),
            module,
            entity: None,
            timer: Timer::new(device, queue),
            gpu_ms: 0.0,
            drawn: false,
            tris: (0, 0),
            entity_draws: 0,
            spot_parts,
            spot: Default::default(),
            spot_tris: 0,
            spot_static,
            spot_static_key: Default::default(),
            spot_blit,
            spot_redraws: 0,
            sun_static,
            sun_static_key: [None, None],
            sun_blit,
            sun_redraws: 0,
            picks: Vec::new(),
        }
    }

    /// The skinned caster pipeline over the entities' vertex layout, the
    /// `cut` one alpha-testing its records' colour maps.
    fn entity_pipeline(
        &self,
        device: &wgpu::Device,
        bones: &wgpu::BindGroupLayout,
        cut: bool,
    ) -> wgpu::RenderPipeline {
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cod4 sun shadow entity caster"),
            bind_group_layouts: &[
                Some(&self.part_layout),
                Some(&self.tables_layout),
                Some(bones),
            ],
            immediate_size: 0,
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cod4 sun shadow entity caster"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &self.module,
                entry_point: Some("vs_cast_entity"),
                compilation_options: Default::default(),
                buffers: &[Some(crate::entity_material::vertex_layout())],
            },
            fragment: Some(wgpu::FragmentState {
                module: &self.module,
                entry_point: Some(if cut { "fs_cast_cut" } else { "fs_cast" }),
                compilation_options: Default::default(),
                targets: &[],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: ATLAS_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        })
    }

    /// The camera group's three entries.
    pub fn entries(&self) -> [wgpu::BindGroupEntry<'_>; 3] {
        entries(&self.atlas_view, &self.uniform, &self.receive_sampler)
    }

    /// The entity caster pipelines, made the first frame an entity casts.
    fn ensure_entity(&mut self, device: &wgpu::Device, e: &Entities<'_>) {
        if self.entity.is_none() {
            self.entity = Some([
                self.entity_pipeline(device, e.bone_layout, false),
                self.entity_pipeline(device, e.bone_layout, true),
            ]);
        }
    }

    /// The casters of `bsp`'s world and static model soups (`soup_model` 0)
    /// whose material casts, grouped (`sunshadow::caster_groups`), `None` on a map with no caster list (not
    /// CoD4). `image` gives an alpha-tested caster's colour map's image
    /// handle, given its material index and the map's path.
    pub fn casters(
        &self,
        device: &wgpu::Device,
        bsp: &vcod_common::mapworld::MapWorld,
        soup_model: &[u32],
        mut image: impl FnMut(u16, &str) -> Handle,
    ) -> Option<Casters> {
        if bsp.sun_casters.is_empty() {
            return None;
        }
        let mut groups = sunshadow::caster_groups(bsp, soup_model, sunshadow::CASTER_CELL);
        let to_sun = bsp.sun.map_or(Vec3::Z, |s| Vec3::from(s.dir));
        for g in &mut groups {
            nearest_sun_first(&mut g.indices, bsp, to_sun);
        }
        let mut indices = Vec::new();
        let (mut solid, mut cuts) = (Vec::new(), Vec::new());
        // One image per alpha-tested material, world and static models
        // alike; `None` for a material with no caster entry.
        let mut cut_of: std::collections::HashMap<u16, u32> = Default::default();
        let mut cut_group = |m: u16| -> Option<u32> {
            if let Some(&h) = cut_of.get(&m) {
                return Some(h);
            }
            let Some(Some(c)) = bsp.sun_casters.get(usize::from(m)) else {
                return None;
            };
            let h = image(m, &c.image).0;
            cut_of.insert(m, h);
            Some(h)
        };
        for g in groups {
            let bg = match g.cut {
                None => None,
                Some(m) => match cut_group(m) {
                    Some(bg) => Some(bg),
                    None => continue,
                },
            };
            let first = indices.len() as u32;
            indices.extend(g.indices);
            let run = Run {
                range: first..indices.len() as u32,
                lo: g.lo,
                hi: g.hi,
            };
            match bg {
                None => solid.push(run),
                Some(bg) => cuts.push((run, bg)),
            }
        }
        // the static models' runs
        let mut smodels = Vec::new();
        for sm in sunshadow::smodel_casters(bsp) {
            let mut lods = Vec::with_capacity(sm.lods.len());
            for runs in sm.lods {
                let mut out = Vec::with_capacity(runs.len());
                for (cut, idx) in runs {
                    let bg = match cut {
                        None => None,
                        Some(m) => match cut_group(m) {
                            Some(bg) => Some(bg),
                            None => continue,
                        },
                    };
                    let first = indices.len() as u32;
                    indices.extend(idx);
                    out.push((first..indices.len() as u32, bg));
                }
                lods.push(out);
            }
            smodels.push(SmodelRuns {
                lod: sm.lod,
                lods,
                lo: sm.lo,
                hi: sm.hi,
            });
        }
        if indices.is_empty() {
            return None;
        }
        // the groups nearest the sun first too, by their box's corner
        // nearest it
        let top = |r: &Run| {
            let (lo, hi) = (r.lo * to_sun, r.hi * to_sun);
            lo.max(hi).element_sum()
        };
        solid.sort_by(|a, b| top(b).total_cmp(&top(a)));
        let m0 = bsp.models.first()?;
        let tris = indices.len() as u32 / 3;
        let tested = cut_of.len();
        let longest = |m: &SmodelRuns| m.lods.iter().map(Vec::len).max().unwrap_or(0);
        let max_draws = solid.len() + cuts.len() + smodels.iter().map(longest).sum::<usize>();
        log::info!(
            "cod4 sun shadow casters: {tris} triangles in {} cells, {tested} alpha-tested materials",
            solid.len() + cuts.len()
        );
        Some(Casters {
            id: CASTERS_ID.fetch_add(1, Ordering::Relaxed),
            smodels,
            index_buf: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("cod4 sun shadow casters"),
                contents: bytemuck::cast_slice(&indices),
                usage: wgpu::BufferUsages::INDEX,
            }),
            solid,
            cuts,
            bounds: (Vec3::from(m0.mins), Vec3::from(m0.maxs)),
            tris,
            max_draws: max_draws as u32,
        })
    }

    /// Fits the partitions around the view (`view_proj` from `eye` along
    /// `fwd`, near plane `z_near`) under a sun toward `to_sun`, draws the
    /// casters over their world's vertex buffer into the atlas and points
    /// the receivers at it. `None` for `casters` turns the receivers off.
    #[expect(clippy::too_many_arguments)]
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        casters: Option<(&Casters, &wgpu::Buffer)>,
        (entities, cf): (Option<&Entities<'_>>, &CastFrame<'_>),
        (view_proj, eye, fwd, z_near): (Mat4, Vec3, Vec3, f32),
        to_sun: Vec3,
        settings: &sunshadow::Settings,
    ) {
        let Some((c, vertex_buf)) = casters else {
            if self.drawn {
                queue.write_buffer(
                    &self.uniform,
                    0,
                    bytemuck::bytes_of(&ReceiveUniform::zeroed()),
                );
            }
            self.drawn = false;
            self.sun_static_key = [None, None];
            self.tris = (0, 0);
            self.entity_draws = 0;
            return;
        };
        let entities = entities.filter(|e| !e.draws.is_empty());
        if let Some(e) = entities {
            self.ensure_entity(device, e);
        }
        let view = View::of(view_proj, eye, fwd, z_near);
        let sh = sunshadow::setup(&view, to_sun, c.bounds, settings);
        queue.write_buffer(
            &self.uniform,
            0,
            bytemuck::bytes_of(&ReceiveUniform::of(&sh)),
        );
        for (p, part) in sh.partitions.iter().enumerate() {
            let mut offset = part.polygon_offset.to_array();
            // depth over w, half a 1024 texel
            offset[2] = 0.0;
            offset[3] = 1.0 / PARTITION as f32;
            let u = PartitionUniform {
                view_proj: part.view_proj.to_cols_array_2d(),
                offset,
            };
            queue.write_buffer(&self.parts[p].0, 0, bytemuck::bytes_of(&u));
        }
        let timer = self.timer.as_ref().filter(|t| !t.pending);
        let mut drawn = 0;
        let mut calls = 0;
        // Each partition's static casters into its own cache when what
        // decides their texels changed: the 1024 square, the casters cut
        // to the viewport retail fits it in, the rest cleared (lit). Then
        // one pass a partition copies the cache into the atlas and draws
        // the entities over it.
        for (p, part) in sh.partitions.iter().enumerate() {
            let key = SunStatic::of(c.id, part);
            if let Some((k, picked)) = &self.sun_static_key[p]
                && *k == key
                && picked.holds(&self.picks)
            {
                continue;
            }
            let (smodel_runs, picked) =
                picked_smodels(c, &self.picks, |lo, hi| !part.cull.culls(lo, hi));
            self.sun_static_key[p] = Some((key, picked));
            self.sun_redraws += 1;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("cod4 sun static"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.sun_static[p].0,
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
            let [vx, vy, vw, vh] = part.viewport;
            if vw == 0 || vh == 0 {
                continue;
            }
            pass.set_scissor_rect(vx, vy, vw.min(PARTITION - vx), vh.min(PARTITION - vy));
            pass.set_bind_group(0, &self.parts[p].1, &[]);
            let cull = &part.cull;
            // the early test holds only while the offset adds depth
            let o = part.polygon_offset;
            let pipes = if o.x > 0.0 && o.y >= 0.0 {
                (&self.sun_solid, &self.sun_cut)
            } else {
                (&self.solid, &self.cut)
            };
            drawn += draw_casters(
                &mut pass,
                (c, vertex_buf),
                pipes,
                cf,
                |r| !cull.culls(r.lo, r.hi),
                &smodel_runs,
            );
        }
        for (p, part) in sh.partitions.iter().enumerate() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("cod4 sun shadow"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.atlas_view,
                    depth_ops: Some(wgpu::Operations {
                        load: if p == 0 {
                            wgpu::LoadOp::Clear(1.0)
                        } else {
                            wgpu::LoadOp::Load
                        },
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: timer.map(|t| wgpu::RenderPassTimestampWrites {
                    query_set: &t.queries,
                    beginning_of_pass_write_index: (p == 0).then_some(0),
                    end_of_pass_write_index: (p == 1).then_some(1),
                }),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let y = p as u32 * PARTITION;
            pass.set_viewport(0.0, y as f32, PARTITION as f32, PARTITION as f32, 0.0, 1.0);
            let [vx, vy, vw, vh] = part.viewport;
            if vw == 0 || vh == 0 {
                continue;
            }
            pass.set_scissor_rect(vx, y + vy, vw.min(PARTITION - vx), vh.min(PARTITION - vy));
            pass.set_pipeline(&self.sun_blit);
            pass.set_bind_group(0, &self.sun_static[p].1, &[]);
            pass.draw(0..3, 0..1);
            calls += 1;
            // an entity whose posed box the partition's planes cull casts
            // nothing into it
            let cull = &part.cull;
            if let (Some(e), Some(pipes)) = (entities, &self.entity) {
                pass.set_bind_group(0, &self.parts[p].1, &[]);
                calls += draw_entities(&mut pass, (e, cf), pipes, |d| {
                    d.bounds.is_none_or(|(lo, hi)| !cull.culls(lo, hi))
                });
            }
        }
        crate::frame_prof::count(crate::frame_prof::Count::ShadowDraws, calls);
        self.entity_draws = entities.map_or(0, |e| e.draws.len());
        if let Some(t) = self.timer.as_mut().filter(|t| !t.pending) {
            encoder.resolve_query_set(&t.queries, 0..2, &t.resolve, 0);
            encoder.copy_buffer_to_buffer(&t.resolve, 0, &t.readback, 0, None);
            t.pending = true;
            t.mapped.store(false, Ordering::Release);
        }
        self.drawn = true;
        self.tris = (drawn, c.tris);
    }

    /// Each caster static model's LOD from the camera at `eye` through
    /// the rigid ramp `(scale, bias)`, as the sun and spot shadow passes
    /// pick it (iw3mp.exe 0x63b3d0, cod4-world.md 9.10, 3.6). Call before
    /// [`Self::encode`] each frame.
    pub fn pick_smodel_lods(&mut self, casters: Option<&Casters>, eye: Vec3, ramp: (f32, f32)) {
        self.picks.clear();
        if let Some(c) = casters {
            self.picks.extend(c.smodels.iter().map(|m| {
                m.lod
                    .pick(eye.into(), ramp.0, ramp.1)
                    .and_then(|l| u8::try_from(l).ok())
            }));
        }
    }

    /// The spot lights' shadow maps (crate::cod4_spotshadow): steps the
    /// history of shadowed lights over `lights` (the candidates the spots
    /// `used` marks, scored from `eye` along `fwd`, `time` seconds), draws
    /// `casters` and `entities` from each into its tile of the atlas (after
    /// [`Self::encode`], whose clear it keeps) and points the receivers at
    /// them; with `settings.on` false or no casters the history empties
    /// and the receivers read none.
    #[expect(clippy::too_many_arguments)]
    pub fn encode_spot(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        casters: Option<(&Casters, &wgpu::Buffer)>,
        (entities, cf): (Option<&Entities<'_>>, &CastFrame<'_>),
        (lights, used): (&[Option<vcod_common::mapworld::ModelLightSource>], &[bool]),
        (eye, fwd, time): (Vec3, Vec3, f32),
        settings: &crate::cod4_spotshadow::Settings,
    ) {
        use crate::cod4_spotshadow as spot;
        let off = std::mem::size_of::<ReceiveUniform>() as u64;
        let Some((c, vertex_buf)) = casters.filter(|_| settings.on) else {
            if !self.spot.entries.is_empty() {
                queue.write_buffer(
                    &self.uniform,
                    off,
                    bytemuck::bytes_of(&SpotUniform::zeroed()),
                );
            }
            self.spot = Default::default();
            self.spot_static_key = Default::default();
            self.spot_tris = 0;
            return;
        };
        let before: Vec<usize> = self.spot.entries.iter().map(|e| e.light).collect();
        let picked = spot::candidates(lights, used, eye, fwd, settings);
        self.spot.update(&picked, used, time, settings);
        let now: Vec<usize> = self.spot.entries.iter().map(|e| e.light).collect();
        if now != before {
            log::debug!("cod4 spot shadow: lights {now:?}");
        }
        let entities = entities.filter(|e| settings.entities && !e.draws.is_empty());
        if let Some(e) = entities {
            self.ensure_entity(device, e);
        }
        let mut u = SpotUniform {
            adjust: spot::PIXEL_ADJUST,
            ..SpotUniform::zeroed()
        };
        let mut drawn = 0;
        let mut calls = 0;
        for (t, e) in self.spot.entries.iter().enumerate() {
            let Some(light) = lights.get(e.light).and_then(Option::as_ref) else {
                continue;
            };
            let v = spot::light_view(light, t as u32);
            u.tiles[t] = SpotTile {
                lookup: v.lookup.to_cols_array_2d(),
                origin: v.origin.extend(v.inv_far).to_array(),
                on: [1.0, e.fade, t as f32, 0.0],
            };
            // `shadowmapPolygonOffset`: (bias / 4, scale) in the stored
            // units (clip z), here over the far plane; half a 512 texel
            let part = PartitionUniform {
                view_proj: v.view_proj.to_cols_array_2d(),
                offset: [
                    settings.offset_bias * 0.25 * v.inv_far,
                    settings.offset_scale,
                    v.inv_far,
                    1.0 / spot::TILE as f32,
                ],
            };
            queue.write_buffer(&self.spot_parts[t].0, 0, bytemuck::bytes_of(&part));
            let size = spot::TILE;
            // the static casters (world surfaces and, under
            // `r_spotLightSModelShadows`, static models) only when the
            // tile's light or what it draws changed: they never move
            // `r_spotLightSModelShadows` 0 leaves the static models out
            let key = SpotStatic {
                casters: c.id,
                light: e.light,
                view_proj: v.view_proj.to_cols_array().map(f32::to_bits),
                smodels: settings.smodels,
                offset: [
                    settings.offset_bias.to_bits(),
                    settings.offset_scale.to_bits(),
                ],
            };
            let held = matches!(&self.spot_static_key[t],
                Some((k, picked)) if *k == key && picked.holds(&self.picks));
            if !held {
                let (smodel_runs, picked) = picked_smodels(c, &self.picks, |lo, hi| {
                    settings.smodels && !spot::culls(&v.planes, lo, hi)
                });
                self.spot_static_key[t] = Some((key, picked));
                self.spot_redraws += 1;
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("cod4 spot static"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &self.spot_static[t].0,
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
                pass.set_bind_group(0, &self.spot_parts[t].1, &[]);
                drawn += draw_casters(
                    &mut pass,
                    (c, vertex_buf),
                    (&self.solid, &self.cut),
                    cf,
                    |r| !spot::culls(&v.planes, r.lo, r.hi),
                    &smodel_runs,
                );
            }
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("cod4 spot shadow"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.atlas_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let y = t as u32 * size;
            pass.set_viewport(SPOT_X as f32, y as f32, size as f32, size as f32, 0.0, 1.0);
            pass.set_scissor_rect(SPOT_X, y, size, size);
            // the cached static depth, then the entities in the light's frustum
            pass.set_pipeline(&self.spot_blit);
            pass.set_bind_group(0, &self.spot_static[t].1, &[]);
            pass.draw(0..3, 0..1);
            calls += 1;
            if let (Some(e), Some(pipes)) = (entities, &self.entity) {
                pass.set_bind_group(0, &self.spot_parts[t].1, &[]);
                calls += draw_entities(&mut pass, (e, cf), pipes, |d| {
                    d.bounds
                        .is_none_or(|(lo, hi)| !spot::culls(&v.planes, lo, hi))
                });
            }
        }
        queue.write_buffer(&self.uniform, off, bytemuck::bytes_of(&u));
        crate::frame_prof::count(crate::frame_prof::Count::ShadowDraws, calls);
        self.spot_tris = drawn;
    }

    /// The most spot tiles [`Self::encode_spot`] can draw this frame under
    /// `settings`: the tiles held or `sm_maxLights`, whichever is more (a
    /// held tile fades out under a lowered `sm_maxLights`); 0 with spot
    /// shadows off.
    pub fn spot_tiles_bound(&self, settings: &crate::cod4_spotshadow::Settings) -> usize {
        if !settings.on {
            return 0;
        }
        let held = self.spot.entries.len();
        held.max(settings.max_lights)
            .min(crate::cod4_spotshadow::MAX_LIGHTS)
    }

    /// The shadowed spot lights and their fades, a tile each.
    #[cfg(test)]
    pub fn spots(&self) -> Vec<(usize, f32)> {
        self.spot
            .entries
            .iter()
            .map(|e| (e.light, e.fade))
            .collect()
    }

    /// The F3 line of the spot lights' maps.
    pub fn spot_line(&self) -> String {
        if self.spot.entries.is_empty() {
            return "spotshadow off".into();
        }
        let lights: Vec<String> = self
            .spot
            .entries
            .iter()
            .map(|e| format!("{}:{:.2}", e.light, e.fade))
            .collect();
        format!(
            "spotshadow lights {}  static {}k tris  redraws {}",
            lights.join(" "),
            self.spot_tris / 1000,
            self.spot_redraws
        )
    }

    /// Starts the timestamps' readback; call after the frame's submit.
    pub fn after_submit(&mut self) {
        let Some(t) = self.timer.as_mut().filter(|t| t.pending) else {
            return;
        };
        if t.mapped.load(Ordering::Acquire) {
            let ticks: Option<Vec<u64>> = t
                .readback
                .get_mapped_range(..)
                .ok()
                .map(|v| bytemuck::cast_slice(&v).to_vec());
            t.readback.unmap();
            t.mapped.store(false, Ordering::Release);
            t.pending = false;
            t.mapping = false;
            if let Some(ticks) = ticks {
                let ms = ticks[1].wrapping_sub(ticks[0]) as f32 * t.period_ns / 1e6;
                self.gpu_ms = if self.gpu_ms == 0.0 {
                    ms
                } else {
                    self.gpu_ms * 0.9 + ms * 0.1
                };
            }
            return;
        }
        if t.mapping {
            return;
        }
        t.mapping = true;
        let flag = t.mapped.clone();
        t.readback.map_async(wgpu::MapMode::Read, .., move |r| {
            if r.is_ok() {
                flag.store(true, Ordering::Release);
            }
        });
    }

    /// The F3 line: on or off, the world casters' triangles drawn into both
    /// partitions of all, the entity surfaces drawn into each, and both
    /// passes' GPU ms.
    pub fn debug_line(&self) -> String {
        if !self.drawn {
            return "sunshadow off".into();
        }
        let gpu = if self.timer.is_some() {
            format!("{:.2}ms", self.gpu_ms)
        } else {
            "-".into()
        };
        format!(
            "sunshadow sm_enable  casters {}k/{}k tris + {} ents  redraws {}  gpu {gpu}",
            self.tris.0 / 1000,
            self.tris.1 / 1000,
            self.entity_draws,
            self.sun_redraws
        )
    }

    /// The partitions' static layers redrawn so far, for a test.
    #[cfg(test)]
    pub fn sun_redraws(&self) -> u32 {
        self.sun_redraws
    }

    /// Whether the last encode drew the sun's atlas, and the sun and spot
    /// static layers redrawn so far, for the frame write log.
    #[cfg(test)]
    pub fn redraws(&self) -> (bool, u32, u32) {
        (self.drawn, self.sun_redraws, self.spot_redraws)
    }

    /// The atlas, for a test reading it back.
    #[cfg(test)]
    pub fn atlas(&self) -> &wgpu::Texture {
        &self.atlas
    }
}

impl Timer {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Timer> {
        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return None;
        }
        Some(Timer {
            queries: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("cod4 sun shadow timestamps"),
                ty: wgpu::QueryType::Timestamp,
                count: 2,
            }),
            resolve: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("cod4 sun shadow resolve"),
                size: 16,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            readback: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("cod4 sun shadow readback"),
                size: 16,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            pending: false,
            mapping: false,
            mapped: Arc::new(AtomicBool::new(false)),
            period_ns: queue.get_timestamp_period(),
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn key(instance: u32, base: i32, r: std::ops::Range<u32>, image: Option<u8>) -> CasterKey<u8> {
        CasterKey {
            instance,
            base_vertex: base,
            indices: r,
            image,
        }
    }

    /// Side of the cut tests' images and depth targets.
    pub(crate) const CUT_SIDE: u32 = 16;

    /// The cut tests' two colour maps: alpha 0 on the left half, then
    /// alpha 0 on the right half, two layers of one bucket.
    pub(crate) fn half_masks(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tables: &mut crate::renderer::tables::Tables,
    ) -> [u32; 2] {
        use vcod_common::assets::{Image, ImageData};
        [true, false].map(|left| {
            let px: Vec<u8> = (0..CUT_SIDE * CUT_SIDE)
                .flat_map(|i| {
                    let on_left = i % CUT_SIDE < CUT_SIDE / 2;
                    [255, 255, 255, if on_left == left { 0 } else { 255 }]
                })
                .collect();
            let img = Image {
                width: CUT_SIDE,
                height: CUT_SIDE,
                data: ImageData::Rgba8(px),
            };
            crate::renderer::bucket_image(&mut tables.images, (device, queue), None, &img, &[]).0
        })
    }

    /// A `CUT_SIDE` square depth target of `format`.
    pub(crate) fn cut_target(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: CUT_SIDE,
                height: CUT_SIDE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    }

    /// A depth-only pass over `view`, cleared to 1.
    pub(crate) fn cut_pass<'e>(
        enc: &'e mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
    ) -> wgpu::RenderPass<'e> {
        enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        })
    }

    /// Submits `enc` with a copy of `target` (32-bit float depth) and
    /// returns its texels, row by row.
    pub(crate) fn read_cut_depth(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mut enc: wgpu::CommandEncoder,
        target: &wgpu::Texture,
    ) -> Vec<f32> {
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(256 * CUT_SIDE),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::DepthOnly,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(CUT_SIDE),
                },
            },
            wgpu::Extent3d {
                width: CUT_SIDE,
                height: CUT_SIDE,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([enc.finish()]);
        readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let bytes = readback.slice(..).get_mapped_range().unwrap().to_vec();
        (0..CUT_SIDE * CUT_SIDE)
            .map(|i| {
                let at = ((i / CUT_SIDE) * 256 + (i % CUT_SIDE) * 4) as usize;
                f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
            })
            .collect()
    }

    /// Asserts `depth` holds `left` on the left half and `right` on the
    /// right, a texel off the middle either way, clear of the filter's
    /// blend.
    pub(crate) fn assert_halves(depth: &[f32], left: f32, right: f32) {
        for y in 0..CUT_SIDE {
            for x in 0..CUT_SIDE / 2 - 1 {
                let d = depth[(y * CUT_SIDE + x) as usize];
                assert_eq!(d, left, "left ({x}, {y})");
            }
            for x in CUT_SIDE / 2 + 1..CUT_SIDE {
                let d = depth[(y * CUT_SIDE + x) as usize];
                assert_eq!(d, right, "right ({x}, {y})");
            }
        }
    }

    /// The cut tests' two triangles over the whole target, u 0 to 1 left to
    /// right: the first at depth 0.5, the second at 0.25.
    pub(crate) const CUT_TRI_Z: [f32; 2] = [0.5, 0.25];

    /// Two one-triangle cut casters over the whole target in one
    /// multi-draw, the first at depth 0.5 over the left-transparent map,
    /// the second at 0.25 over the right-transparent one. Each cut run's
    /// first instance is its own image's handle, so the left half takes
    /// the second's depth and the right half the first's.
    #[test]
    fn cut_caster_reads_its_image_by_instance() {
        use crate::renderer::headless::test_device;
        let Some((device, queue)) = test_device() else {
            return;
        };
        let mut tables = crate::renderer::tables::Tables::new(&device, &queue);
        let [left_clear, right_clear] = half_masks(&device, &queue, &mut tables);
        tables.prepare(&device);
        let pass = SunShadowPass::new(&device, &queue, &tables.layout);
        // clip space is the world's
        let vert = |x: f32, y: f32, z: f32| {
            let mut v = [0.0f32; VERTEX_STRIDE as usize / 4];
            v[..5].copy_from_slice(&[x, y, z, (x + 1.0) * 0.5, 0.0]);
            v
        };
        let verts: Vec<_> = CUT_TRI_Z
            .iter()
            .flat_map(|&z| [vert(-1.0, -1.0, z), vert(3.0, -1.0, z), vert(-1.0, 3.0, z)])
            .collect();
        let init = |contents: &[u8], usage| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents,
                usage,
            })
        };
        let vbuf = init(bytemuck::cast_slice(&verts), wgpu::BufferUsages::VERTEX);
        let run = |range| Run {
            range,
            lo: Vec3::splat(-1.0),
            hi: Vec3::splat(3.0),
        };
        let casters = Casters {
            index_buf: init(
                bytemuck::cast_slice(&[0u32, 1, 2, 3, 4, 5]),
                wgpu::BufferUsages::INDEX,
            ),
            solid: Vec::new(),
            cuts: vec![(run(0..3), left_clear), (run(3..6), right_clear)],
            bounds: (Vec3::splat(-1.0), Vec3::splat(3.0)),
            tris: 2,
            id: 0,
            smodels: Vec::new(),
            max_draws: 2,
        };
        let u = PartitionUniform {
            view_proj: Mat4::IDENTITY.to_cols_array_2d(),
            offset: [0.0; 4],
        };
        queue.write_buffer(&pass.parts[0].0, 0, bytemuck::bytes_of(&u));
        let target = cut_target(&device, ATLAS_FORMAT);
        let draws = std::cell::RefCell::new(crate::renderer::FrameDraws::new(&device, 4));
        draws.borrow_mut().begin();
        let cf = CastFrame {
            tables: &tables.group,
            records: &tables.ent_records,
            draws: &draws,
        };
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut rp = cut_pass(&mut enc, &target.create_view(&Default::default()));
            rp.set_bind_group(0, &pass.parts[0].1, &[]);
            let pipes = (&pass.solid, &pass.cut);
            let tris = draw_casters(&mut rp, (&casters, &vbuf), pipes, &cf, |_| true, &[]);
            assert_eq!(tris, 2);
        }
        draws.borrow().flush(&queue);
        let depth = read_cut_depth(&device, &queue, enc, &target);
        assert_halves(&depth, CUT_TRI_Z[1], CUT_TRI_Z[0]);
    }

    /// One identity bone and the bone group's layout (`bones` at 0, the
    /// light sets at 1, as `dynamic::DynamicPass` binds them).
    pub(crate) fn identity_bones(
        device: &wgpu::Device,
    ) -> (wgpu::BindGroupLayout, wgpu::BindGroup) {
        let storage =
            |binding| crate::renderer::gpu_util::storage_ro(binding, wgpu::ShaderStages::VERTEX);
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[storage(0), storage(1)],
        });
        let init = |contents: &[u8]| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents,
                usage: wgpu::BufferUsages::STORAGE,
            })
        };
        let bone = init(bytemuck::cast_slice(&Mat4::IDENTITY.to_cols_array()));
        let lights = init(&[0u8; 256]);
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: bone.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: lights.as_entire_binding(),
                },
            ],
        });
        (layout, group)
    }

    /// The cut tests' two triangles as entity vertices (`CUT_TRI_Z`) in a
    /// pool vertex and `u16` index buffer, at the identity instance 0.
    pub(crate) fn cut_entity_geometry(
        device: &wgpu::Device,
        tables: &mut crate::renderer::tables::Tables,
    ) -> (wgpu::Buffer, wgpu::Buffer) {
        let vert = |x: f32, y: f32, z: f32| vcod_common::model::Vertex {
            pos: [x, y, z],
            normal: [0.0, 0.0, 1.0],
            uv: [(x + 1.0) * 0.5, 0.0],
            bone_indices: [0; 4],
            bone_weights: [1.0, 0.0, 0.0, 0.0],
            color: [255; 4],
            tangent: [0.0; 3],
            binormal: [0.0; 3],
        };
        let verts: Vec<_> = CUT_TRI_Z
            .iter()
            .flat_map(|&z| [vert(-1.0, -1.0, z), vert(3.0, -1.0, z), vert(-1.0, 3.0, z)])
            .collect();
        let init = |contents: &[u8], usage| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents,
                usage,
            })
        };
        tables.instances.push(crate::renderer::InstanceRaw {
            transform: Mat4::IDENTITY.to_cols_array(),
            bone_base: 0,
            light_set: 0,
            time_offset: 0.0,
            _pad: 0,
        });
        (
            init(bytemuck::cast_slice(&verts), wgpu::BufferUsages::VERTEX),
            init(
                bytemuck::cast_slice(&[0u16, 1, 2, 3, 4, 5]),
                wgpu::BufferUsages::INDEX,
            ),
        )
    }

    /// The entity twin of [`cut_caster_reads_its_image_by_instance`]: two
    /// alpha-tested entity surfaces of one instance, joined into one
    /// multi-draw on the cut pipeline. Each record carries its own
    /// surface's image, so each half takes the depth of the surface whose
    /// map is opaque there.
    #[test]
    fn entity_cut_caster_reads_its_records_image() {
        use crate::renderer::headless::test_device;
        let Some((device, queue)) = test_device() else {
            return;
        };
        let mut tables = crate::renderer::tables::Tables::new(&device, &queue);
        let [left_clear, right_clear] = half_masks(&device, &queue, &mut tables);
        let (vb, ib) = cut_entity_geometry(&device, &mut tables);
        tables.ent_records.get_mut().reserve(&device, 2);
        tables.prepare(&device);
        let (bone_layout, bones) = identity_bones(&device);
        let mut pass = SunShadowPass::new(&device, &queue, &tables.layout);
        let u = PartitionUniform {
            view_proj: Mat4::IDENTITY.to_cols_array_2d(),
            offset: [0.0; 4],
        };
        queue.write_buffer(&pass.parts[0].0, 0, bytemuck::bytes_of(&u));
        let caster = |indices, cut| EntityCaster {
            indices,
            base_vertex: 0,
            instance: 0,
            cut: Some(cut),
            bounds: None,
        };
        let casters = [caster(0..3, left_clear), caster(3..6, right_clear)];
        let entities = Entities {
            draws: &casters,
            geo: GeometryBufs {
                world: None,
                pool: Some(GeomBuf {
                    vertices: &vb,
                    indices: &ib,
                    format: wgpu::IndexFormat::Uint16,
                }),
            },
            bones: &bones,
            bone_layout: &bone_layout,
        };
        pass.ensure_entity(&device, &entities);
        let target = cut_target(&device, ATLAS_FORMAT);
        let draws = std::cell::RefCell::new(crate::renderer::FrameDraws::new(&device, 4));
        draws.borrow_mut().begin();
        let cf = CastFrame {
            tables: &tables.group,
            records: &tables.ent_records,
            draws: &draws,
        };
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut rp = cut_pass(&mut enc, &target.create_view(&Default::default()));
            rp.set_bind_group(0, &pass.parts[0].1, &[]);
            let pipes = pass.entity.as_ref().expect("made above");
            let calls = draw_entities(&mut rp, (&entities, &cf), pipes, |_| true);
            assert_eq!(calls, 2, "one draw a surface: their images differ");
        }
        tables.flush(&queue);
        draws.borrow().flush(&queue);
        let depth = read_cut_depth(&device, &queue, enc, &target);
        assert_halves(&depth, CUT_TRI_Z[1], CUT_TRI_Z[0]);
    }

    fn plan(keys: &[CasterKey<u8>]) -> Vec<JoinedDraw<u8>> {
        let mut draws = Vec::new();
        plan_draws(keys.iter().cloned(), |d| draws.push(d));
        draws
    }

    fn draw(
        r: std::ops::Range<u32>,
        instances: std::ops::Range<u32>,
        image: Option<u8>,
    ) -> JoinedDraw<u8> {
        JoinedDraw {
            indices: r,
            base_vertex: 0,
            instances,
            image,
        }
    }

    /// Abutting ranges of one instance on the same image join; a gap,
    /// another base vertex, instance, image or a solid cut starts a draw
    /// (TEST-051, cod4-client-perf.md 38).
    #[test]
    fn entity_caster_draws_join_only_on_the_same_state() {
        let joined = plan(&[key(0, 0, 0..6, None), key(0, 0, 6..12, None)]);
        assert_eq!(joined, [draw(0..12, 0..1, None)]);
        for (second, why) in [
            (key(0, 0, 9..12, None), "a gap"),
            (key(0, 4, 6..12, None), "another base vertex"),
            (key(1, 0, 6..12, None), "another instance"),
        ] {
            let draws = plan(&[key(0, 0, 0..6, None), second.clone()]);
            assert_eq!(draws.len(), 2, "{why}: {draws:?}");
        }
        let cut = plan(&[key(0, 0, 0..6, Some(7)), key(0, 0, 6..12, Some(8))]);
        assert_eq!(cut, [draw(0..6, 0..1, Some(7)), draw(6..12, 0..1, Some(8))]);
        let same = plan(&[key(0, 0, 0..6, Some(7)), key(0, 0, 6..12, Some(7))]);
        assert_eq!(same, [draw(0..12, 0..1, Some(7))]);
        let mixed = plan(&[key(0, 0, 0..6, Some(7)), key(0, 0, 6..12, None)]);
        assert_eq!(mixed, [draw(0..6, 0..1, Some(7)), draw(6..12, 0..1, None)]);
    }

    /// The next instance's same draw on the same image joins as an
    /// instance range; a gap in the instances, other indices or another
    /// image starts a draw (cod4-client-perf.md 41.2).
    #[test]
    fn entity_caster_draws_of_the_next_instance_join_as_instances() {
        let two = |a, b| {
            let mut v = Vec::new();
            for i in [a, b] {
                v.push(key(i, 0, 0..6, None));
                v.push(key(i, 0, 6..12, None));
            }
            v
        };
        assert_eq!(plan(&two(3, 4)), [draw(0..12, 3..5, None)]);
        let gap = plan(&two(3, 5));
        assert_eq!(gap.len(), 2, "{gap:?}");
        let other = plan(&[key(0, 0, 0..6, None), key(1, 0, 0..9, None)]);
        assert_eq!(other.len(), 2, "{other:?}");
        let images = plan(&[key(0, 0, 0..6, Some(1)), key(1, 0, 0..6, Some(2))]);
        assert_eq!(images.len(), 2, "{images:?}");
    }
}
