//! Live entities and the view weapon: dynamic model upload, instance packing,
//! placement, LOD and light picks, the entity draw order and the viewmodel
//! pass.

use super::*;
use crate::fx::sim::FxModel;
use crate::renderer::geometry_pool::{GeometryPool, PoolRange, START_INDICES, START_VERTS};
use crate::renderer::gpu_util;
use crate::renderer::image_buckets::{Handle, WHITE};
use crate::renderer::tables::{EntRecord, Table};
use crate::renderer::upload::bucket_image;

/// The viewmodel shares the world's fov but has its own near plane, retail's
/// `r_znear_depthhack` default (docs/research/xmodel-v14-format.md, "The
/// view fov").
pub const VM_NEAR: f32 = 0.1;
pub(crate) const VM_FAR: f32 = 500.0;
/// The depth range's front slice the viewmodel is squeezed into, retail's
/// 0..0.2 for a depth-hack entity (CoDMP.exe 0x4d6a7e).
const VM_DEPTH_RANGE: f32 = 0.2;
/// 1.7 has 0..1/64 and its scene behind that (`iw3mp.exe` 0x631fb0). The scene here starts at 0,
/// so a slice this thin keeps all but the near plane itself behind the gun.
pub(crate) const COD4_VM_DEPTH_RANGE: f32 = 1.0 / 4096.0;
/// `proj` (64) + `model` (64) + the light set (656) + `misc` (16) +
/// `view_to_world` (64) + the camera's fog fields (48) + the point lights (128),
/// std140-compatible as is.
pub(super) const VM_UNIFORM_SIZE: u64 =
    VM_POINTS_OFFSET + std::mem::size_of::<crate::cod2_light::PointLights>() as u64;
/// The light set sits after the projection and motion transform.
pub(super) const VM_LIGHTS_OFFSET: u64 = 128;
/// `misc` (x identityLight, y 1 on CoD2, z the clock) follows the light set.
pub(super) const VM_MISC_OFFSET: u64 = VM_LIGHTS_OFFSET + std::mem::size_of::<GpuLightSet>() as u64;
/// The view's rotation back to the world, which a CoD2 probe set reads.
pub(super) const VM_VIEW_TO_WORLD_OFFSET: u64 = VM_MISC_OFFSET + 16;
/// The camera block's floats 20 to 32: the fog's mode, colour, density and range.
pub(super) const VM_FOG_OFFSET: u64 = VM_VIEW_TO_WORLD_OFFSET + 64;
/// The camera block's point lights.
pub(super) const VM_POINTS_OFFSET: u64 = VM_FOG_OFFSET + 48;
/// Matches `array<mat4x4<f32>, 128>` in viewmodel.wgsl.
pub(crate) const VM_BONE_COUNT: usize = 128;
pub(super) const VM_BONE_BUF_SIZE: u64 = (VM_BONE_COUNT * 64) as u64;

/// One entity or viewmodel surface in draw order.
#[derive(Clone, Copy)]
pub(super) struct EntDraw {
    /// Instance (or viewmodel part) and its surface.
    pub(super) inst: u32,
    pub(super) surf: u32,
    pub(super) sort: f32,
    pub(super) order: u32,
    /// `EntSkin::anchor`: where it draws among the world's on a sort tie.
    pub(super) anchor: u32,
    /// A viewmodel surface: depth-hack range and the view camera.
    pub(super) gun: bool,
}

/// `(instance, surface, material)` sorted as retail's key does: the material's
/// sort, its place among the model shaders, then the entity number; the gun
/// goes after the packet entities (docs/research/cod11-shader-scripts.md, §5).
pub(super) fn sorted_ent_draws<'a>(
    ents: impl Iterator<Item = (u32, u32, &'a EntSkin)>,
    gun: impl Iterator<Item = (u32, u32, &'a EntSkin)>,
) -> Vec<EntDraw> {
    let draw = |is_gun| {
        move |(inst, surf, sk): (u32, u32, &EntSkin)| EntDraw {
            inst,
            surf,
            sort: sk.sort,
            order: sk.order.get(),
            anchor: sk.anchor.get(),
            gun: is_gun,
        }
    };
    let mut out: Vec<EntDraw> = ents.map(draw(false)).chain(gun.map(draw(true))).collect();
    // stable: equal keys keep instance then surface order
    out.sort_by(draw_order);
    out
}

/// [`sorted_ent_draws`]' key.
fn draw_order(a: &EntDraw, b: &EntDraw) -> std::cmp::Ordering {
    a.sort
        .total_cmp(&b.sort)
        .then(a.order.cmp(&b.order))
        .then(a.gun.cmp(&b.gun))
}

/// Two lists sorted by [`draw_order`] as one, `a`'s first on a tie: what a
/// stable sort of `a` then `b` gives.
pub(super) fn merge_draws(
    a: impl IntoIterator<Item = EntDraw>,
    b: impl IntoIterator<Item = EntDraw>,
) -> Vec<EntDraw> {
    let (mut a, mut b) = (a.into_iter().peekable(), b.into_iter().peekable());
    let mut out = Vec::with_capacity(a.size_hint().0 + b.size_hint().0);
    loop {
        let next = match (a.peek(), b.peek()) {
            (Some(x), Some(y)) if draw_order(x, y).is_gt() => b.next(),
            (Some(_), _) => a.next(),
            (None, _) => b.next(),
        };
        match next {
            Some(d) => out.push(d),
            None => return out,
        }
    }
}

/// [`sorted_ent_draws`] kept from frame to frame: only the instances past the
/// first changed model sort again (cod4-client-perf.md 41).
#[derive(Default)]
pub(super) struct EntSorted {
    /// Per instance, its `DynamicPass::models` index.
    models: Vec<usize>,
    pub(super) draws: Vec<EntDraw>,
}

impl EntSorted {
    pub(super) fn update(&mut self, instances: &[(usize, InstanceRaw)], models: &[DynModel]) {
        self.update_by(instances.iter().map(|(m, _)| *m), |m| &models[m].skins);
    }

    /// [`Self::update`] over the instances' model indices, each model's
    /// skins by surface from `skins`.
    pub(super) fn update_by<'a>(
        &mut self,
        instances: impl ExactSizeIterator<Item = usize> + Clone,
        skins: impl Fn(usize) -> &'a [Rc<EntSkin>],
    ) {
        let n = instances.len();
        let held = self
            .models
            .iter()
            .zip(instances.clone())
            .take_while(|(a, b)| **a == *b)
            .count();
        if held == n && held == self.models.len() {
            return;
        }
        self.models.truncate(held);
        self.models.extend(instances.skip(held));
        let rest = sorted_ent_draws(
            self.models[held..].iter().enumerate().flat_map(|(j, &m)| {
                skins(m)
                    .iter()
                    .enumerate()
                    .map(move |(s, sk)| ((held + j) as u32, s as u32, &**sk))
            }),
            std::iter::empty(),
        );
        let kept = std::mem::take(&mut self.draws);
        self.draws = merge_draws(kept.into_iter().filter(|e| (e.inst as usize) < held), rest);
    }
}

/// The record of instance `inst` drawn with stage `st`, whose row in
/// `Tables::stages` is `stage`: a `$texturename` stage samples the
/// surface's `skin`.
pub(crate) fn ent_record(
    inst: u32,
    stage: u32,
    st: &crate::entity_material::EntStageDraw,
    skin: Handle,
) -> EntRecord {
    let image = match st.image {
        StageImage::Skin => skin,
        StageImage::Own(h) => h,
    };
    EntRecord {
        instance: inst,
        stage,
        image: image.0,
        _pad: 0,
    }
}

/// The stages one surface draws under `depth` (the prepass takes the first
/// alone), each with one record per instance.
pub(super) fn stage_records(
    skin: &EntSkin,
    image: Handle,
    instances: std::ops::Range<u32>,
    depth: Depth,
) -> impl Iterator<Item = (usize, impl ExactSizeIterator<Item = EntRecord>)> {
    let first_only = matches!(depth, Depth::Prepass | Depth::FloatZ | Depth::Points);
    skin.stages
        .iter()
        .enumerate()
        .take(if first_only { 1 } else { usize::MAX })
        .map(move |(si, st)| {
            let st = *st;
            let records = instances
                .clone()
                .map(move |i| ent_record(i, st.slot, &st, image));
            (si, records)
        })
}

/// Where an entity draw's records go: the frame's records table, or a
/// test's rows.
pub(super) trait RecordSink {
    /// Appends `recs` and returns the first one's index, or `None` when
    /// they do not fit what the frame reserved (the draw is skipped).
    fn push_records(&mut self, recs: impl ExactSizeIterator<Item = EntRecord>) -> Option<u32>;
}

impl RecordSink for Table<EntRecord> {
    fn push_records(&mut self, recs: impl ExactSizeIterator<Item = EntRecord>) -> Option<u32> {
        let first = self.push_reserved(recs);
        if first.is_none() {
            static SKIPPED: std::sync::Once = std::sync::Once::new();
            SKIPPED
                .call_once(|| log::warn!("entity records past the frame's reserve; draws skipped"));
        }
        first
    }
}

#[cfg(test)]
impl RecordSink for Vec<EntRecord> {
    fn push_records(&mut self, recs: impl ExactSizeIterator<Item = EntRecord>) -> Option<u32> {
        let first = self.len() as u32;
        self.extend(recs);
        Some(first)
    }
}

/// One surface's stage draws, back to back as retail's stage iterator draws
/// them: per stage `depth` takes, its index in the skin and one [`Args`]. A
/// stage whose records do not fit is left out.
pub(super) fn ent_stage_args(
    records: &mut impl RecordSink,
    skin: &EntSkin,
    image: Handle,
    base_vertex: i32,
    (indices, instances): (std::ops::Range<u32>, std::ops::Range<u32>),
    depth: Depth,
) -> impl Iterator<Item = (usize, Args)> {
    stage_records(skin, image, instances, depth).filter_map(move |(si, recs)| {
        let instance_count = recs.len() as u32;
        let first_instance = records.push_records(recs)?;
        Some((
            si,
            Args {
                index_count: indices.end - indices.start,
                instance_count,
                first_index: indices.start,
                base_vertex,
                first_instance,
            },
        ))
    })
}

/// One entity draw's reach: the items (or the prepass's entries) it
/// covers, its index range and its instances.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct EntJoin {
    pub(super) items: usize,
    pub(super) indices: std::ops::Range<u32>,
    pub(super) instances: std::ops::Range<u32>,
}

/// The draw entity item `items[k]` opens in the scene pass: the surfaces
/// [`ent_run`] joins and the instances [`ent_instances`] repeats
/// them on.
pub(super) fn ent_join(
    items: &[SortedItem],
    k: usize,
    draws: &[EntDraw],
    (surfaces, skins): (&[VmSurface], &[Rc<EntSkin>]),
    model_of: impl Fn(u32) -> usize,
    stops: &[Option<usize>],
) -> EntJoin {
    let SortedItem::Model(mi) = items[k] else {
        unreachable!("an entity run holds entity items")
    };
    let d = &draws[mi];
    let n = ent_run(items, k, draws, (surfaces, skins), stops);
    let surf = &surfaces[d.surf as usize];
    let last = &surfaces[d.surf as usize + n - 1];
    let r = ent_instances(
        items,
        (k, n),
        draws,
        model_of,
        skins[d.surf as usize].stages.len() == 1,
        stops,
    );
    EntJoin {
        items: n * r,
        indices: surf.first_index..last.first_index + last.index_count,
        instances: d.inst..d.inst + r as u32,
    }
}

/// What a prepass draw reads beside geometry: the first stage's cull bit, and
/// for a `floatZ` alpha test the stage row and image.
pub(super) type PrepassReads = (bool, Option<(u32, u32)>);

/// [`PrepassReads`] of a surface; without the alpha test `fs_floatz` reads
/// neither row nor image.
pub(super) fn prepass_reads(
    skin: &EntSkin,
    image: Handle,
    cull_of: impl Fn(usize) -> bool,
    depth: Depth,
) -> PrepassReads {
    let Some(st) = skin.stages.first() else {
        return (false, None);
    };
    let cut = (st.cut && matches!(depth, Depth::FloatZ)).then(|| {
        let r = ent_record(0, st.slot, st, image);
        (r.stage, r.image)
    });
    (cull_of(st.pipeline), cut)
}

/// The prepass's draw at `surfs[k]` (`surfs` is sorted): the
/// instance's next rigid surfaces with matching `reads`, whose indices follow
/// on, repeated over the next instances of the model.
pub(super) fn prepass_join(
    surfs: &[(u32, u32)],
    k: usize,
    (surfaces, skins): (&[VmSurface], &[Rc<EntSkin>]),
    model_of: impl Fn(u32) -> usize,
    reads: impl Fn(u32) -> PrepassReads,
) -> EntJoin {
    let rigid = |skin: &EntSkin| skin.stages.first().is_some_and(|st| st.rigid);
    let (i, s) = surfs[k];
    let surf = &surfaces[s as usize];
    let mut end = surf.first_index + surf.index_count;
    let mut n = 1;
    if rigid(&skins[s as usize]) {
        let first = reads(s);
        while let Some(&(i2, s2)) = surfs.get(k + n)
            && i2 == i
            && let Some(next) = surfaces.get(s2 as usize)
            && rigid(&skins[s2 as usize])
            && next.base_vertex == surf.base_vertex
            && next.first_index == end
            && reads(s2) == first
        {
            end += next.index_count;
            n += 1;
        }
    }
    let r = prepass_instances(surfs, (k, n), model_of);
    EntJoin {
        items: n * r,
        indices: surf.first_index..end,
        instances: i..i + r as u32,
    }
}

/// Draws one entity surface's stages ([`ent_stage_args`]) as draws of
/// `enc`'s runs from the geometry pool `geo`, each on its stage's
/// pipeline, or under `depth` the prepass's, culled as the stage is.
pub(super) fn draw_ent_stages(
    pass: &mut wgpu::RenderPass<'_>,
    (enc, draws): (&mut RunEncoder, &mut FrameDraws),
    geo: &GeometryBufs,
    mats: &EntityMaterials,
    records: &std::cell::RefCell<Table<EntRecord>>,
    (image, skin, base_vertex): (Handle, &EntSkin, i32),
    join: &EntJoin,
    depth: Depth,
) {
    let kind = match depth {
        Depth::Prepass | Depth::FloatZ => DrawKind::PrepassEnts,
        _ => DrawKind::Ents,
    };
    let mut records = records.borrow_mut();
    let ranges = (join.indices.clone(), join.instances.clone());
    for (si, a) in ent_stage_args(&mut *records, skin, image, base_vertex, ranges, depth) {
        let st = &skin.stages[si];
        let c = usize::from(mats.pipelines[st.pipeline].0.3);
        let pipeline = match depth {
            Depth::Prepass => &mats.prepass[c][0],
            Depth::FloatZ => &mats.floatz[c],
            Depth::Equal if si == 0 => &mats.prepass[c][1],
            Depth::Points => {
                let i = st.points.expect("the caller asked for a lit stage");
                &mats.pipelines[i].1[EntPass::World as usize]
            }
            _ => &mats.pipelines[st.pipeline].1[EntPass::World as usize],
        };
        let key = RunKey {
            pipeline: pipeline.clone(),
            geometry: Geometry::Pool,
        };
        enc.draw(pass, draws, geo, (&key, kind), a);
    }
}

/// The view model's stages that `depth` takes over one part's surface, drawn directly: each
/// stage pushes one record (`image` the surface's skin image; the view
/// model has no instance) and draws it.
pub(super) fn draw_vm_stages(
    pass: &mut wgpu::RenderPass<'_>,
    mats: &EntityMaterials,
    records: &std::cell::RefCell<Table<EntRecord>>,
    image: Handle,
    skin: &EntSkin,
    surf: &VmSurface,
    depth: Depth,
    census: &std::cell::Cell<PassCensus>,
) {
    let mut records = records.borrow_mut();
    let ranges = (surf.first_index..surf.first_index + surf.index_count, 0..1);
    for (si, a) in ent_stage_args(&mut *records, skin, image, surf.base_vertex, ranges, depth) {
        let st = &skin.stages[si];
        let key = match depth {
            Depth::Points => match st.points {
                Some(key) => key,
                None => continue,
            },
            _ => st.pipeline,
        };
        pass.set_pipeline(&mats.pipelines[key].1[EntPass::View as usize]);
        pass.draw_indexed(
            a.first_index..a.first_index + a.index_count,
            a.base_vertex,
            a.first_instance..a.first_instance + a.instance_count,
        );
        tally(census, |c| {
            c.pipelines += 1;
            c.gun += 1;
        });
    }
}

/// How many of `items` from `k` draw as one: the instance's next surfaces on
/// the same one-stage skin and bind group whose indices follow on. A run never
/// crosses a `stops` index, where a split or a depth copy goes.
pub(super) fn ent_run(
    items: &[SortedItem],
    k: usize,
    draws: &[EntDraw],
    (surfaces, skins): (&[VmSurface], &[Rc<EntSkin>]),
    stops: &[Option<usize>],
) -> usize {
    let SortedItem::Model(first) = items[k] else {
        return 1;
    };
    let d = &draws[first];
    let skin = &skins[d.surf as usize];
    if skin.stages.len() != 1 {
        return 1;
    }
    let mut end = &surfaces[d.surf as usize];
    let mut n = 1;
    while let Some(&SortedItem::Model(next)) = items.get(k + n) {
        let e = &draws[next];
        let Some(surf) = surfaces.get(e.surf as usize) else {
            break;
        };
        if e.gun
            || e.inst != d.inst
            || e.surf != d.surf + n as u32
            || stops.contains(&Some(k + n))
            || !Rc::ptr_eq(&skins[e.surf as usize], skin)
            || surf.skin != end.skin
            || surf.base_vertex != end.base_vertex
            || surf.first_index != end.first_index + end.index_count
        {
            break;
        }
        end = surf;
        n += 1;
    }
    n
}

/// How many instances repeat the run of `n` items at `k`, no stop among them.
/// One-stage skins only: a second stage would draw after every instance's
/// first.
pub(super) fn ent_instances(
    items: &[SortedItem],
    (k, n): (usize, usize),
    draws: &[EntDraw],
    model_of: impl Fn(u32) -> usize,
    one_stage: bool,
    stops: &[Option<usize>],
) -> usize {
    let SortedItem::Model(first) = items[k] else {
        return 1;
    };
    let d = &draws[first];
    if !one_stage || d.gun {
        return 1;
    }
    let model = model_of(d.inst);
    let repeats = |r: usize| {
        (0..n).all(|t| {
            let at = k + r * n + t;
            match items.get(at) {
                Some(&SortedItem::Model(m)) => {
                    let e = &draws[m];
                    !e.gun
                        && e.inst as usize == d.inst as usize + r
                        && e.surf as usize == d.surf as usize + t
                        && model_of(e.inst) == model
                        && !stops.contains(&Some(at))
                }
                _ => false,
            }
        })
    };
    let mut r = 1;
    while repeats(r) {
        r += 1;
    }
    r
}

/// [`ent_instances`] for the depth prepass, over one instance's `surfs[k..k +
/// n]`.
pub(super) fn prepass_instances(
    surfs: &[(u32, u32)],
    (k, n): (usize, usize),
    model_of: impl Fn(u32) -> usize,
) -> usize {
    let (inst, _) = surfs[k];
    let model = model_of(inst);
    let repeats = |r: usize| {
        (0..n).all(|t| {
            surfs.get(k + r * n + t).is_some_and(|&(i, s)| {
                i as usize == inst as usize + r && s == surfs[k + t].1 && model_of(i) == model
            })
        })
    };
    let mut r = 1;
    while repeats(r) {
        r += 1;
    }
    r
}

/// The uploaded surfaces [`Renderer::dynamic_model_hiding`] draws, by
/// index: those whose source surface (`VmSurface::src`) `keep` does not set
/// false. A surface past `keep`'s end stays.
pub(super) fn kept_surfaces(surfaces: &[VmSurface], keep: &[bool]) -> Vec<usize> {
    (0..surfaces.len())
        .filter(|&i| keep.get(surfaces[i].src as usize).copied().unwrap_or(true))
        .collect()
}

#[derive(Clone)]
pub(super) struct VmSurface {
    /// In the geometry pool's index buffer.
    pub(super) first_index: u32,
    pub(super) index_count: u32,
    /// In the geometry pool. The model's first row when all its vertices fit
    /// u16 indices, so neighbouring surfaces on one skin draw as one range
    /// ([`ent_run`]); else each surface's own.
    pub(super) base_vertex: i32,
    /// Its skin's index among the model's distinct skins, into
    /// `VmModel::skin_images` where they are filled.
    pub(super) skin: usize,
    /// Its index in the `model::Surface`s it was uploaded from (an empty
    /// one uploads nothing).
    pub(super) src: u32,
}

#[derive(Clone)]
pub(super) struct VmModel {
    pub(super) at: PoolRange,
    /// A view model part's rows, to put back after a map unload resets the pool
    /// ([`Self::realloc`]).
    pub(super) mesh: Option<Rc<VmMesh>>,
    /// Empty on a view model part, whose images are a map's (`VmPass::images`).
    pub(super) skin_images: Vec<Handle>,
    pub(super) surfaces: Vec<VmSurface>,
    pub(super) skins: Vec<String>,
    /// A view model part's; dynamic models pose through
    /// `DynamicPass::bone_buf`.
    pub(super) bones: Option<VmBones>,
}

/// A view model part's vertices and indices, its surfaces' offsets less its
/// [`PoolRange`].
pub(super) struct VmMesh {
    verts: Vec<VmVert>,
    indices: Vec<u16>,
}

impl VmModel {
    /// This view model part written into `pool` again, its surfaces moved
    /// onto the new rows.
    pub(super) fn realloc(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pool: &mut GeometryPool,
    ) -> VmModel {
        let mesh = self
            .mesh
            .as_ref()
            .expect("a view model part keeps its mesh");
        let at = pool.alloc(device, queue, &mesh.verts, &mesh.indices);
        let surfaces = self
            .surfaces
            .iter()
            .map(|s| VmSurface {
                first_index: s.first_index - self.at.first_index + at.first_index,
                base_vertex: s.base_vertex - self.at.base_vertex + at.base_vertex,
                ..s.clone()
            })
            .collect();
        VmModel {
            at,
            surfaces,
            ..self.clone()
        }
    }
}

#[derive(Clone)]
pub(super) struct VmBones {
    pub(super) buf: wgpu::Buffer,
    pub(super) bg: wgpu::BindGroup,
}

pub(super) struct VmPass {
    pub(super) uniform_layout: wgpu::BindGroupLayout,
    pub(super) uniform_buf: wgpu::Buffer,
    pub(super) uniform_bg: wgpu::BindGroup,
    pub(super) bone_layout: wgpu::BindGroupLayout,
    pub(super) models: Vec<Rc<VmModel>>,
    /// Per model, per surface; empty until resolved against this map's entity
    /// materials.
    pub(super) skins: Vec<Vec<Rc<EntSkin>>>,
    /// Per model, per surface, resolved with `skins`.
    pub(super) images: Vec<Vec<Handle>>,
    /// By name, uploaded once a map: the buckets forget them at
    /// [`Renderer::unload_world`], which the drawn `models` outlive.
    pub(super) skin_images: HashMap<String, Handle>,
    /// Parts uploaded since the last map unload, by [`vm_cache_key`], so a
    /// switch back to a gun skips the upload. Only one view model draws at a
    /// time, so parts can share their bone buffer.
    pub(super) cache: HashMap<String, Rc<VmModel>>,
    /// Parts uploaded inside `set_viewmodel`: none once a level's view weapons
    /// are preloaded (cod2-client-perf.md, "The view weapon's first draw").
    pub(super) first_uses: usize,
}

/// LOD name plus skins: the hands files share one mesh and differ only in
/// their sleeve skins.
pub(super) fn vm_cache_key(m: &model::Model) -> String {
    format!("{}|{}", m.name, m.materials().join("|"))
}

/// Each player is 4-7 part instances, so 32 players plus corpses and dropped
/// weapons land at 200-280; a CoD4 map's dynents add up to 1901 unskinned
/// ones (cod4-client-perf.md 41).
pub(super) const MAX_DYNAMIC_INSTANCES: usize = 4096;
/// Skinned instances the bone buffer holds, each up to [`MAX_INSTANCE_BONES`].
pub(super) const MAX_SKINNED_INSTANCES: usize = 512;
// mp_shipment's dynents must leave room for every entity besides them.
const _: () = assert!(MAX_DYNAMIC_INSTANCES >= 1901 + MAX_SKINNED_INSTANCES);
// Every instance has its own block, and the view model the last one.
const _: () = assert!(entity_light::COD4_VOLUME_BLOCKS as usize > MAX_DYNAMIC_INSTANCES);
/// Unskinned instances point at a shared identity block of this many matrices.
pub const MAX_INSTANCE_BONES: usize = 128;

/// Index into the renderer's dynamic model table, valid until the next
/// [`Renderer::unload_world`]: a handle from an older map draws nothing.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ModelHandle {
    pub(crate) index: usize,
    /// The table's [`DynamicPass::epoch`] when the handle was made.
    epoch: u32,
}

impl ModelHandle {
    /// A handle of the first map's table, for tests without a GPU.
    #[cfg(test)]
    pub(crate) fn first_map(index: usize) -> Self {
        ModelHandle { index, epoch: 0 }
    }

    /// Its index into a table of `len` handles at `epoch`, if it is one of them.
    pub(super) fn live(self, epoch: u32, len: usize) -> Option<usize> {
        (self.epoch == epoch && self.index < len).then_some(self.index)
    }
}

/// `bones: None` draws the baked bind pose; `Some` is truncated at [`MAX_INSTANCE_BONES`].
pub struct DynamicModelInstance {
    pub model: ModelHandle,
    pub transform: glam::Mat4,
    pub bones: Option<Vec<glam::Mat4>>,
    /// Where the light grid is sampled: the refEntity's lighting origin.
    pub light_origin: glam::Vec3,
    /// The material clock in seconds when the refEntity carries its own
    /// `shaderTime` (a UO vehicle's treads and tyres); `None` runs the
    /// frame's.
    pub shader_time: Option<f32>,
    /// The refEntity scale (+0x40) the LOD distance is divided by, 0 for
    /// none: an effect's debris model's size, 0 for every entity
    /// (xmodel-v14-format.md 5.3.2).
    pub lod_scale: f32,
    /// The refEntity's `shaderRGBA` is white: a player and a corpse. Every other model leaves it
    /// zero (cgame 0x30028210, 0x30028400; cod11-shader-scripts.md 3).
    pub white: bool,
}

impl DynamicModelInstance {
    /// An effect's model element, uploaded as `model`.
    pub fn of_effect(m: &FxModel, model: ModelHandle, light_origin: glam::Vec3) -> Self {
        let [f, l, u] = m.axis.map(|a| a.extend(0.0));
        DynamicModelInstance {
            model,
            transform: glam::Mat4::from_cols(f, l, u, m.origin.extend(1.0)),
            bones: None,
            light_origin,
            shader_time: None,
            lod_scale: m.lod_scale,
            white: false,
        }
    }
}

/// Per-instance vertex data. `bone_base` 0 is the shared identity block.
#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub struct InstanceRaw {
    pub transform: [f32; 16],
    pub bone_base: u32,
    /// Index into the frame's light sets.
    pub light_set: u32,
    /// Seconds this instance's material clock runs ahead of the frame's.
    pub time_offset: f32,
    /// 1 for [`DynamicModelInstance::white`].
    pub white: u32,
}

// The instance vertex layout below hardcodes this stride.
const _: () = assert!(std::mem::size_of::<InstanceRaw>() == 80);

/// Bone buffer slot 0 is a [`MAX_INSTANCE_BONES`]-matrix identity block and
/// `None` bone sets point there.
pub fn pack_instances<'a>(
    instances: impl Iterator<Item = (&'a glam::Mat4, Option<&'a [glam::Mat4]>)>,
) -> (Vec<InstanceRaw>, Vec<[f32; 16]>) {
    static BONE_CAP_WARNED: std::sync::Once = std::sync::Once::new();

    let mut mats: Vec<[f32; 16]> = vec![glam::Mat4::IDENTITY.to_cols_array(); MAX_INSTANCE_BONES];
    let mut raw = Vec::with_capacity(instances.size_hint().0);
    for (transform, bones) in instances {
        let bone_base = match bones {
            None => 0u32,
            Some(bones) => {
                let base = mats.len() as u32;
                let bones = if bones.len() > MAX_INSTANCE_BONES {
                    BONE_CAP_WARNED.call_once(|| {
                        log::warn!(
                            "dynamic instance bone set exceeds {MAX_INSTANCE_BONES} bones; truncating"
                        );
                    });
                    &bones[..MAX_INSTANCE_BONES]
                } else {
                    bones
                };
                mats.extend(bones.iter().map(glam::Mat4::to_cols_array));
                base
            }
        };
        raw.push(InstanceRaw {
            transform: transform.to_cols_array(),
            bone_base,
            light_set: 0,
            time_offset: 0.0,
            white: 0,
        });
    }
    (raw, mats)
}

/// `bone_sets[i]` belongs to `set_viewmodel` model i. Absent or empty leaves
/// that model's GPU buffer as it was.
pub struct VmDraw {
    pub transform: glam::Mat4,
    /// World-space lighting origin: the eye, `ps.origin` plus
    /// `viewHeightCurrent` (cgame 0x30036cf0).
    pub light_origin: glam::Vec3,
    /// Horizontal degrees, the world view's own.
    pub fov_x: f32,
    pub bone_sets: Vec<Vec<glam::Mat4>>,
}

/// A CoD4 map's entity lighting: the grid lookup, the sun and the spot
/// and omni lights.
pub(super) struct Cod4EntityLight {
    pub(super) lighter: vcod_common::mapworld::EntityLighter,
    pub(super) sun_dir: glam::Vec3,
    pub(super) sun_colour: glam::Vec3,
    pub(super) lights: Vec<Option<vcod_common::mapworld::ModelLightSource>>,
    /// Last frame's lookups in set order, kept as 1.7 keeps a model's block
    /// while its lighting origin holds (cod4-world.md 3.3).
    kept: Vec<(LightKey, vcod_common::mapworld::EntityLight)>,
    /// Last frame's sets and blocks, by set: set `i` is `kept[i]` packed
    /// for its block at `identity`'s bits.
    pub(super) sets: Vec<GpuLightSet>,
    blocks: Vec<[[u8; 4]; 64]>,
    identity: u32,
    /// A light entity changed [`Self::lights`] since the last
    /// [`Self::frame_sets`], which packs every set again.
    pub(super) repack: bool,
}

/// A lookup's lighting origin and world box, by their bits: the lighter is
/// a function of the two alone (the world's clip map, no movers).
pub(super) type LightKey = ([u32; 3], [u32; 6]);

fn light_key(origin: glam::Vec3, [lo, hi]: [glam::Vec3; 2]) -> LightKey {
    let bits = |v: glam::Vec3| v.to_array().map(f32::to_bits);
    let (lo, hi) = (bits(lo), bits(hi));
    (bits(origin), [lo[0], lo[1], lo[2], hi[0], hi[1], hi[2]])
}

impl Cod4EntityLight {
    pub(super) fn new(
        lighter: vcod_common::mapworld::EntityLighter,
        sun_dir: glam::Vec3,
        sun_colour: glam::Vec3,
        lights: Vec<Option<vcod_common::mapworld::ModelLightSource>>,
    ) -> Self {
        Cod4EntityLight {
            lighter,
            sun_dir,
            sun_colour,
            lights,
            kept: Vec::new(),
            sets: Vec::new(),
            blocks: Vec::new(),
            identity: 0,
            repack: false,
        }
    }

    /// The light set of a model lit from `origin` whose world box is
    /// `bounds` (mins, maxs), naming entity volume block `block`, and the
    /// texels that block takes.
    pub(super) fn set(
        &self,
        origin: glam::Vec3,
        bounds: [glam::Vec3; 2],
        block: u32,
        identity_light: f32,
    ) -> (GpuLightSet, [[u8; 4]; 64]) {
        let light = (self.lighter.0)(origin.to_array(), bounds.map(|v| v.to_array()));
        (self.pack(&light, block, identity_light), light.texels)
    }

    fn pack(
        &self,
        light: &vcod_common::mapworld::EntityLight,
        block: u32,
        identity_light: f32,
    ) -> GpuLightSet {
        let source = self
            .lights
            .get(usize::from(light.primary))
            .and_then(Option::as_ref);
        entity_light::pack_cod4(
            light,
            block,
            self.sun_dir,
            self.sun_colour,
            source,
            identity_light,
        )
    }

    /// The frame's set and block per `(origin, box)`, set `i` naming block `i`.
    /// A pair looked up last frame reuses that lookup. Returns the sets that
    /// may differ from last frame's.
    pub(super) fn frame_sets(
        &mut self,
        origins: &[(glam::Vec3, [glam::Vec3; 2])],
        identity_light: f32,
    ) -> std::ops::Range<usize> {
        let repack = std::mem::take(&mut self.repack) || identity_light.to_bits() != self.identity;
        self.identity = identity_light.to_bits();
        // by key, built at the first set whose place in the list moved
        let mut by_key: Option<BitsMap<LightKey, usize>> = None;
        let mut fresh = Vec::new();
        for (i, &(o, b)) in origins.iter().enumerate() {
            let key = light_key(o, b);
            let at = match self.kept.get(i) {
                Some((k, _)) if *k == key => {
                    if !repack {
                        continue;
                    }
                    Some(i)
                }
                _ => by_key
                    .get_or_insert_with(|| {
                        self.kept
                            .iter()
                            .enumerate()
                            .map(|(j, (k, _))| (*k, j))
                            .collect()
                    })
                    .get(&key)
                    .copied(),
            };
            let light = match at {
                Some(j) => self.kept[j].1,
                None => (self.lighter.0)(o.to_array(), b.map(|v| v.to_array())),
            };
            fresh.push((i, key, light));
        }
        let n = origins.len();
        self.kept.truncate(n);
        self.sets.truncate(n);
        self.blocks.truncate(n);
        let changed = fresh.first().map_or(n, |f| f.0)..fresh.last().map_or(n, |f| f.0 + 1);
        for (i, key, light) in fresh {
            let set = self.pack(&light, i as u32, identity_light);
            if i < self.kept.len() {
                self.kept[i] = (key, light);
                self.sets[i] = set;
                self.blocks[i] = light.texels;
            } else {
                // every set past the old end is fresh, in order
                debug_assert_eq!(i, self.kept.len());
                self.kept.push((key, light));
                self.sets.push(set);
                self.blocks.push(light.texels);
            }
        }
        changed
    }

    pub(super) fn sets(&self) -> &[GpuLightSet] {
        &self.sets
    }

    pub(super) fn blocks(&self) -> &[[[u8; 4]; 64]] {
        &self.blocks
    }
}

/// A buffer's contents as last written, so a frame writes only the span
/// that changed since.
pub(super) struct Written<T>(Vec<T>);

impl<T> Default for Written<T> {
    fn default() -> Self {
        Written(Vec::new())
    }
}

impl<T: bytemuck::Pod> Written<T> {
    /// Writes `new` from offset 0 where it differs from the last write;
    /// returns the bytes written.
    pub(super) fn write(&mut self, queue: &wgpu::Queue, buf: &wgpu::Buffer, new: &[T]) -> usize {
        self.write_within(queue, buf, new, 0..new.len())
    }

    /// [`Self::write`] when only the elements in `maybe` (and any past the
    /// last write's end) can differ from the last write.
    pub(super) fn write_within(
        &mut self,
        queue: &wgpu::Queue,
        buf: &wgpu::Buffer,
        new: &[T],
        maybe: std::ops::Range<usize>,
    ) -> usize {
        let Some(span) = write_span(&self.0, new, maybe) else {
            return 0;
        };
        let bytes: &[u8] = bytemuck::cast_slice(&new[span.clone()]);
        queue.write_buffer(buf, (span.start * size_of::<T>()) as u64, bytes);
        // the span holds every element past the old end
        self.0.resize(new.len(), T::zeroed());
        self.0[span.clone()].copy_from_slice(&new[span]);
        bytes.len()
    }
}

/// `VCOD_WRITE_ALL=1`: the entity lists (light sets, instances, bones,
/// volume blocks) are written whole each frame, not their changed span
/// (cod4-client-perf.md 42.1's A/B).
fn write_all() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("VCOD_WRITE_ALL").is_ok_and(|v| v == "1"))
}

/// [`changed_span_within`], or all of `new` under [`write_all`].
pub(crate) fn write_span<T: bytemuck::Pod>(
    old: &[T],
    new: &[T],
    maybe: std::ops::Range<usize>,
) -> Option<std::ops::Range<usize>> {
    if write_all() {
        return (!new.is_empty()).then_some(0..new.len());
    }
    let span = changed_span_within(old, new, maybe);
    #[cfg(test)]
    assert_eq!(
        span,
        changed_span(old, new),
        "an element outside the hint changed"
    );
    span
}

/// The least range of `new` holding every element whose bytes differ from
/// `old`'s or that `old` lacks; `None` when there is none.
pub(crate) fn changed_span<T: bytemuck::Pod>(
    old: &[T],
    new: &[T],
) -> Option<std::ops::Range<usize>> {
    let same = |a: &T, b: &T| bytemuck::bytes_of(a) == bytemuck::bytes_of(b);
    let common = old.len().min(new.len());
    let start = (0..common)
        .find(|&i| !same(&old[i], &new[i]))
        .unwrap_or(common);
    if start == new.len() {
        return None;
    }
    let end = if new.len() > old.len() {
        new.len()
    } else {
        (start..new.len())
            .rev()
            .find(|&i| !same(&old[i], &new[i]))
            .expect("start differs")
            + 1
    };
    Some(start..end)
}

/// [`changed_span`] when the elements both hold outside `maybe` are known
/// to be the same: only `maybe` is compared.
pub(crate) fn changed_span_within<T: bytemuck::Pod>(
    old: &[T],
    new: &[T],
    maybe: std::ops::Range<usize>,
) -> Option<std::ops::Range<usize>> {
    let a = maybe.start.min(old.len()).min(new.len());
    let b = if new.len() > old.len() {
        new.len()
    } else {
        maybe.end.clamp(a, new.len())
    };
    let span = changed_span(&old[a..b.min(old.len())], &new[a..b])?;
    Some(span.start + a..span.end + a)
}

/// FxHash's step over a key's 32-bit words: the light picks key a few
/// hundred float triples a frame, where SipHash's cost shows.
#[derive(Default)]
pub(super) struct BitsHasher(u64);

impl BitsHasher {
    fn add(&mut self, w: u64) {
        self.0 = (self.0.rotate_left(5) ^ w).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

impl std::hash::Hasher for BitsHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for c in bytes.chunks(4) {
            let mut w = [0u8; 4];
            w[..c.len()].copy_from_slice(c);
            self.add(u64::from(u32::from_le_bytes(w)));
        }
    }

    fn write_u32(&mut self, i: u32) {
        self.add(u64::from(i));
    }

    fn write_usize(&mut self, i: usize) {
        self.add(i as u64);
    }
}

/// A map keyed by float bits, hashed by [`BitsHasher`].
pub(super) type BitsMap<K, V> = HashMap<K, V, std::hash::BuildHasherDefault<BitsHasher>>;

/// Live snapshot entities: xmodels uploaded once with the bind pose baked in,
/// their transforms streamed through `Tables::instances`.
pub(super) struct DynamicPass {
    pub(super) bone_layout: wgpu::BindGroupLayout,
    /// The identity block, then each skinned instance's bones; sized for every
    /// instance at the cap.
    pub(super) bone_buf: wgpu::Buffer,
    pub(super) bone_bg: wgpu::BindGroup,
    /// Indexed by [`ModelHandle`].
    pub(super) handles: Vec<DynHandle>,
    /// Bumped by each [`Renderer::unload_world`], so the old map's handles no
    /// longer index `handles`.
    pub(super) epoch: u32,
    /// One per uploaded LOD and per hidden-part view of one.
    pub(super) models: Vec<DynModel>,
    pub(super) uploads: usize,
    /// This frame's instances before the LOD pick.
    pub(super) placed: Vec<Placed>,
    /// `(models index, packed instance)`; position here is the row in
    /// `Tables::instances`.
    pub(super) instances: Vec<(usize, InstanceRaw)>,
    pub(super) instance_src: Vec<usize>,
    pub(super) lod_counts: LodCounts,
    pub(super) bone_mats: Vec<[f32; 16]>,
    /// Per instance, its index in `placed`.
    pub(super) instance_placed: Vec<usize>,
    pub(super) placed_boxes: PlacedBoxes,
    /// In draw order, before the view cull.
    pub(super) ent_sorted: EntSorted,
    /// The `EntityMaterials::order_epoch` `ent_sorted` was sorted under.
    pub(super) ent_sorted_epoch: u32,
    /// Per instance, where its lights are picked.
    pub(super) light_origins: Vec<glam::Vec3>,
    /// CoD4: each instance's posed world box (mins, maxs).
    pub(super) light_boxes: Vec<(glam::Vec3, glam::Vec3)>,
    /// One per distinct lighting origin this frame.
    pub(super) light_buf: wgpu::Buffer,
    pub(super) light_written: Written<GpuLightSet>,
    pub(super) bone_written: Written<[f32; 16]>,
    /// `None` with no map.
    pub(super) lighting: Option<StaticLighting>,
    /// A CoD2 map's, used in place of `lighting`.
    pub(super) cod2_light: Option<crate::cod2_light::Cod2Lighting>,
    /// A CoD4 map's, for its entities and view model (cod4-world.md 3.3).
    pub(super) cod4_light: Option<Cod4EntityLight>,
    pub(super) materials: EntityMaterials,
    /// Each skin's image in the tables' buckets, by name, uploaded once a map.
    pub(super) skin_images: HashMap<String, Handle>,
    pub(super) pool: GeometryPool,
}

/// A dynamic model and, per drawn surface, its material.
pub(super) struct DynModel {
    pub(super) vm: VmModel,
    pub(super) skins: Vec<Rc<EntSkin>>,
    /// Some surface takes the light grid; an unlit model skips the pick.
    pub(super) lit: bool,
    /// No stage's shader moves its vertices: the posed box bounds them.
    pub(super) rigid: bool,
    pub(super) tris: usize,
}

impl DynModel {
    fn new(vm: VmModel, skins: Vec<Rc<EntSkin>>) -> DynModel {
        DynModel {
            lit: skins.iter().any(|s| s.lit),
            rigid: skins.iter().all(|s| s.stages.iter().all(|st| st.rigid)),
            tris: vm.surfaces.iter().map(|s| s.index_count as usize / 3).sum(),
            vm,
            skins,
        }
    }
}

/// An uploaded xmodel: `Model::lod_dists`, and per LOD its `DynModel`
/// (`None` when that LOD has nothing to draw).
pub(super) struct DynHandle {
    pub(super) dists: Vec<f32>,
    pub(super) lods: Vec<Option<usize>>,
    /// Per bone LOD 0 weights any vertex to, the box of those vertices in
    /// model space: posed by the bone's skin matrix, their union bounds
    /// the posed mesh (`cod2_cookie::Candidate`).
    pub(super) bone_boxes: Vec<(u8, glam::Vec3, glam::Vec3)>,
    /// The same over every LOD's vertices: what the view cull poses
    /// ([`instance_seen`]), whichever LOD draws.
    pub(super) view_boxes: Vec<(u8, glam::Vec3, glam::Vec3)>,
}

/// One `DynamicModelInstance`, packed, before its LOD is picked.
pub(super) struct Placed {
    pub(super) handle: usize,
    /// Its index in the slice `set_dynamic_models` was handed.
    pub(super) src: usize,
    pub(super) raw: InstanceRaw,
    pub(super) lod_origin: glam::Vec3,
    pub(super) lod_scale: f32,
    pub(super) light_origin: glam::Vec3,
    pub(super) shader_time: Option<f32>,
}

/// Per entry of `DynamicPass::placed`, its posed world box (CoD4 only) and view
/// box. An unskinned entry whose model and transform hold keeps them: they read
/// no other instance's bones.
#[derive(Default)]
pub(super) struct PlacedBoxes {
    /// Whether `light` was posed.
    cod4: bool,
    boxes: Vec<PlacedBox>,
}

struct PlacedBox {
    handle: usize,
    transform: [u32; 16],
    light: Option<(glam::Vec3, glam::Vec3)>,
    view: Option<(glam::Vec3, glam::Vec3)>,
}

impl PlacedBoxes {
    /// Poses each of `d.placed` that did not hold since the last call.
    fn update(d: &mut DynamicPass) {
        let cod4 = d.cod4_light.is_some();
        let mut boxes = std::mem::take(&mut d.placed_boxes);
        if boxes.cod4 != cod4 {
            boxes = PlacedBoxes {
                cod4,
                boxes: Vec::new(),
            };
        }
        boxes.boxes.truncate(d.placed.len());
        for (i, p) in d.placed.iter().enumerate() {
            let transform = p.raw.transform.map(f32::to_bits);
            let h = &d.handles[p.handle];
            let rigid = p.raw.bone_base == 0
                && [&h.bone_boxes, &h.view_boxes].iter().all(|b| {
                    b.last()
                        .is_none_or(|b| usize::from(b.0) < MAX_INSTANCE_BONES)
                });
            let held = boxes
                .boxes
                .get(i)
                .filter(|b| rigid && b.handle == p.handle && b.transform == transform);
            if held.is_some() && !cfg!(test) {
                continue;
            }
            let view = posed_box_of(d, p, &h.view_boxes).map(|(lo, hi)| {
                let origin = glam::Vec3::from_slice(&p.raw.transform[12..15]);
                let reach = (lo - origin).abs().max((hi - origin).abs()).max_element();
                let grow = glam::Vec3::splat(1.0 + reach * 0.01);
                (lo - grow, hi + grow)
            });
            let b = PlacedBox {
                handle: p.handle,
                transform,
                light: if cod4 { posed_box(d, p) } else { None },
                view,
            };
            #[cfg(test)]
            if let Some(h) = held {
                let bits = |b: Option<(glam::Vec3, glam::Vec3)>| {
                    b.map(|(lo, hi)| [lo.to_array(), hi.to_array()].map(|v| v.map(f32::to_bits)))
                };
                assert!(
                    bits(h.light) == bits(b.light) && bits(h.view) == bits(b.view),
                    "kept box {i}"
                );
            }
            match boxes.boxes.get_mut(i) {
                Some(old) => *old = b,
                None => boxes.boxes.push(b),
            }
        }
        d.placed_boxes = boxes;
    }
}

/// F3's `lod` counts for the dynamic models.
#[derive(Clone, Copy, Default)]
pub struct LodCounts {
    pub per_lod: [usize; 3],
    pub gone: usize,
    pub tris: usize,
}

impl Renderer {
    /// Dynamic model LODs uploaded to the GPU so far.
    #[cfg(test)]
    pub(crate) fn dynamic_uploads(&self) -> usize {
        self.dynamic.uploads
    }

    /// The cgame's scene lights for this frame (`entities::BuiltScene`);
    /// entity picks see them before the fx lights.
    pub fn set_entity_lights(&mut self, lights: Vec<SceneLight>) {
        self.level.entity_scene_lights = lights;
    }

    /// Slice order is draw order (hands, then the gun). Replaces anything set before.
    pub fn set_viewmodel(&mut self, fs: &Pk3Fs, models: &[Arc<model::Model>]) {
        let before = self.vm_pass.cache.len();
        self.prefetch_skins(fs, models.iter().flat_map(|m| m.materials()));
        let uploaded: Vec<_> = models.iter().filter_map(|m| self.vm_upload(m)).collect();

        self.vm_pass.models = uploaded;
        self.resolve_viewmodel_skins(fs);
        let after = self.vm_pass.cache.len();
        self.vm_pass.first_uses += after - before;
    }

    /// Parts uploaded by `set_viewmodel` itself so far.
    #[cfg(test)]
    pub(crate) fn viewmodel_first_uses(&self) -> usize {
        self.vm_pass.first_uses
    }

    /// The drawn viewmodel's materials, from this map's entity materials,
    /// and its skin images, this map's.
    pub(super) fn resolve_viewmodel_skins(&mut self, fs: &Pk3Fs) {
        let names: Vec<Vec<String>> = self
            .vm_pass
            .models
            .iter()
            .map(|m| m.skins.clone())
            .collect();
        self.vm_pass.images = names
            .iter()
            .map(|skins| skins.iter().map(|s| self.vm_skin_image(fs, s)).collect())
            .collect();
        let gamma = self.image_gamma;
        self.vm_pass.skins = self
            .vm_pass
            .models
            .iter()
            .map(|m| {
                m.skins
                    .iter()
                    .map(|skin| {
                        self.dynamic.materials.skin(
                            &self.device,
                            &self.queue,
                            &mut self.tables,
                            (fs, &self.model_images),
                            &self.shader_lib,
                            gamma.as_ref(),
                            skin,
                        )
                    })
                    .collect()
            })
            .collect();
    }

    /// CoD2 model `skins`' images and their stage images decoded on every
    /// core into [`Self::model_images`], ahead of the uploads that take them.
    pub(super) fn prefetch_skins<'s>(&self, fs: &Pk3Fs, skins: impl Iterator<Item = &'s String>) {
        if !fs.game().uses_iwds() {
            return;
        }
        let lib = &self.shader_lib;
        let mats = skins.filter_map(|skin| lib.get(skin));
        self.model_images.prefetch(fs, prefetch_paths(fs, mats));
    }

    /// Builds the entity and view model pipelines of `keys` now, so no
    /// model's first upload builds one (cod2-client-perf.md, "The sd
    /// level's first frame").
    pub(crate) fn prewarm_entity_pipelines(&mut self, keys: &[EntPipelineKey]) {
        self.dynamic.materials.prewarm(&self.device, keys);
    }

    /// Entity and view model pipeline pairs built so far.
    #[cfg(test)]
    pub(crate) fn entity_pipelines(&self) -> usize {
        self.dynamic.materials.pipeline_count()
    }

    /// Uploads viewmodel parts into the cache and their skin images into
    /// this map's without drawing them, so a later `set_viewmodel` of the
    /// same parts uploads nothing.
    pub fn preload_viewmodel(&mut self, fs: &Pk3Fs, models: &[Arc<model::Model>]) {
        let skins: Vec<String> = drawn_skins(models.iter().map(|m| (m.surfaces(), m.materials())))
            .into_iter()
            .filter(|s| !self.vm_pass.skin_images.contains_key(s))
            .collect();
        self.prepare_skins(fs, &skins);
        for m in models {
            self.vm_upload(m);
        }
        for skin in &skins {
            self.vm_skin_image(fs, skin);
        }
        self.prepared_skins.clear();
        self.model_images.clear();
    }

    /// A level's prewarm: [`Self::upload_dynamic_model`] for each in order,
    /// pipelines built and images decoded on every core first
    /// (cod4-client-perf.md 34.4).
    pub fn upload_dynamic_models(
        &mut self,
        fs: &Pk3Fs,
        models: &[&model::Model],
    ) -> Vec<Option<ModelHandle>> {
        for m in models {
            self.dynamic.materials.note_tiled(m);
        }
        // the skins the uploads will read: every LOD of a model whose LOD 0
        // draws, as `upload_dynamic_model` stops at an empty LOD 0
        let meshes = models
            .iter()
            .filter(|m| {
                m.lod_mesh(0).is_some_and(|(s, _)| {
                    s.iter()
                        .any(|s| !s.verts.is_empty() && !s.indices.is_empty())
                })
            })
            .flat_map(|m| (0..m.lods.len()).filter_map(|i| m.lod_mesh(i)));
        // their rows in the pool at once, so the batch grows it once at most
        let (verts, indices) = meshes.clone().fold((0, 0), |(v, i), (surfaces, _)| {
            let drawn = surfaces
                .iter()
                .filter(|s| !s.verts.is_empty() && !s.indices.is_empty());
            let lod_v: usize = drawn.clone().map(|s| s.verts.len()).sum();
            let lod_i: usize = drawn.map(|s| s.indices.len()).sum();
            (v + lod_v, i + lod_i.next_multiple_of(2))
        });
        let (device, queue) = (&self.device, &self.queue);
        self.dynamic
            .pool
            .reserve(device, queue, verts as u32, indices as u32);
        let skins = drawn_skins(meshes);
        let keys = self
            .dynamic
            .materials
            .skin_pipeline_keys(fs, &self.shader_lib, &skins);
        self.dynamic.materials.prewarm(&self.device, &keys);
        self.prepare_skins(fs, &skins);
        let out = models
            .iter()
            .map(|m| self.upload_dynamic_model(fs, m))
            .collect();
        self.prepared_skins.clear();
        self.model_images.clear();
        out
    }

    /// Decodes `skins` on every core ahead of a batch, up to
    /// [`assets::DECODED_BUDGET`] bytes; the rest decode as they upload
    /// ([`Self::skin_image`]).
    pub(super) fn prepare_skins(&mut self, fs: &Pk3Fs, skins: &[String]) {
        if fs.game().uses_iwds() {
            self.prefetch_skins(fs, skins.iter());
            return;
        }
        // a skin no stage of reads its own image is left to its draw's
        // white group (`upload_dyn_lod`)
        let mats = &mut self.dynamic.materials;
        let fresh: Vec<(&String, ImageRule)> = skins
            .iter()
            .filter(|s| !self.prepared_skins.contains_key(s.as_str()))
            .filter_map(|s| {
                let lib = &self.shader_lib;
                let read = mats.may_read_skin_image(fs, lib, s);
                read.then(|| (s, mats.skin_image_rule(fs, lib, s)))
            })
            .collect();
        let (lib, images) = (&self.shader_lib, &self.model_images);
        let (store, gamma) = (self.textures.store(), self.image_gamma);
        let bytes = |(img, levels): &PreparedImage| {
            assets::image_bytes(img) + levels.iter().map(Vec::len).sum::<usize>()
        };
        let mut held: usize = self.prepared_skins.values().map(bytes).sum();
        let size = |(s, _): &(&String, ImageRule)| {
            assets::decoded_size(fs, &assets::skin_image_path(fs, s))
        };
        for run in assets::decode_chunks(&fresh, size) {
            if held >= assets::DECODED_BUDGET {
                break;
            }
            let prepared = vcod_common::laps::par_map(run, |&(skin, rule)| {
                prepare_skin(fs, lib, images, store, gamma.as_ref(), (skin, rule))
            });
            for ((skin, _), p) in run.iter().zip(prepared) {
                held += bytes(&p);
                self.prepared_skins.insert(skin.to_string(), p);
            }
        }
    }

    /// A model skin's image as an upload binds it: the batch's when
    /// [`Self::prepare_skins`] made it, else decoded and mipped now.
    pub(super) fn skin_image(&mut self, fs: &Pk3Fs, skin: &str) -> PreparedImage {
        match self.prepared_skins.remove(skin) {
            Some(p) => p,
            None => {
                let lib = &self.shader_lib;
                let rule = self.dynamic.materials.skin_image_rule(fs, lib, skin);
                let (store, gamma) = (self.textures.store(), self.image_gamma.as_ref());
                prepare_skin(fs, lib, &self.model_images, store, gamma, (skin, rule))
            }
        }
    }

    /// A viewmodel part's upload, out of the cache after the first time.
    pub(super) fn vm_upload(&mut self, m: &model::Model) -> Option<Rc<VmModel>> {
        let key = vm_cache_key(m);
        if let Some(hit) = self.vm_pass.cache.get(&key) {
            return Some(hit.clone());
        }
        // the skin images are the map's (`resolve_viewmodel_skins`)
        let Some(model) = upload_vm_model(
            (&self.device, &self.queue),
            &mut self.dynamic.pool,
            &self.vm_pass,
            m.surfaces(),
            m.materials(),
            true,
            &|_| None,
            None,
        ) else {
            log::warn!("viewmodel {}: no drawable surfaces, skipping it", m.name);
            return None;
        };
        let model = Rc::new(model);
        self.vm_pass.cache.insert(key, model.clone());
        Some(model)
    }

    /// A view model skin's image, uploaded once a map ([`VmPass::skin_images`])
    /// into a new layer, as [`Self::upload_skin`]'s.
    fn vm_skin_image(&mut self, fs: &Pk3Fs, skin: &str) -> Handle {
        if let Some(&h) = self.vm_pass.skin_images.get(skin) {
            return h;
        }
        let (img, levels) = self.skin_image(fs, skin);
        #[cfg(any(test, feature = "testing"))]
        super::upload::upload_digest::feed_image(skin, &img, &levels);
        let gpu = (&self.device, &self.queue);
        let h = bucket_image(&mut self.tables.images, gpu, None, &img, &levels);
        self.vm_pass.skin_images.insert(skin.to_string(), h);
        h
    }

    /// Same upload as the viewmodel (bind pose baked into the mesh), every
    /// LOD; a model whose LOD 0 is empty returns `None`.
    pub fn upload_dynamic_model(
        &mut self,
        fs: &Pk3Fs,
        model: &model::Model,
    ) -> Option<ModelHandle> {
        self.dynamic.materials.note_tiled(model);
        // every LOD's skins and their stage images, decoded on every core
        self.prefetch_skins(
            fs,
            (0..model.lods.len())
                .filter_map(|i| model.lod_mesh(i))
                .flat_map(|(_, materials)| materials.iter()),
        );
        let mut lods = Vec::with_capacity(model.lods.len());
        for i in 0..model.lods.len() {
            let uploaded = model
                .lod_mesh(i)
                .and_then(|(surfaces, materials)| self.upload_dyn_lod(fs, surfaces, materials));
            if i == 0 && uploaded.is_none() {
                return None;
            }
            lods.push(uploaded);
        }
        let boxes: Vec<_> = (model.lods.iter())
            .map(|l| bone_boxes_of(l.surfaces.iter()))
            .collect();
        self.dynamic.handles.push(DynHandle {
            dists: model.lod_dists(),
            lods,
            view_boxes: union_boxes(boxes.iter().flatten().copied()),
            bone_boxes: boxes.into_iter().next().unwrap_or_default(),
        });
        Some(ModelHandle {
            index: self.dynamic.handles.len() - 1,
            epoch: self.dynamic.epoch,
        })
    }

    /// `h` without the LOD 0 surfaces `keep` clears, on the same rows, skins
    /// and materials: uploads nothing (cod4-client-perf.md 18). `None` when `h`
    /// is stale or nothing is kept.
    pub fn dynamic_model_hiding(
        &mut self,
        h: ModelHandle,
        model: &model::Model,
        keep: &[bool],
    ) -> Option<ModelHandle> {
        let d = &mut self.dynamic;
        let full = &d.handles[h.live(d.epoch, d.handles.len())?];
        let lod0 = &d.models[(*full.lods.first()?)?];
        let shown = kept_surfaces(&lod0.vm.surfaces, keep);
        if shown.is_empty() {
            return None;
        }
        let skins: Vec<_> = shown.iter().map(|&i| lod0.skins[i].clone()).collect();
        let vm = VmModel {
            skins: shown.iter().map(|&i| lod0.vm.skins[i].clone()).collect(),
            surfaces: shown.iter().map(|&i| lod0.vm.surfaces[i].clone()).collect(),
            ..lod0.vm.clone()
        };
        let mut lods = full.lods.clone();
        let dists = full.dists.clone();
        let lod0_surfaces = model.lods.first().map_or(&[][..], |l| &l.surfaces[..]);
        let bone_boxes = bone_boxes_of(
            lod0_surfaces
                .iter()
                .enumerate()
                .filter(|(i, _)| keep.get(*i).copied().unwrap_or(true))
                .map(|(_, s)| s),
        );
        let view_boxes = full.view_boxes.clone();
        d.models.push(DynModel::new(vm, skins));
        lods[0] = Some(d.models.len() - 1);
        d.handles.push(DynHandle {
            dists,
            lods,
            bone_boxes,
            view_boxes,
        });
        Some(ModelHandle {
            index: d.handles.len() - 1,
            epoch: d.epoch,
        })
    }

    pub(super) fn upload_dyn_lod(
        &mut self,
        fs: &Pk3Fs,
        surfaces: &[model::Surface],
        materials: &[String],
    ) -> Option<usize> {
        let gamma = self.image_gamma;
        let iwds = fs.game().uses_iwds();
        // Only an image a `$texturename` stage or the fallback reads uploads;
        // the others bind white.
        for skin in drawn_skins(std::iter::once((surfaces, materials))) {
            if self.dynamic.skin_images.contains_key(&skin) {
                continue;
            }
            let ent = self.dynamic.materials.skin(
                &self.device,
                &self.queue,
                &mut self.tables,
                (fs, &self.model_images),
                &self.shader_lib,
                gamma.as_ref(),
                &skin,
            );
            let h = match ent.reads_skin_image() {
                true => self.upload_skin(fs, &skin),
                false => {
                    // CoD2's pak read of the colour map is marked; CoD1's
                    // retail never opens a scripted skin's own image
                    if iwds {
                        super::prop_skin::mark_colour_map(fs, self.shader_lib.get(&skin));
                    }
                    WHITE
                }
            };
            self.dynamic.skin_images.insert(skin, h);
        }
        let sprites: HashMap<String, Sprite> = drawn_skins(std::iter::once((surfaces, materials)))
            .into_iter()
            .filter_map(|skin| {
                let sprite = self.dynamic.materials.sprite(&skin)?;
                Some((skin, sprite))
            })
            .collect();
        // the loop above bound every skin the upload draws
        let images = &self.dynamic.skin_images;
        let uploaded = upload_vm_model(
            (&self.device, &self.queue),
            &mut self.dynamic.pool,
            &self.vm_pass,
            surfaces,
            materials,
            false,
            &|skin| sprites.get(skin).copied(),
            Some(&mut |skin| images[skin]),
        )?;
        let skins: Vec<_> = uploaded
            .skins
            .iter()
            .map(|skin| {
                self.dynamic.materials.skin(
                    &self.device,
                    &self.queue,
                    &mut self.tables,
                    (fs, &self.model_images),
                    &self.shader_lib,
                    gamma.as_ref(),
                    skin,
                )
            })
            .collect();
        self.dynamic.uploads += 1;
        self.dynamic.models.push(DynModel::new(uploaded, skins));
        Some(self.dynamic.models.len() - 1)
    }

    /// Each call takes a new layer: `DynamicPass::skin_images` dedups by name,
    /// and a reopen's re-upload must not find the old search path's texels.
    fn upload_skin(&mut self, fs: &Pk3Fs, skin: &str) -> Handle {
        let (img, levels) = self.skin_image(fs, skin);
        #[cfg(any(test, feature = "testing"))]
        super::upload::upload_digest::feed_image(skin, &img, &levels);
        let gpu = (&self.device, &self.queue);
        bucket_image(&mut self.tables.images, gpu, None, &img, &levels)
    }

    /// CoD4: the direction to the sun and each spot light that can take a
    /// shadow map, its origin and radius: what an entity out of view can
    /// still shadow it by (`cod4_players::Reach`). `None` off a CoD4 map.
    pub fn cod4_shadow_lights(&self) -> Option<(glam::Vec3, Vec<(glam::Vec3, f32)>)> {
        let l = self.dynamic.cod4_light.as_ref()?;
        let spots = l
            .lights
            .iter()
            .flatten()
            .filter(|l| l.spot && l.can_shadow)
            .map(|l| (glam::Vec3::from(l.origin), 1.0 / l.inv_radius))
            .collect();
        Some((l.sun_dir, spots))
    }

    /// Instances past `MAX_DYNAMIC_INSTANCES`, and skinned ones past
    /// `MAX_SKINNED_INSTANCES`, are dropped (warned once); a stale handle is
    /// skipped. Written to the GPU in [`Self::render`].
    pub fn set_dynamic_models(&mut self, instances: &[DynamicModelInstance]) {
        static OVERFLOW_WARNED: std::sync::Once = std::sync::Once::new();
        static SKINNED_WARNED: std::sync::Once = std::sync::Once::new();

        let mut handles = Vec::with_capacity(instances.len());
        let mut skinned = 0;
        for (src, inst) in instances.iter().enumerate() {
            if handles.len() == MAX_DYNAMIC_INSTANCES {
                OVERFLOW_WARNED.call_once(|| {
                    log::warn!(
                        "more than {MAX_DYNAMIC_INSTANCES} live entities this frame; dropping the rest"
                    );
                });
                break;
            }
            let live = inst
                .model
                .live(self.dynamic.epoch, self.dynamic.handles.len());
            if live.is_none() {
                continue;
            }
            if inst.bones.is_some() {
                if skinned == MAX_SKINNED_INSTANCES {
                    SKINNED_WARNED.call_once(|| {
                        log::warn!(
                            "more than {MAX_SKINNED_INSTANCES} skinned entities this frame; dropping the rest"
                        );
                    });
                    continue;
                }
                skinned += 1;
            }
            handles.push((src, inst));
        }
        let (raw, bone_mats) = pack_instances(
            handles
                .iter()
                .map(|(_, i)| (&i.transform, i.bones.as_deref())),
        );
        self.dynamic.placed = handles
            .into_iter()
            .zip(raw)
            .map(|((src, inst), raw)| Placed {
                handle: inst.model.index,
                src,
                raw: InstanceRaw {
                    white: inst.white.into(),
                    ..raw
                },
                lod_origin: inst.transform.w_axis.truncate(),
                lod_scale: inst.lod_scale,
                light_origin: inst.light_origin,
                shader_time: inst.shader_time,
            })
            .collect();
        self.dynamic.bone_mats = bone_mats;
    }

    /// One past its last LOD is not drawn (docs/research/xmodel-v14-format.md, "LOD
    /// selection"). `time` is the unwrapped clock, which an instance's `shader_time` is
    /// taken against: [`gpu_time`]'s wrap is a whole number of every shader cycle.
    pub(super) fn pick_dynamic_lods(&mut self, eye: glam::Vec3, view: &model::LodView, time: f32) {
        let d = &mut self.dynamic;
        d.instances.clear();
        d.instance_src.clear();
        d.instance_placed.clear();
        d.light_origins.clear();
        d.light_boxes.clear();
        // CoD4: each instance's posed world box picks its spot or omni light
        PlacedBoxes::update(d);
        let boxes = &d.placed_boxes;
        let mut counts = LodCounts::default();
        for (i, p) in d.placed.iter().enumerate() {
            let h = &d.handles[p.handle];
            let picked = view.pick(&h.dists, view.distance(eye, p.lod_origin, p.lod_scale));
            let Some(lod) = picked else {
                counts.gone += 1;
                continue;
            };
            if let Some(n) = counts.per_lod.get_mut(lod) {
                *n += 1;
            }
            let Some(m) = h.lods[lod] else {
                continue;
            };
            counts.tris += d.models[m].tris;
            let mut raw = p.raw;
            raw.time_offset = p.shader_time.map_or(0.0, |t| t - time);
            d.instances.push((m, raw));
            d.instance_src.push(p.src);
            d.instance_placed.push(i);
            d.light_origins.push(p.light_origin);
            if boxes.cod4 {
                d.light_boxes.push(
                    boxes.boxes[i]
                        .light
                        .unwrap_or((p.light_origin, p.light_origin)),
                );
            }
        }
        d.lod_counts = counts;
    }

    /// Picks each instance's lights (one pick per distinct origin, so a
    /// player's parts share one), points its `light_set` at them and writes
    /// the sets that changed. CoD1's go to the instances `seen` alone.
    pub(super) fn write_entity_lights(&mut self, seen: &[bool]) {
        let d = &mut self.dynamic;
        if let Some(c4) = &mut d.cod4_light {
            // one block per distinct lighting origin, as `R_AllocModelLighting`'s cache
            // keeps, over the box its instances span
            let n = d.instances.len();
            let mut origins: Vec<(glam::Vec3, [glam::Vec3; 2])> = Vec::with_capacity(n);
            let mut picked: BitsMap<[u32; 3], u32> =
                BitsMap::with_capacity_and_hasher(n, Default::default());
            let ents = d
                .instances
                .iter_mut()
                .zip(&d.light_origins)
                .zip(&d.light_boxes);
            for (((model, raw), origin), &(lo, hi)) in ents {
                if !d.models[*model].lit {
                    raw.light_set = 0;
                    continue;
                }
                let key = origin.to_array().map(f32::to_bits);
                raw.light_set = *picked.entry(key).or_insert_with(|| {
                    origins.push((*origin, [lo, hi]));
                    origins.len() as u32 - 1
                });
                let b = &mut origins[raw.light_set as usize].1;
                *b = [b[0].min(lo), b[1].max(hi)];
            }
            let changed = c4.frame_sets(&origins, self.identity_light);
            d.materials
                .cod4_volume
                .write_blocks(&self.queue, c4.blocks(), changed.clone());
            match c4.sets() {
                [] => d
                    .light_written
                    .write(&self.queue, &d.light_buf, &[GpuLightSet::default()]),
                sets => d
                    .light_written
                    .write_within(&self.queue, &d.light_buf, sets, changed),
            };
            return;
        }
        let mut sets = Vec::new();
        let mut picked: BitsMap<[u32; 3], u32> =
            BitsMap::with_capacity_and_hasher(d.instances.len(), Default::default());
        if let Some(c2) = &d.cod2_light {
            // CoD2: a lit model's light set is its grid sample
            let level = &self.level;
            let points =
                crate::cod2_light::point_lights(&level.entity_scene_lights, &level.scene_lights);
            for ((model, raw), origin) in d.instances.iter_mut().zip(&d.light_origins) {
                if !d.models[*model].lit {
                    raw.light_set = 0;
                    continue;
                }
                let key = origin.to_array().map(f32::to_bits);
                raw.light_set = *picked.entry(key).or_insert_with(|| {
                    sets.push(c2.entity_set(*origin, self.identity_light, &points));
                    sets.len() as u32 - 1
                });
            }
        } else if let Some(lighting) = d.lighting.as_mut() {
            let scene = model_scene_lights(
                &self.level.scene_lights,
                &self.level.entity_scene_lights,
                self.dynamic_light,
            );
            for (((model, raw), origin), seen) in
                d.instances.iter_mut().zip(&d.light_origins).zip(seen)
            {
                // retail picks only for a model with a lit surface (0x50e3e0)
                if !d.models[*model].lit {
                    raw.light_set = 0;
                    continue;
                }
                // in the instances' order, as the first model near a grid point settles it
                if !seen {
                    raw.light_set = 0;
                    lighting.settle(*origin);
                    continue;
                }
                let key = origin.to_array().map(f32::to_bits);
                raw.light_set = *picked.entry(key).or_insert_with(|| {
                    let l = lighting.entity_lights(*origin, &scene);
                    sets.push(entity_light::pack(&l, None, self.identity_light));
                    sets.len() as u32 - 1
                });
            }
        }
        if sets.is_empty() {
            sets.push(GpuLightSet::default());
        }
        d.light_written.write(&self.queue, &d.light_buf, &sets);
    }
}

/// The pipelines are the entity materials' `EntPass::View` ones, built with the
/// dynamic pass.
pub(super) fn create_vm_pass(
    device: &wgpu::Device,
    tex: &TexSamplers,
    sun_shadow: &crate::cod4_sunshadow::SunShadowPass,
) -> VmPass {
    let [s0, s1, s2, s3, s4, s5, s6, s7] = TexSamplers::layout_entries();
    let [m0, m1, m2] = crate::cod4_sunshadow::layout_entries();
    let uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("viewmodel uniform layout"),
        entries: &[
            gpu_util::uniform_sized(
                0,
                wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                false,
                VM_UNIFORM_SIZE,
            ),
            s0,
            s1,
            s2,
            s3,
            s4,
            s5,
            s6,
            s7,
            m0,
            m1,
            m2,
        ],
    });
    let bone_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("viewmodel bone layout"),
        entries: &[gpu_util::uniform_sized(
            0,
            wgpu::ShaderStages::VERTEX,
            false,
            VM_BONE_BUF_SIZE,
        )],
    });
    let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("viewmodel uniform"),
        size: VM_UNIFORM_SIZE,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let uniform_bg = vm_uniform_group(device, &uniform_layout, &uniform_buf, tex, sun_shadow);

    VmPass {
        uniform_layout,
        uniform_buf,
        uniform_bg,
        bone_layout,
        models: Vec::new(),
        skins: Vec::new(),
        images: Vec::new(),
        skin_images: HashMap::new(),
        cache: HashMap::new(),
        first_uses: 0,
    }
}

/// The viewmodel's group 0: its uniform, `r_textureMode`'s samplers and CoD4's sun shadow map.
pub(super) fn vm_uniform_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    buf: &wgpu::Buffer,
    tex: &TexSamplers,
    sun_shadow: &crate::cod4_sunshadow::SunShadowPass,
) -> wgpu::BindGroup {
    let [s0, s1, s2, s3, s4, s5, s6, s7] = tex.entries(vcod_common::material::TexFilter::Common);
    let [m0, m1, m2] = sun_shadow.entries();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("viewmodel uniform bind group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: buf.as_entire_binding(),
            },
            s0,
            s1,
            s2,
            s3,
            s4,
            s5,
            s6,
            s7,
            m0,
            m1,
            m2,
        ],
    })
}

pub(super) fn bone_boxes_of<'a>(
    surfaces: impl Iterator<Item = &'a model::Surface>,
) -> Vec<(u8, glam::Vec3, glam::Vec3)> {
    let points = surfaces.flat_map(|s| &s.verts).flat_map(|v| {
        let p = glam::Vec3::from(v.pos);
        let weighted = v.bone_indices.iter().zip(&v.bone_weights);
        weighted.filter_map(move |(&b, &w)| (w > 0.0).then_some((b, p, p)))
    });
    union_boxes(points)
}

/// Per bone, the union of its boxes, by bone.
fn union_boxes(
    boxes: impl Iterator<Item = (u8, glam::Vec3, glam::Vec3)>,
) -> Vec<(u8, glam::Vec3, glam::Vec3)> {
    let mut out: [Option<(glam::Vec3, glam::Vec3)>; 256] = [None; 256];
    for (b, lo, hi) in boxes {
        let e = out[usize::from(b)].get_or_insert((lo, hi));
        *e = (e.0.min(lo), e.1.max(hi));
    }
    (0..=255u8)
        .zip(out)
        .filter_map(|(b, e)| e.map(|(lo, hi)| (b, lo, hi)))
        .collect()
}

/// The world box of placed instance `p` posed by its bone matrices
/// (`DynamicPass::bone_mats` from its `bone_base`), `None` for a mesh
/// with no vertex.
pub(super) fn posed_box(d: &DynamicPass, p: &Placed) -> Option<(glam::Vec3, glam::Vec3)> {
    posed_box_of(d, p, &d.handles[p.handle].bone_boxes)
}

/// [`posed_box`] over `boxes`, a handle's bone boxes.
pub(super) fn posed_box_of(
    d: &DynamicPass,
    p: &Placed,
    boxes: &[(u8, glam::Vec3, glam::Vec3)],
) -> Option<(glam::Vec3, glam::Vec3)> {
    let transform = glam::Mat4::from_cols_array(&p.raw.transform);
    let mut out: Option<(glam::Vec3, glam::Vec3)> = None;
    for &(b, lo, hi) in boxes {
        let skin = d
            .bone_mats
            .get(p.raw.bone_base as usize + usize::from(b))
            .map_or(glam::Mat4::IDENTITY, glam::Mat4::from_cols_array);
        let m = transform * skin;
        for c in 0..8 {
            let corner = glam::Vec3::new(
                if c & 1 == 0 { lo.x } else { hi.x },
                if c & 2 == 0 { lo.y } else { hi.y },
                if c & 4 == 0 { lo.z } else { hi.z },
            );
            let w = m.transform_point3(corner);
            out = Some(out.map_or((w, w), |(a, z)| (a.min(w), z.max(w))));
        }
    }
    out
}

/// Whether instance `k`'s posed box meets the view frustum, grown by a
/// hundredth of its reach for weights that sum short of 1. One whose vertex
/// shader moves its vertices, or without a box, is always seen.
pub(super) fn instance_seen(
    d: &DynamicPass,
    k: usize,
    frustum: &vcod_common::vis::Frustum,
) -> bool {
    let (m, _) = d.instances[k];
    if !d.models[m].rigid {
        return true;
    }
    match d.placed_boxes.boxes[d.instance_placed[k]].view {
        Some((lo, hi)) => frustum.intersects_aabb(lo, hi),
        None => true,
    }
}

/// Whether a point light may reach instance `k`; one [`instance_seen`] always sees takes them all.
pub(super) fn instance_reached(d: &DynamicPass, k: usize, points: &[Dlight]) -> bool {
    let (m, _) = d.instances[k];
    match d.placed_boxes.boxes[d.instance_placed[k]].view {
        Some((lo, hi)) if d.models[m].rigid => {
            (points.iter()).any(|l| dlight::reaches_box(l, l.origin, lo, hi))
        }
        _ => true,
    }
}

/// Group 0 is the camera, 1 the tables (records, stages, instances and images),
/// 2 the bone storage buffer. The entity materials build the view model's
/// pipelines over `vm`'s layouts.
pub(super) fn create_dynamic_pass(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    target: (wgpu::TextureFormat, u32),
    camera_layout: &wgpu::BindGroupLayout,
    tables_layout: &wgpu::BindGroupLayout,
    vm: &VmPass,
    textures: TextureSettings,
    back: wgpu::Face,
) -> DynamicPass {
    let storage = gpu_util::storage_ro;
    // A CoD2 probe-lit surface reads its light set in the fragment stage.
    let bone_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("dynamic bone layout"),
        entries: &[
            storage(0, wgpu::ShaderStages::VERTEX),
            storage(1, wgpu::ShaderStages::VERTEX_FRAGMENT),
        ],
    });
    let bone_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("dynamic bone matrices"),
        size: (MAX_SKINNED_INSTANCES + 1) as u64 * MAX_INSTANCE_BONES as u64 * 64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let light_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("dynamic light sets"),
        size: MAX_DYNAMIC_INSTANCES as u64 * std::mem::size_of::<GpuLightSet>() as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bone_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("dynamic bone bind group"),
        layout: &bone_layout,
        entries: &gpu_util::entries([bone_buf.as_entire_binding(), light_buf.as_entire_binding()]),
    });

    let materials = EntityMaterials::new(
        device,
        queue,
        target,
        PassLayouts {
            camera: camera_layout,
            tables: tables_layout,
            bones: &bone_layout,
            view_uniform: &vm.uniform_layout,
            view_bones: &vm.bone_layout,
        },
        textures,
        back,
    );

    DynamicPass {
        bone_layout,
        bone_buf,
        bone_bg,
        handles: Vec::new(),
        epoch: 0,
        models: Vec::new(),
        uploads: 0,
        placed: Vec::new(),
        instances: Vec::new(),
        instance_src: Vec::new(),
        lod_counts: LodCounts::default(),
        bone_mats: Vec::new(),
        light_origins: Vec::new(),
        light_boxes: Vec::new(),
        instance_placed: Vec::new(),
        light_buf,
        placed_boxes: PlacedBoxes::default(),
        ent_sorted: EntSorted::default(),
        ent_sorted_epoch: 0,
        light_written: Written::default(),
        bone_written: Written::default(),
        lighting: None,
        cod2_light: None,
        cod4_light: None,
        materials,
        skin_images: HashMap::new(),
        pool: GeometryPool::new(device, START_VERTS, START_INDICES),
    }
}

impl DynamicPass {
    pub(super) fn gun_depth_range(&self) -> f32 {
        match self.cod4_light {
            Some(_) => COD4_VM_DEPTH_RANGE,
            None => VM_DEPTH_RANGE,
        }
    }
}

/// The projection and motion transform; the light set follows at 128.
pub(super) fn vm_uniform(model: glam::Mat4, proj: glam::Mat4) -> [f32; 32] {
    let mut out = [0.0f32; 32];
    out[..16].copy_from_slice(&proj.to_cols_array());
    out[16..32].copy_from_slice(&model.to_cols_array());
    out
}

/// [`upload_vm_model`]'s skin binder.
pub(super) type BindSkin<'a> = &'a mut dyn FnMut(&str) -> Handle;

/// `None` when nothing is drawable. `bind_skin` runs once per skin in surface
/// order; without it (a view model part) none binds. `bones` makes the part's
/// own bone buffer and keeps the mesh ([`VmModel::realloc`]).
pub(super) fn upload_vm_model(
    (device, queue): (&wgpu::Device, &wgpu::Queue),
    pool: &mut GeometryPool,
    vm: &VmPass,
    model_surfaces: &[model::Surface],
    materials: &[String],
    bones: bool,
    sprite: &dyn Fn(&str) -> Option<Sprite>,
    mut bind_skin: Option<BindSkin>,
) -> Option<VmModel> {
    let mut verts: Vec<VmVert> = Vec::new();
    let mut indices: Vec<u16> = Vec::new();
    let mut skin_images = Vec::with_capacity(model_surfaces.len());
    let mut bound_skins: HashMap<&str, usize> = HashMap::new();
    let mut surfaces = Vec::with_capacity(model_surfaces.len());
    let mut skins = Vec::with_capacity(model_surfaces.len());
    let drawn = model_surfaces
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.verts.is_empty() && !s.indices.is_empty());
    let rebase = drawn.clone().map(|(_, s)| s.verts.len()).sum::<usize>() <= 1 << 16;
    for (src, surf) in drawn {
        let skin = materials
            .get(surf.material)
            .map(String::as_str)
            .unwrap_or_default();
        let next = bound_skins.len();
        let skin_index = *bound_skins.entry(skin).or_insert_with(|| {
            if let Some(bind) = bind_skin.as_mut() {
                skin_images.push(bind(skin));
            }
            next
        });
        skins.push(skin.to_string());
        let base = verts.len();
        let mut surf_verts = surf.verts.clone();
        let mut surf_indices = surf.indices.clone();
        if let Some(k) = sprite(skin) {
            encode_entity_sprite(skin, k, &mut surf_verts, &mut surf_indices);
        }
        surfaces.push(VmSurface {
            first_index: indices.len() as u32,
            index_count: surf_indices.len() as u32,
            base_vertex: if rebase { 0 } else { base as i32 },
            skin: skin_index,
            src: src as u32,
        });
        verts.extend_from_slice(&surf_verts);
        match rebase {
            // `base + i` stays under 1 << 16: the total is.
            true => indices.extend(surf_indices.iter().map(|&i| (base + usize::from(i)) as u16)),
            false => indices.extend_from_slice(&surf_indices),
        }
    }
    if surfaces.is_empty() {
        return None;
    }
    let bones = bones.then(|| {
        // Identity bones: skinning is a no-op until an animation is sampled.
        let identity: Vec<[f32; 16]> = vec![glam::Mat4::IDENTITY.to_cols_array(); VM_BONE_COUNT];
        let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("viewmodel bone matrices"),
            contents: bytemuck::cast_slice(&identity),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("viewmodel bone bind group"),
            layout: &vm.bone_layout,
            entries: &gpu_util::entries([buf.as_entire_binding()]),
        });
        VmBones { buf, bg }
    });
    let at = pool.alloc(device, queue, &verts, &indices);
    for s in &mut surfaces {
        s.first_index += at.first_index;
        s.base_vertex += at.base_vertex;
    }
    Some(VmModel {
        at,
        mesh: bones.is_some().then(|| Rc::new(VmMesh { verts, indices })),
        skin_images,
        surfaces,
        skins,
        bones,
    })
}

/// Encoded as the world's sprites (`vcod_common::deform`). Retail deforms the
/// posed tess (CoDMP.exe 0x514080, 0x514330); `dynamic_model.wgsl` adds the
/// view axes after the pose, for the same corners.
pub(super) fn encode_entity_sprite(
    skin: &str,
    sprite: Sprite,
    verts: &mut [VmVert],
    indices: &mut Vec<u16>,
) {
    let mut dv: Vec<vcod_common::mapworld::DrawVert> = verts
        .iter()
        .map(|v| vcod_common::mapworld::DrawVert {
            pos: v.pos,
            uv: v.uv,
            lm_uv: [0.0; 2],
            normal: v.normal,
            color: v.color,
        })
        .collect();
    match sprite {
        Sprite::Auto if dv.len().is_multiple_of(4) && indices.len() == dv.len() / 4 * 6 => {
            *indices = vcod_common::deform::encode_autosprite(&mut dv, 0)
                .into_iter()
                .map(|i| i as u16)
                .collect();
            for quad in verts.as_chunks_mut::<4>().0 {
                let (bi, bw) = (quad[0].bone_indices, quad[0].bone_weights);
                for v in quad {
                    (v.bone_indices, v.bone_weights) = (bi, bw);
                }
            }
        }
        Sprite::Auto => {
            log::warn!("Autosprite shader {skin} had odd vertex or index count");
            return;
        }
        Sprite::Auto2 => {
            let idx: Vec<u32> = indices.iter().map(|&i| u32::from(i)).collect();
            vcod_common::deform::encode_autosprite2(&mut dv, &idx, 0);
        }
    }
    for (v, d) in verts.iter_mut().zip(&dv) {
        v.pos = d.pos;
        v.uv = d.uv;
        v.normal = d.normal;
        v.color = d.color;
        v.tangent = [d.lm_uv[0], 0.0, 0.0];
    }
}

/// The skins `upload_vm_model` binds for these meshes, each once, in
/// order: those of the surfaces it draws.
pub(super) fn drawn_skins<'m>(
    meshes: impl Iterator<Item = (&'m [model::Surface], &'m [String])>,
) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (surfaces, materials) in meshes {
        for s in surfaces
            .iter()
            .filter(|s| !s.verts.is_empty() && !s.indices.is_empty())
        {
            let skin = materials
                .get(s.material)
                .map(String::as_str)
                .unwrap_or_default();
            if seen.insert(skin) {
                out.push(skin.to_string());
            }
        }
    }
    out
}

/// `r_dynamiclight` 1 keeps the world's dlight pass; any other value
/// zeroes its light count (0x4e9cb0).
pub(super) fn lights_world(mode: i32) -> bool {
    mode == 1
}

/// 2 ("Models Only") still lights entities (0x4e9cb0; the split between the two
/// light counts is not measured).
pub(super) fn lights_models(mode: i32) -> bool {
    mode != 0
}

/// Retail's queue order: the cgame's lights, then the effects', none at or
/// below zero intensity, capped at 32 (0x4e9b00; cod11-shader-scripts.md
/// 3.1.4).
pub(super) fn queued_scene_lights(fx: &[SceneLight], entity: &[SceneLight]) -> Vec<SceneLight> {
    entity
        .iter()
        .chain(fx)
        .filter(|l| l.intensity > 0.0)
        .take(crate::fx::sim::MAX_SCENE_LIGHTS)
        .copied()
        .collect()
}

/// The scene lights the model light pick reads, the view weapon's
/// included: [`queued_scene_lights`], none under `r_dynamiclight 0`
/// (light grid doc, the model pick count).
pub(super) fn model_scene_lights(
    scene: &[SceneLight],
    entity: &[SceneLight],
    mode: i32,
) -> Vec<SceneLight> {
    if !lights_models(mode) {
        return Vec::new();
    }
    queued_scene_lights(scene, entity)
}

#[cfg(test)]
mod light_tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use vcod_common::mapworld::{EntityLight, EntityLighter};

    fn sprite_vert(p: [f32; 3], bone: u8) -> VmVert {
        VmVert {
            pos: p,
            normal: [0.0, -1.0, 0.0],
            uv: [0.3, 0.7],
            bone_indices: [bone, 0, 0, 0],
            bone_weights: [1.0, 0.0, 0.0, 0.0],
            color: [255; 4],
            tangent: [0.0; 3],
            binormal: [0.0; 3],
        }
    }

    /// The half-width is 0.707 of the corner distance (0x5691cc).
    #[test]
    fn an_entity_autosprite_quad_uploads_encoded() {
        let mut v: Vec<VmVert> = [[-8., 0., -8.], [8., 0., -8.], [8., 0., 8.], [-8., 0., 8.]]
            .iter()
            .enumerate()
            .map(|(i, p)| sprite_vert(*p, i as u8))
            .collect();
        let mut idx = vec![0, 1, 2, 0, 2, 3];
        encode_entity_sprite("light_sprite", Sprite::Auto, &mut v, &mut idx);
        assert_eq!(idx, vec![0, 1, 3, 3, 1, 2]);
        let r = 128f32.sqrt() * vcod_common::deform::AUTOSPRITE_RADIUS_SCALE;
        for (k, x) in v.iter().enumerate() {
            assert_eq!(x.pos, [0.0; 3]);
            assert!((x.tangent[0] - r).abs() < 1e-5);
            assert_eq!(x.bone_indices, [0; 4], "vertex {k}");
        }
        assert_eq!(
            v.iter().map(|x| x.uv).collect::<Vec<_>>(),
            [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]
        );
        // seen down +y: left -x, up +z; the first corner is top left
        let d = vcod_common::mapworld::DrawVert {
            pos: v[0].pos,
            uv: v[0].uv,
            lm_uv: [v[0].tangent[0], 0.0],
            normal: v[0].normal,
            color: v[0].color,
        };
        let c = vcod_common::deform::autosprite_corner(&d, -glam::Vec3::X, glam::Vec3::Z);
        assert!((c - glam::Vec3::new(-r, 0.0, r)).length() < 1e-4);
    }

    #[test]
    fn an_entity_autosprite2_ribbon_uploads_encoded() {
        let mut v: Vec<VmVert> = [[0., 0., -2.], [100., 0., -2.], [100., 0., 2.], [0., 0., 2.]]
            .map(|p| sprite_vert(p, 0))
            .to_vec();
        let mut idx = vec![0, 1, 2, 0, 2, 3];
        encode_entity_sprite("beam", Sprite::Auto2, &mut v, &mut idx);
        assert_eq!(idx, vec![0, 1, 2, 0, 2, 3]);
        assert_eq!([v[0].pos, v[3].pos], [[0.0; 3]; 2]);
        assert_eq!([v[1].pos, v[2].pos], [[100.0, 0.0, 0.0]; 2]);
        assert!(v.iter().all(|x| x.normal[0].abs() == 100.0));
        assert!(v.iter().all(|x| x.tangent[0].abs() == 2.0));
        assert_eq!(v[0].tangent[0], -v[3].tangent[0]);

        let mut odd: Vec<VmVert> = (0..3).map(|i| sprite_vert([i as f32, 0., 0.], 0)).collect();
        let mut idx = vec![0, 1, 2];
        encode_entity_sprite("odd", Sprite::Auto, &mut odd, &mut idx);
        assert_eq!(odd[1].pos, [1.0, 0.0, 0.0]);
        assert_eq!(idx, vec![0, 1, 2]);
    }

    /// A lighter whose texels read the origin's x and the box's low z,
    /// counting its lookups.
    fn counting() -> (Cod4EntityLight, Arc<AtomicUsize>) {
        let n = Arc::new(AtomicUsize::new(0));
        let seen = n.clone();
        let lighter = EntityLighter(Arc::new(move |o: [f32; 3], b: [[f32; 3]; 2]| {
            seen.fetch_add(1, Ordering::Relaxed);
            EntityLight {
                texels: [[o[0] as u8, b[0][2] as u8, 0, 255]; 64],
                probe: 1,
                primary: 0,
            }
        }));
        let c4 = Cod4EntityLight::new(lighter, glam::Vec3::Z, glam::Vec3::ONE, Vec::new());
        (c4, n)
    }

    fn at(x: f32, z: f32) -> (glam::Vec3, [glam::Vec3; 2]) {
        let o = glam::Vec3::new(x, 0.0, 4.0);
        (o, [o - glam::Vec3::Z * z, o + glam::Vec3::ONE])
    }

    #[test]
    fn cod4_lookups_hold_while_their_origin_and_box_do() {
        let (mut c4, n) = counting();
        let first: Vec<_> = (0..5).map(|i| at(i as f32, 2.0)).collect();
        assert_eq!(c4.frame_sets(&first, 0.5), 0..5);
        assert_eq!(n.swap(0, Ordering::Relaxed), 5);
        let a = (c4.sets().to_vec(), c4.blocks().to_vec());
        assert_eq!(c4.frame_sets(&first, 0.5), 5..5, "held");
        assert!((c4.sets(), c4.blocks()) == (&a.0[..], &a.1[..]));
        assert_eq!(n.swap(0, Ordering::Relaxed), 0, "held");
        // one new in front shifts every set's block; a box grew
        let mut next = vec![at(9.0, 2.0)];
        next.extend_from_slice(&first);
        next[3].1[0].z -= 1.0;
        assert_eq!(c4.frame_sets(&next, 0.5), 0..6);
        assert_eq!(n.swap(0, Ordering::Relaxed), 2);
        let (fresh, _) = counting();
        let check = |c4: &Cod4EntityLight, list: &[(glam::Vec3, [glam::Vec3; 2])], identity| {
            assert_eq!(c4.sets().len(), list.len());
            for (i, &(o, bx)) in list.iter().enumerate() {
                let (set, texels) = fresh.set(o, bx, i as u32, identity);
                assert!(c4.sets()[i] == set && c4.blocks()[i] == texels, "set {i}");
            }
        };
        check(&c4, &next, 0.5);
        // one moved in place: that set alone; the list shrank: none
        next[2].0.x += 1.0;
        assert_eq!(c4.frame_sets(&next, 0.5), 2..3);
        check(&c4, &next, 0.5);
        assert_eq!(c4.frame_sets(&next[..4], 0.5), 4..4);
        check(&c4, &next[..4], 0.5);
        // a new identityLight repacks every set, looking none up
        n.swap(0, Ordering::Relaxed);
        assert_eq!(c4.frame_sets(&next[..4], 1.0), 0..4);
        assert_eq!(n.swap(0, Ordering::Relaxed), 0);
        check(&c4, &next[..4], 1.0);
        // more than mp_shipment's 1901 dynents: each names its own block
        let many: Vec<_> = (0..2000).map(|i| at(i as f32, 2.0)).collect();
        assert_eq!(c4.frame_sets(&many, 1.0), 0..2000);
        check(&c4, &many, 1.0);
    }

    #[test]
    fn changed_span_within_compares_the_hint_alone() {
        let old = [1u32, 2, 3, 4];
        assert_eq!(changed_span_within(&old, &[1, 9, 3, 8], 1..4), Some(1..4));
        assert_eq!(changed_span_within(&old, &[1, 9, 3, 4], 1..2), Some(1..2));
        assert_eq!(changed_span_within(&old, &old, 4..4), None);
        assert_eq!(changed_span_within(&old, &[1, 2], 2..2), None);
        assert_eq!(
            changed_span_within(&old, &[1, 2, 3, 4, 5, 6], 6..6),
            Some(4..6)
        );
        assert_eq!(
            changed_span_within(&old, &[1, 7, 3, 4, 5], 1..2),
            Some(1..5)
        );
        assert_eq!(changed_span_within(&[], &[5u32], 0..0), Some(0..1));
    }

    #[test]
    fn changed_span_covers_what_differs_and_what_is_new() {
        let old = [1u32, 2, 3, 4];
        assert_eq!(changed_span(&old, &old), None);
        assert_eq!(changed_span(&old, &old[..2]), None);
        assert_eq!(changed_span(&old, &[1, 9, 3, 8]), Some(1..4));
        assert_eq!(changed_span(&old, &[1, 2, 7]), Some(2..3));
        assert_eq!(changed_span(&old, &[1, 2, 3, 4, 5]), Some(4..5));
        assert_eq!(changed_span(&[], &[5u32]), Some(0..1));
        // by bytes: -0 is not 0
        assert_eq!(changed_span(&[0.0f32], &[-0.0]), Some(0..1));
    }
}
