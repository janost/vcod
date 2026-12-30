//! Draws the cgame's impact marks (`crate::marks`) and the coronas
//! (`crate::corona`) through shader.wgsl's stage shader. Each mark shader per
//! lightmap page is its own material (CoDMP.exe 0x4e9369), and its pipeline has
//! its stage's exact blend pair and polygon offset.

use std::collections::HashMap;
use std::rc::Rc;

use glam::{Affine3A, Mat4};
use vcod_common::bsp::{self, DrawVert};
use vcod_common::mapworld::MapWorld;
use vcod_common::material::{
    AlphaGen, BlendFactor, Bundle, Clamp, DepthFunc, ImageRef, Material, MaterialLib,
    PolygonOffset, RgbGen, ShaderClock, Stage, TcGen, TexEnv,
};
use vcod_common::model::Vertex;
use vcod_common::pk3::Pk3Fs;
use vcod_common::shader::Shader;

use super::cod2::{self, Cod2Builder, Cod2World, LitBind};
use super::dynamic::ent_stage_args;
use super::image_buckets::WHITE;
use super::tables::{Table, WorldRecord};
use super::{
    AnimFrames, BundleImage, BundleViews, Depth, EntPass, ImageRule, Renderer, STAGE_PARAMS_SIZE,
    depth_bias, scene_pipeline, stage_animated, stage_bind_groups, stage_draw_facts, stage_params,
};
use crate::dlight::{Dlight, DlightBlend, DlightPass};
use crate::entity_material::{EntSkin, wgpu_blend_factor};
use crate::lightmap_blocks::LightmapPage;
use crate::marks::{
    self, MAX_MARK_VERTS, MAX_MARKS, Mark, MarkEntity, MarkPool, MarkRequest, MarkWorld, On,
    Stands, SurfaceLight,
};

/// What a mark stage's pipeline varies by: the blend pair, depth write,
/// two-sidedness and the polygon offset.
type PipeKey = (
    Option<(BlendFactor, BlendFactor)>,
    bool,
    bool,
    Option<PolygonOffset>,
);

/// One dlight stage of a mark material (shader doc 3.1.5): its params
/// slot, the dlight pass's pipeline keys and its bind groups.
struct MarkDlight {
    slot: u32,
    blend: DlightBlend,
    two_sided: bool,
    bias: bool,
    mat: AnimFrames,
    stage: AnimFrames,
}

/// One stage of a mark material: its params slot, pipeline and bind groups.
struct MarkBatch {
    slot: u32,
    pipeline: usize,
    /// group(1): bundle-0 image + lightmap page + samplers.
    mat: AnimFrames,
    /// group(2): params UBO slot + bundle-1 image.
    stage: AnimFrames,
}

/// Params slots for mark shader stages; the stock decals use a few dozen.
const MAX_MARK_SLOTS: u64 = 256;
/// The pool's fragments plus a frame's temporary ones (one `markShadow` a player). CoD4's pool
/// holds more and smaller ones: at most 6144 points and 4096 triangles.
const MAX_DRAWN: usize = MAX_MARKS + 256;
const MAX_SPRITES: usize = bsp::MAX_MAP_CORONAS;
const MAX_VERTS: usize = MAX_DRAWN * MAX_MARK_VERTS + MAX_SPRITES * 4;
const MAX_INDICES: usize = MAX_DRAWN * (MAX_MARK_VERTS - 2) * 3 + MAX_SPRITES * 6;
const AXES_SIZE: usize = std::mem::size_of::<[[f32; 3]; 2]>();

/// A mark shader's parse and its params slot per stage, then its dlight
/// stages and theirs.
struct MarkShader {
    shader: Material,
    sort: f32,
    slots: Vec<u32>,
    dlight: Vec<(Material, u32)>,
    /// Registration order, which stands for its decal image's load order.
    rank: u32,
}

/// Retail keys a mark by its lightmap copy's sorted index: by sort, then the
/// decal image's number, then the lightmap page's, a page-less mark first
/// (0x4fb790, events doc 9.6).
fn run_order(sort: f32, rank: u32, lightmap: u16) -> (f32, u32, i32) {
    let page = if lightmap == bsp::NO_LIGHTMAP {
        -1
    } else {
        i32::from(lightmap)
    };
    (sort, rank, page)
}

fn cmp_runs(a: &(f32, u32, i32), b: &(f32, u32, i32)) -> std::cmp::Ordering {
    a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2)))
}

/// What the uploaded mark buffers were built from: the pool's set, each
/// mark's vertex colour (it moves only inside a fade window) and whether
/// temporary marks were in them.
#[derive(PartialEq)]
struct Built {
    generation: u64,
    rgba: Vec<[u8; 4]>,
    temporaries: bool,
}

/// What moves a run of marks.
#[derive(Copy, Clone, PartialEq, Eq, Hash)]
enum Carried {
    /// Nothing: the world and its static models.
    Still,
    /// The model of an entity, by number.
    Model(u32),
    /// An entity's brush model.
    Brush(u32),
}

impl Carried {
    fn of(on: On) -> Carried {
        match on {
            On::World | On::Static(_) => Carried::Still,
            On::Entity(n, Some(_)) => Carried::Model(n),
            On::Entity(n, None) => Carried::Brush(n),
        }
    }
}

/// One run of marks sharing a shader, a surface light and what moves them, in draw order.
#[derive(Clone)]
pub(super) struct MarkRun {
    key: (String, u16),
    light: SurfaceLight,
    carried: Carried,
    /// The instance or world record of [`Self::carried`] this frame; `None` draws nothing.
    row: Option<u32>,
    first: u32,
    count: u32,
    /// The run's vertices, `first` and count.
    verts: (u32, u32),
    pub(super) sort: f32,
}

/// What `MarkPass::update` borrows from the renderer.
pub(super) struct MarkCtx<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub fs: &'a Pk3Fs,
    pub shader_lib: &'a MaterialLib,
    pub material_layout: &'a wgpu::BindGroupLayout,
    pub stage_layout: &'a wgpu::BindGroupLayout,
    pub white_view: &'a wgpu::TextureView,
    pub white_lightmap: &'a LightmapPage,
    pub lightmap_sampler: &'a wgpu::Sampler,
    pub image_gamma: Option<&'a [u8; 256]>,
    pub textures: crate::texture_settings::TextureSettings,
}

pub(super) struct MarkPass {
    pub(super) pool: MarkPool,
    world: MarkWorld,
    lightmaps: Vec<LightmapPage>,
    vertex_buf: wgpu::Buffer,
    index_buf: wgpu::Buffer,
    params_buf: wgpu::Buffer,
    params_stride: u64,
    slots_used: u32,
    /// `None`: no stage draws, or out of params slots; warned once.
    shaders: HashMap<String, Option<MarkShader>>,
    materials: HashMap<(String, u16), Vec<MarkBatch>>,
    /// By shader and surface light, with its row in the tables' `world_records`. Any other shader
    /// draws its stages.
    lit: HashMap<String, HashMap<SurfaceLight, (LitBind, u32)>>,
    /// The records of `lit`'s on a moved brush model, by its `transforms` row.
    moved: HashMap<(u32, u32), u32>,
    /// Entity models' marks' materials.
    skins: HashMap<String, Rc<EntSkin>>,
    /// Entity models' marks, in their models' space.
    model_verts: wgpu::Buffer,
    dlights: HashMap<(String, u16), Vec<MarkDlight>>,
    /// The marks' vertex positions, for the dlights' reach.
    positions: Vec<[f32; 3]>,
    /// Zero tangent axes under the marks' vertices: they project on the
    /// world axes.
    no_axes: wgpu::Buffer,
    /// The marks' axes, for the lit ones' normal maps.
    axes_buf: wgpu::Buffer,
    module: wgpu::ShaderModule,
    layout: wgpu::PipelineLayout,
    /// The scene target's format and sample count (`Renderer::world_format`,
    /// `Renderer::samples`).
    target: (wgpu::TextureFormat, u32),
    pipelines: Vec<(PipeKey, wgpu::RenderPipeline)>,
    views: HashMap<String, BundleImage>,
    /// The marks' own runs and the vertex and index counts they fill.
    mark_runs: Vec<MarkRun>,
    mark_fill: (u32, u32),
    /// `None`: the buffers are stale (map change, restart, shader reopen).
    built: Option<Built>,
    /// Buffer rebuilds so far, for the test.
    #[cfg(test)]
    rebuilds: u32,
    /// The marks' and this view's sprites' runs, by sort.
    pub(super) runs: Vec<MarkRun>,
}

impl MarkPass {
    /// `module` is shader.wgsl and `layout` the stage pipeline layout.
    pub(super) fn new(
        device: &wgpu::Device,
        module: wgpu::ShaderModule,
        layout: wgpu::PipelineLayout,
        target: (wgpu::TextureFormat, u32),
    ) -> MarkPass {
        let align = device.limits().min_uniform_buffer_offset_alignment as u64;
        let params_stride = STAGE_PARAMS_SIZE.div_ceil(align) * align;
        let buf = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        MarkPass {
            pool: MarkPool::default(),
            world: MarkWorld::default(),
            lightmaps: Vec::new(),
            vertex_buf: buf(
                "mark vertices",
                (MAX_VERTS * std::mem::size_of::<DrawVert>()) as u64,
                wgpu::BufferUsages::VERTEX,
            ),
            index_buf: buf(
                "mark indices",
                (MAX_INDICES * 4) as u64,
                wgpu::BufferUsages::INDEX,
            ),
            params_buf: buf(
                "mark stage params",
                MAX_MARK_SLOTS * params_stride,
                wgpu::BufferUsages::UNIFORM,
            ),
            params_stride,
            slots_used: 0,
            shaders: HashMap::new(),
            materials: HashMap::new(),
            lit: HashMap::new(),
            moved: HashMap::new(),
            skins: HashMap::new(),
            model_verts: buf(
                "entity mark vertices",
                (marks::COD4_POINTS * std::mem::size_of::<Vertex>()) as u64,
                wgpu::BufferUsages::VERTEX,
            ),
            dlights: HashMap::new(),
            positions: Vec::new(),
            no_axes: buf(
                "mark dlight axes",
                (MAX_VERTS * 12) as u64,
                wgpu::BufferUsages::VERTEX,
            ),
            axes_buf: buf(
                "mark axes",
                (MAX_VERTS * AXES_SIZE) as u64,
                wgpu::BufferUsages::VERTEX,
            ),
            module,
            layout,
            target,
            pipelines: Vec::new(),
            views: HashMap::new(),
            mark_runs: Vec::new(),
            mark_fill: (0, 0),
            built: None,
            #[cfg(test)]
            rebuilds: 0,
            runs: Vec::new(),
        }
    }

    /// The old map's marks go.
    pub(super) fn load(&mut self, world: MarkWorld, lightmaps: Vec<LightmapPage>) {
        self.unload();
        self.world = world;
        self.lightmaps = lightmaps;
    }

    /// The map's mark materials on each light of the surfaces and models marks fall on.
    pub(super) fn bind_lit(
        &self,
        b: &mut Cod2Builder,
        (fs, views, textures): (
            &Pk3Fs,
            &mut BundleViews,
            &crate::texture_settings::TextureSettings,
        ),
        lib: &MaterialLib,
        map: &MapWorld,
    ) -> Vec<(String, SurfaceLight, LitBind)> {
        let (on_world, on_models) = (self.world.lights(), self.world.model_lights());
        let on_world = map.mark_materials.iter().map(|&(m, _)| (m, &on_world));
        let on_models = (map.mark_materials.iter()).filter_map(|&(_, m)| Some((m?, &on_models)));
        let mut out = Vec::new();
        for (m, lights) in on_world.chain(on_models) {
            let Some(sh) = lib.get(&map.materials[m as usize].name) else {
                continue;
            };
            let Some(state) = stage_draw_facts(sh, 0) else {
                continue;
            };
            let rule = ImageRule::world(textures, sh);
            for &l in lights {
                let bind = if cod2::draws_lit(sh, l.lightmap, b.page_count(), state.variant) {
                    let on = (l.lightmap, l.probe, l.primary);
                    b.bind_in(fs, views, rule, sh, on, state)
                } else if cod2::draws_cod4_model(sh, state.variant) && b.has_model_volume() {
                    let on = (l.probe, l.primary);
                    b.bind_cod4_model(fs, views, rule, sh, on, state)
                } else {
                    continue;
                };
                out.push((sh.name.clone(), l, bind));
            }
        }
        out
    }

    pub(super) fn set_lit(
        &mut self,
        marks: Vec<(String, SurfaceLight, LitBind)>,
        records: &mut Table<WorldRecord>,
    ) {
        for (shader, light, m) in marks {
            let row = records.push(WorldRecord {
                material: m.material,
                lighting: m.lightmap,
                transform: 0,
                _pad: 0,
            });
            self.lit.entry(shader).or_default().insert(light, (m, row));
        }
    }

    fn lit(&self, shader: &str, light: SurfaceLight) -> Option<&(LitBind, u32)> {
        self.lit.get(shader)?.get(&light)
    }

    pub(super) fn unload(&mut self) {
        self.pool.clear();
        self.lit.clear();
        self.moved.clear();
        self.skins.clear();
        self.world = MarkWorld::default();
        self.lightmaps.clear();
        self.materials.clear();
        self.dlights.clear();
        self.mark_runs.clear();
        self.mark_fill = (0, 0);
        self.built = None;
        self.runs.clear();
    }

    /// Search paths changed: shaders and images resolve again.
    pub(super) fn reopen(&mut self) {
        self.shaders.clear();
        self.materials.clear();
        self.dlights.clear();
        self.views.clear();
        self.slots_used = 0;
        self.built = None;
    }

    pub(super) fn live(&self) -> usize {
        self.pool.len()
    }

    /// `CG_MapRestart`'s `CG_InitMarkPolys` (cgame 0x3002cabe).
    pub(super) fn clear(&mut self) {
        self.pool.clear();
        self.mark_runs.clear();
        self.mark_fill = (0, 0);
        self.built = None;
        self.runs.clear();
    }

    /// One frame of `CG_ImpactMark` and `CG_AddMarks`: `temporary` marks draw
    /// this frame only, the newest first, a run per (shader, lightmap). With
    /// `cg_marks 0` the cgame neither places, draws nor expires any.
    pub(super) fn update(
        &mut self,
        ctx: &MarkCtx,
        requests: &[MarkRequest],
        temporary: &[MarkRequest],
        now_ms: i32,
        time: ShaderClock,
        enabled: bool,
    ) {
        if !enabled {
            self.runs.clear();
            self.mark_runs.clear();
            self.mark_fill = (0, 0);
            self.built = None;
            return;
        }
        for req in requests {
            self.pool.impact(&self.world, req, now_ms);
        }
        self.pool.expire(now_ms);
        // added during the packet entities, before `CG_AddMarks`
        let mut room = MAX_DRAWN - MAX_MARKS;
        let temps: Vec<Mark> = temporary
            .iter()
            .flat_map(|req| marks::place(&self.world, req, now_ms))
            .map(|mut m| {
                m.pieces.truncate(room);
                room -= m.pieces.len();
                m
            })
            .collect();
        let built = Built {
            generation: self.pool.generation(),
            rgba: self.pool.draw_order().map(|m| m.rgba_at(now_ms)).collect(),
            temporaries: !temps.is_empty(),
        };
        // temporary marks move every frame; only their absence lets it skip
        if !built.temporaries && self.built.as_ref() == Some(&built) {
            self.write_params(ctx, time);
            self.runs.clone_from(&self.mark_runs);
            return;
        }
        self.runs.clear();
        self.mark_runs.clear();
        self.mark_fill = (0, 0);
        self.built = Some(built);
        #[cfg(test)]
        {
            self.rebuilds += 1;
        }
        // each run's fragments: the mark, then the piece of it
        type Run = (String, SurfaceLight, Carried);
        let mut groups: Vec<(Run, Vec<(usize, usize)>)> = Vec::new();
        // CoD4's marks are drawn as the pool has them, so another shader ends a run
        let mut group_of: HashMap<(Option<&str>, SurfaceLight, Carried), usize> = HashMap::new();
        for (i, m) in temps.iter().chain(self.pool.draw_order()).enumerate() {
            let by = Carried::of(m.on);
            for (n, piece) in m.pieces.iter().enumerate() {
                let key = ((!m.stays()).then_some(&*m.shader), piece.light, by);
                let open = group_of.get(&key).copied();
                let at = open.filter(|&g| groups[g].0.0 == m.shader);
                let at = at.unwrap_or_else(|| {
                    groups.push(((m.shader.clone(), piece.light, by), Vec::new()));
                    group_of.insert(key, groups.len() - 1);
                    groups.len() - 1
                });
                groups[at].1.push((i, n));
            }
        }
        groups.retain(
            |((name, light, by), _)| match (by, self.lit(name, *light)) {
                (Carried::Model(_), _) => {
                    self.skins.contains_key(name) && self.ensure_shader(ctx, name)
                }
                (_, Some(_)) => self.ensure_shader(ctx, name),
                // the stages have no pose to draw it at
                (Carried::Brush(_), None) => false,
                (Carried::Still, None) => self
                    .material(ctx, &(name.clone(), light.lightmap))
                    .is_some(),
            },
        );
        let marks: Vec<&Mark> = temps.iter().chain(self.pool.draw_order()).collect();
        let mut verts: Vec<DrawVert> = Vec::new();
        let mut model_verts: Vec<Vertex> = Vec::new();
        let mut axes: Vec<[[f32; 3]; 2]> = Vec::new();
        let mut indices: Vec<u32> = Vec::new();
        let mut runs = Vec::new();
        for (place, ((name, light, by), members)) in (0..).zip(groups) {
            let stays = members.first().is_some_and(|&(i, _)| marks[i].stays());
            let Some(order) = self.shaders[&name].as_ref().map(|s| {
                let rank = if stays { place } else { s.rank };
                run_order(s.sort, rank, light.lightmap)
            }) else {
                continue;
            };
            let first = indices.len() as u32;
            let first_vert = verts.len() as u32;
            for (i, n) in members {
                let m = marks[i];
                let piece = &m.pieces[n].verts;
                let rgba = m.rgba_at(now_ms);
                let base = match m.on {
                    On::Entity(_, Some(bone)) => {
                        let base = model_verts.len();
                        model_verts.extend(piece.iter().map(|v| model_vert(v, bone, m, rgba)));
                        base
                    }
                    _ => {
                        let base = verts.len();
                        verts.extend(piece.iter().map(|v| DrawVert {
                            pos: v.pos,
                            uv: v.st,
                            lm_uv: v.lm,
                            normal: v.normal,
                            color: rgba,
                        }));
                        axes.extend(piece.iter().map(|_| m.axes));
                        base
                    }
                } as u32;
                for k in 1..piece.len().saturating_sub(1) as u32 {
                    indices.extend_from_slice(&[base, base + k, base + k + 1]);
                }
            }
            runs.push((
                order,
                MarkRun {
                    key: (name, light.lightmap),
                    light,
                    carried: by,
                    row: None,
                    first,
                    count: indices.len() as u32 - first,
                    verts: (first_vert, verts.len() as u32 - first_vert),
                    sort: order.0,
                },
            ));
        }
        runs.sort_by(|(a, _), (b, _)| cmp_runs(a, b));
        let runs: Vec<MarkRun> = runs.into_iter().map(|(_, r)| r).collect();
        ctx.queue
            .write_buffer(&self.vertex_buf, 0, bytemuck::cast_slice(&verts));
        ctx.queue
            .write_buffer(&self.index_buf, 0, bytemuck::cast_slice(&indices));
        ctx.queue
            .write_buffer(&self.axes_buf, 0, bytemuck::cast_slice(&axes));
        ctx.queue
            .write_buffer(&self.model_verts, 0, bytemuck::cast_slice(&model_verts));
        self.write_params(ctx, time);
        self.positions = verts.iter().map(|v| v.pos).collect();
        self.mark_fill = (verts.len() as u32, indices.len() as u32);
        self.mark_runs = runs.clone();
        self.runs = runs;
    }

    /// The animated stages' params for `time`; they move without the marks.
    fn write_params(&self, ctx: &MarkCtx, time: ShaderClock) {
        for ms in self.shaders.values().flatten() {
            let stages = (ms.slots.iter().enumerate()).map(|(si, &slot)| (&ms.shader, si, slot));
            let dlights = ms.dlight.iter().map(|(sh, slot)| (sh, 0, *slot));
            for (sh, si, slot) in stages.chain(dlights) {
                if stage_animated(sh, si)
                    && let Some(p) = stage_params(sh, si, time)
                {
                    ctx.queue.write_buffer(
                        &self.params_buf,
                        u64::from(slot) * self.params_stride,
                        bytemuck::bytes_of(&p),
                    );
                }
            }
        }
    }

    /// Builds `name`'s unlit material ahead of `set_sprites`, which has no
    /// file system to load it with. `false` when it cannot draw.
    pub(super) fn prepare_sprites(&mut self, ctx: &MarkCtx, name: &str) -> bool {
        self.material(ctx, &(name.to_string(), bsp::NO_LIGHTMAP))
            .is_some()
    }

    /// This view's sprites of the prepared shader `name`, after the marks
    /// in the buffers and merged into `runs` by sort (after the marks on a
    /// tie). Replaces the last view's sprites.
    pub(super) fn set_sprites(
        &mut self,
        queue: &wgpu::Queue,
        name: &str,
        sprites: &[crate::corona::Sprite],
    ) {
        self.runs.clone_from(&self.mark_runs);
        let key = (name.to_string(), bsp::NO_LIGHTMAP);
        let Some(sort) = self
            .shaders
            .get(name)
            .and_then(|s| s.as_ref())
            .map(|s| s.sort)
        else {
            return;
        };
        if sprites.is_empty() || !self.materials.contains_key(&key) {
            return;
        }
        let sprites = &sprites[..sprites.len().min(MAX_SPRITES)];
        let (v0, i0) = self.mark_fill;
        let mut verts = Vec::with_capacity(sprites.len() * 4);
        let mut indices = Vec::with_capacity(sprites.len() * 6);
        for (n, sp) in sprites.iter().enumerate() {
            let base = v0 + n as u32 * 4;
            for (pos, uv) in sp.corners.iter().zip(crate::corona::UVS) {
                verts.push(DrawVert {
                    pos: *pos,
                    uv,
                    lm_uv: [0.0; 2],
                    normal: [0.0; 3],
                    color: sp.rgba,
                });
            }
            indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
        let vsize = std::mem::size_of::<DrawVert>() as u64;
        queue.write_buffer(
            &self.vertex_buf,
            u64::from(v0) * vsize,
            bytemuck::cast_slice(&verts),
        );
        queue.write_buffer(
            &self.index_buf,
            u64::from(i0) * 4,
            bytemuck::cast_slice(&indices),
        );
        let at = self.runs.partition_point(|r| r.sort <= sort);
        self.runs.insert(
            at,
            MarkRun {
                key,
                light: SurfaceLight::NONE,
                carried: Carried::Still,
                row: None,
                first: i0,
                count: indices.len() as u32,
                verts: (v0, verts.len() as u32),
                sort,
            },
        );
    }

    /// Registers `name` on first use; whether it draws.
    fn ensure_shader(&mut self, ctx: &MarkCtx, name: &str) -> bool {
        if !self.shaders.contains_key(name) {
            let ms = self.register(ctx, name);
            self.shaders.insert(name.to_string(), ms);
        }
        self.shaders[name].is_some()
    }

    /// The stage draws for a (shader, lightmap), built on first use.
    fn material(&mut self, ctx: &MarkCtx, key: &(String, u16)) -> Option<&Vec<MarkBatch>> {
        self.ensure_shader(ctx, &key.0);
        let ms = self.shaders[&key.0].as_ref()?;
        if !self.materials.contains_key(key) {
            let lm_view = match key.1 {
                bsp::NO_LIGHTMAP => ctx.white_lightmap,
                i => self.lightmaps.get(i as usize).unwrap_or(ctx.white_lightmap),
            };
            let mut bundle_views = BundleViews {
                views: std::mem::take(&mut self.views),
                table: ctx.image_gamma,
                store: ctx.textures.store(),
                prefetched: None,
            };
            let mut batches = Vec::new();
            for (si, st) in ms.shader.stages.iter().enumerate() {
                let Some(cs) = ms.shader.classify_stage(si) else {
                    continue;
                };
                let pipe_key = (st.blend, cs.depth_write, cs.two_sided, ms.shader.depth_bias);
                let pipeline = match self.pipelines.iter().position(|(k, _)| *k == pipe_key) {
                    Some(i) => i,
                    None => {
                        let p = mark_pipeline(
                            ctx.device,
                            &self.module,
                            self.target,
                            &self.layout,
                            &pipe_key,
                        );
                        self.pipelines.push((pipe_key, p));
                        self.pipelines.len() - 1
                    }
                };
                let (mat, stage) = stage_bind_groups(
                    ctx.device,
                    ctx.queue,
                    ctx.fs,
                    ctx.material_layout,
                    ctx.stage_layout,
                    &self.params_buf,
                    STAGE_PARAMS_SIZE,
                    ctx.white_view,
                    lm_view,
                    ctx.lightmap_sampler,
                    &mut bundle_views,
                    ImageRule::world(&ctx.textures, &ms.shader),
                    st,
                );
                batches.push(MarkBatch {
                    slot: ms.slots[si],
                    pipeline,
                    mat,
                    stage,
                });
            }
            let mut dlights = Vec::new();
            for (sh, slot) in &ms.dlight {
                let (Some(blend), Some(cs)) =
                    (DlightBlend::of(&sh.stages[0]), sh.classify_stage(0))
                else {
                    log::warn!(
                        "{}: dlight stage blend {:?} not drawn",
                        key.0,
                        sh.stages[0].blend
                    );
                    continue;
                };
                let (mat, stage) = stage_bind_groups(
                    ctx.device,
                    ctx.queue,
                    ctx.fs,
                    ctx.material_layout,
                    ctx.stage_layout,
                    &self.params_buf,
                    STAGE_PARAMS_SIZE,
                    ctx.white_view,
                    lm_view,
                    ctx.lightmap_sampler,
                    &mut bundle_views,
                    ImageRule::world(&ctx.textures, sh),
                    &sh.stages[0],
                );
                dlights.push(MarkDlight {
                    slot: *slot,
                    blend,
                    two_sided: cs.two_sided,
                    bias: ms.shader.depth_bias.is_some(),
                    mat,
                    stage,
                });
            }
            self.views = bundle_views.views;
            self.materials.insert(key.clone(), batches);
            self.dlights.insert(key.clone(), dlights);
        }
        self.materials.get(key)
    }

    /// Mark shaders registered so far.
    #[cfg(any(test, feature = "testing"))]
    pub(super) fn registered(&self) -> usize {
        self.shaders.len()
    }

    /// Builds ahead what a first mark of each shader would build in its frame,
    /// unlit (`NO_LIGHTMAP`): the pipelines all at once (`par_build`),
    /// registered in the same order.
    pub(super) fn prewarm<'a>(&mut self, ctx: &MarkCtx, names: impl IntoIterator<Item = &'a str>) {
        let mut names: Vec<&str> = names.into_iter().collect();
        for name in &names {
            self.ensure_shader(ctx, name);
            if let Some(on_models) = self.world.on_models(name).map(str::to_string) {
                self.ensure_shader(ctx, &on_models);
            }
        }
        // a lit one was built with the map
        names.retain(|name| !self.lit.contains_key(*name));
        let mut fresh: Vec<PipeKey> = Vec::new();
        for name in &names {
            let Some(ms) = &self.shaders[*name] else {
                continue;
            };
            for (si, st) in ms.shader.stages.iter().enumerate() {
                let Some(cs) = ms.shader.classify_stage(si) else {
                    continue;
                };
                let key = (st.blend, cs.depth_write, cs.two_sided, ms.shader.depth_bias);
                if !fresh.contains(&key) && !self.pipelines.iter().any(|(k, _)| *k == key) {
                    fresh.push(key);
                }
            }
        }
        let (module, target, layout) = (&self.module, self.target, &self.layout);
        let built = super::par_build(fresh.len(), |i| {
            mark_pipeline(ctx.device, module, target, layout, &fresh[i])
        });
        self.pipelines.extend(fresh.into_iter().zip(built));
        for name in names {
            self.material(ctx, &(name.to_string(), bsp::NO_LIGHTMAP));
        }
    }

    /// Parses a mark shader and fills its params slots. A name with no
    /// script draws its image blended under vertex colour.
    fn register(&mut self, ctx: &MarkCtx, name: &str) -> Option<MarkShader> {
        let shader = match ctx.shader_lib.get(name) {
            Some(sh) if !sh.stages.is_empty() => sh.clone(),
            Some(_) => {
                log::warn!("mark shader {name}: no stages, not drawn");
                return None;
            }
            None => {
                log::warn!("mark shader {name}: no script, drawing its image blended");
                implicit_mark_shader(name)
            }
        };
        // only a block with a perLight stage (or the copy) takes the
        // dlights, never `dlightshader` (0x5106ae)
        let dl = crate::dlight::stage_shaders(&shader, None);
        let n = shader.stages.len() as u32;
        let total = n + dl.len() as u32;
        if u64::from(self.slots_used + total) > MAX_MARK_SLOTS {
            log::warn!("mark shader {name}: out of params slots, not drawn");
            return None;
        }
        let first = self.slots_used;
        self.slots_used += total;
        let slots: Vec<u32> = (first..first + n).collect();
        let dlight: Vec<(Material, u32)> = dl.into_iter().zip(first + n..).collect();
        let stages = (slots.iter().enumerate()).map(|(si, &slot)| (&shader, si, slot));
        for (sh, si, slot) in stages.chain(dlight.iter().map(|(sh, slot)| (sh, 0, *slot))) {
            if let Some(p) = stage_params(sh, si, 0.0) {
                ctx.queue.write_buffer(
                    &self.params_buf,
                    u64::from(slot) * self.params_stride,
                    bytemuck::bytes_of(&p),
                );
            }
        }
        Some(MarkShader {
            sort: shader.sort,
            shader,
            slots,
            dlight,
            rank: self.shaders.len() as u32,
        })
    }

    /// The caller has bound the world camera at group 0. `lit` is the map's lit pipelines and the
    /// tables' group. Returns the draws.
    pub(super) fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        ri: usize,
        time: ShaderClock,
        lit: Option<(&Cod2World, &wgpu::BindGroup)>,
    ) -> u32 {
        let run = &self.runs[ri];
        pass.set_vertex_buffer(0, self.vertex_buf.slice(..));
        pass.set_index_buffer(self.index_buf.slice(..), wgpu::IndexFormat::Uint32);
        if let Some(((m, row), (world, tables))) = self.lit(&run.key.0, run.light).zip(lit) {
            let row = match run.carried {
                Carried::Still => Some(*row),
                _ => run.row,
            };
            let Some(row) = row else {
                return 0;
            };
            pass.set_pipeline(world.pipeline(m, false));
            pass.set_bind_group(1, tables, &[]);
            pass.set_vertex_buffer(1, self.axes_buf.slice(..));
            let indices = run.first..run.first + run.count;
            pass.draw_indexed(indices, 0, row..row + 1);
            return 1;
        }
        let Some(batches) = self.materials.get(&run.key) else {
            return 0;
        };
        for sb in batches {
            pass.set_pipeline(&self.pipelines[sb.pipeline].1);
            pass.set_bind_group(1, sb.mat.bind_group(time), &[]);
            pass.set_bind_group(
                2,
                sb.stage.bind_group(time),
                &[u32::try_from(u64::from(sb.slot) * self.params_stride)
                    .expect("mark params slot offset fits a dynamic offset")],
            );
            pass.draw_indexed(run.first..run.first + run.count, 0, 0..1);
        }
        batches.len() as u32
    }

    /// Run `ri`'s dlight stages once per light that touches its vertices, over
    /// the whole run on the world axes (shader doc 3.1.5). The caller has bound
    /// the world camera at group 0. Returns the draws.
    pub(super) fn draw_dlights(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        ri: usize,
        time: ShaderClock,
        lights: &[Dlight],
        dl: &DlightPass,
    ) -> u32 {
        let run = &self.runs[ri];
        let Some(stages) = self.dlights.get(&run.key).filter(|s| !s.is_empty()) else {
            return 0;
        };
        let (v0, n) = run.verts;
        let Some(pos) = self.positions.get(v0 as usize..(v0 + n) as usize) else {
            return 0;
        };
        let mut drawn = 0;
        for (li, l) in lights.iter().enumerate() {
            if !crate::dlight::touches(l, pos) {
                continue;
            }
            if drawn == 0 {
                pass.set_vertex_buffer(0, self.vertex_buf.slice(..));
                pass.set_vertex_buffer(1, self.no_axes.slice(..));
                pass.set_index_buffer(self.index_buf.slice(..), wgpu::IndexFormat::Uint32);
            }
            pass.set_bind_group(3, &dl.bg, &[dl.world_axes_offset(li)]);
            for d in stages {
                pass.set_pipeline(dl.pipeline(d.blend, d.two_sided, d.bias));
                pass.set_bind_group(1, d.mat.bind_group(time), &[]);
                pass.set_bind_group(
                    2,
                    d.stage.bind_group(time),
                    &[u32::try_from(u64::from(d.slot) * self.params_stride)
                        .expect("mark params slot offset fits a dynamic offset")],
                );
                pass.draw_indexed(run.first..run.first + run.count, 0, 0..1);
                drawn += 1;
            }
        }
        drawn
    }
}

/// A mark's point on `bone` of an entity model.
fn model_vert(v: &marks::MarkVert, bone: u8, m: &Mark, color: [u8; 4]) -> Vertex {
    Vertex {
        pos: v.pos,
        normal: v.normal,
        uv: v.st,
        bone_indices: [bone, 0, 0, 0],
        bone_weights: [1.0, 0.0, 0.0, 0.0],
        color,
        tangent: m.axes[0],
        binormal: m.axes[1],
    }
}

/// A mark stage's pipeline: its blend pair on colour and alpha alike, as GL
/// blends, the back faces culled unless two-sided.
fn mark_pipeline(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    target: (wgpu::TextureFormat, u32),
    layout: &wgpu::PipelineLayout,
    (blend, depth_write, two_sided, offset): &PipeKey,
) -> wgpu::RenderPipeline {
    let blend = blend.as_ref().map(|(src, dst)| {
        let c = wgpu::BlendComponent {
            src_factor: wgpu_blend_factor(src),
            dst_factor: wgpu_blend_factor(dst),
            operation: wgpu::BlendOperation::Add,
        };
        wgpu::BlendState { color: c, alpha: c }
    });
    scene_pipeline(
        device,
        module,
        target,
        &format!("mark stage {blend:?} depthwrite={depth_write} twosided={two_sided} {offset:?}"),
        layout,
        ("vs_stage", "fs_stage"),
        offset.map(depth_bias).unwrap_or_default(),
        false,
        blend,
        *depth_write,
        wgpu::CompareFunction::LessEqual,
        (!two_sided).then_some(wgpu::Face::Back),
    )
}

fn implicit_mark_shader(name: &str) -> Material {
    let bundle = |image| Bundle {
        image,
        anim: None,
        clamp: Clamp::NONE,
        tcmods: Vec::new(),
        tc_gen: TcGen::Base,
        env: TexEnv::Modulate,
    };
    Material::from_shader(&Shader {
        name: name.to_string(),
        stages: vec![Stage {
            bundles: vec![
                bundle(ImageRef::Path(name.to_string())),
                bundle(ImageRef::Lightmap),
            ],
            blend: Some((BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha)),
            depth_write: None,
            alpha_func: None,
            depth_func: DepthFunc::LessEqual,
            rgb_gen: RgbGen::Vertex,
            alpha_gen: AlphaGen::Vertex,
        }],
        polygon_offset: Some(PolygonOffset::Single),
        ..Shader::default()
    })
}

impl Renderer {
    /// The marks on entities (cod4-effects.md 21.1), after the frame's models are set and ahead of
    /// [`Self::set_marks`] with the same `requests`: `gone` left the snapshots, `state` is an entity
    /// as this frame draws it.
    pub(crate) fn mark_entities<'a>(
        &mut self,
        fs: &Pk3Fs,
        requests: &[MarkRequest],
        time: f64,
        gone: impl Iterator<Item = u32>,
        state: &dyn Fn(u32) -> Option<MarkEntity<'a>>,
    ) {
        gone.for_each(|n| self.marks.pool.free_entity(n));
        self.marks.pool.carry(state);
        for (req, n) in requests.iter().filter_map(|r| Some((r, r.entity?))) {
            let Some(ent) = state(n) else { continue };
            let d = &self.dynamic;
            let posed = match ent.body.stands() {
                Stands::Instance(i) => match d.placed.binary_search_by_key(&i, |p| p.src) {
                    Ok(at) => Some(&d.placed[at].raw),
                    Err(_) => continue,
                },
                Stands::Brush(..) => None,
            };
            let bone = |b: u8| {
                let Some(raw) = posed else {
                    return Affine3A::IDENTITY;
                };
                let at = Affine3A::from_mat4(Mat4::from_cols_array(&raw.transform));
                let skin = d.bone_mats.get(raw.bone_base as usize + usize::from(b));
                skin.map_or(at, |m| at * Affine3A::from_mat4(Mat4::from_cols_array(m)))
            };
            let MarkPass { pool, world, .. } = &mut self.marks;
            pool.strike(world, req, (time * 1000.0) as i32, (n, &ent), &bone);
            self.mark_skin(fs, &req.shader);
        }
    }

    /// The material of `shader`'s marks on entity models.
    fn mark_skin(&mut self, fs: &Pk3Fs, shader: &str) {
        let Some(name) = self.marks.world.on_models(shader) else {
            return;
        };
        if self.marks.skins.contains_key(name) {
            return;
        }
        let name = name.to_string();
        let skin = self.dynamic.materials.skin(
            &self.device,
            &self.queue,
            &mut self.tables,
            (fs, &self.model_images),
            &self.shader_lib,
            self.image_gamma.as_ref(),
            &name,
        );
        self.marks.skins.insert(name, skin);
    }

    /// Finds the row each run on an entity draws at this frame. Returns the entity records they
    /// push.
    pub(super) fn place_entity_marks(&mut self) -> usize {
        let marks = &mut self.marks;
        let mut records = 0;
        for i in 0..marks.runs.len() {
            let run = &marks.runs[i];
            let row = match run.carried {
                Carried::Still => continue,
                Carried::Model(n) => {
                    let Some(Stands::Instance(src)) = marks.pool.stands(n) else {
                        continue;
                    };
                    records += marks.skins.get(&run.key.0).map_or(0, |s| s.stages.len());
                    let at = self.dynamic.instance_src.binary_search(&src);
                    at.ok().map(|k| k as u32)
                }
                Carried::Brush(n) => {
                    let Some(Stands::Brush(model, pose)) = marks.pool.stands(n) else {
                        continue;
                    };
                    let Some(&(_, still)) = marks.lit(&run.key.0, run.light) else {
                        continue;
                    };
                    let moved = self.world.as_ref().and_then(|w| w.moved_records.get(model));
                    if pose == Mat4::IDENTITY {
                        Some(still)
                    } else if let Some(Some(r)) = moved {
                        let records = &mut self.tables.world_records;
                        let at = marks.moved.entry((still, r.transform));
                        Some(*at.or_insert_with(|| {
                            let still = *records.get(still);
                            records.push(WorldRecord {
                                transform: r.transform,
                                ..still
                            })
                        }))
                    } else {
                        None
                    }
                }
            };
            marks.runs[i].row = row;
        }
        self.tables.world_records.reserve_rows(&self.device);
        records
    }

    /// Whether run `ri` is on an entity's model, which [`Self::draw_model_marks`] draws.
    pub(super) fn marks_model(&self, ri: usize) -> bool {
        matches!(self.marks.runs[ri].carried, Carried::Model(_))
    }

    /// Run `ri` through the entity pipelines on its entity's instance. The caller has bound the
    /// camera at group 0. Returns the draws.
    pub(super) fn draw_model_marks(&self, pass: &mut wgpu::RenderPass<'_>, ri: usize) -> u32 {
        let (marks, run) = (&self.marks, &self.marks.runs[ri]);
        let Some((row, skin)) = run.row.zip(marks.skins.get(&run.key.0)) else {
            return 0;
        };
        pass.set_bind_group(1, &self.tables.group, &[]);
        pass.set_bind_group(2, &self.dynamic.bone_bg, &[]);
        pass.set_vertex_buffer(0, marks.model_verts.slice(..));
        pass.set_index_buffer(marks.index_buf.slice(..), wgpu::IndexFormat::Uint32);
        let ranges = (run.first..run.first + run.count, row..row + 1);
        let mut records = self.tables.ent_records.borrow_mut();
        let mut drawn = 0;
        for (si, a) in ent_stage_args(&mut *records, skin, WHITE, 0, ranges, Depth::Plain) {
            let world = &self.dynamic.materials.pipelines[skin.stages[si].pipeline].1;
            pass.set_pipeline(&world[EntPass::World as usize]);
            pass.draw_indexed(
                a.first_index..a.first_index + a.index_count,
                a.base_vertex,
                a.first_instance..a.first_instance + a.instance_count,
            );
            drawn += 1;
        }
        drawn
    }

    /// `time` is the fx clock in seconds, `temporary` this frame's own marks
    /// (`crate::blob_shadow`), `enabled` `cg_marks`.
    pub fn set_marks(
        &mut self,
        fs: &Pk3Fs,
        requests: &[crate::marks::MarkRequest],
        temporary: &[crate::marks::MarkRequest],
        time: f64,
        enabled: bool,
    ) {
        let now_ms = (time * 1000.0) as i32;
        let ctx = MarkCtx {
            device: &self.device,
            queue: &self.queue,
            fs,
            shader_lib: &self.shader_lib,
            material_layout: &self.material_layout,
            stage_layout: &self.stage_layout,
            white_view: &self.white_view,
            white_lightmap: &self.white_lightmap,
            lightmap_sampler: &self.lightmap_sampler,
            image_gamma: self.image_gamma.as_ref(),
            textures: self.textures,
        };
        if !self.level.coronas.is_empty() {
            self.marks.prepare_sprites(&ctx, crate::corona::SHADER);
        }
        self.marks.update(
            &ctx,
            requests,
            temporary,
            now_ms,
            ShaderClock(time),
            enabled,
        );
    }

    /// Builds every mark shader in `shaders` now (its images, stages and
    /// pipelines): a surface's first impact mark then binds only its
    /// lightmap (cod4-map-sweep.md 5).
    pub fn prewarm_marks<'a>(&mut self, fs: &Pk3Fs, shaders: impl IntoIterator<Item = &'a str>) {
        let shaders: Vec<&str> = shaders.into_iter().collect();
        let built = &mut self.level.prewarmed.marks;
        built.extend(shaders.iter().map(|s| s.to_string()));
        let ctx = MarkCtx {
            device: &self.device,
            queue: &self.queue,
            fs,
            shader_lib: &self.shader_lib,
            material_layout: &self.material_layout,
            stage_layout: &self.stage_layout,
            white_view: &self.white_view,
            white_lightmap: &self.white_lightmap,
            lightmap_sampler: &self.lightmap_sampler,
            image_gamma: self.image_gamma.as_ref(),
            textures: self.textures,
        };
        self.marks.prewarm(&ctx, shaders.iter().copied());
        for shader in shaders {
            self.mark_skin(fs, shader);
        }
    }

    /// `map_restart` frees every mark (cgame `CG_MapRestart` 0x3002ca60).
    pub fn clear_marks(&mut self) {
        self.marks.clear();
    }

    /// Mark shaders registered (their images and stages built) so far.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn mark_shaders(&self) -> usize {
        self.marks.registered()
    }

    /// Live marks in the pool, for the F3 `fx` line.
    pub fn mark_count(&self) -> usize {
        self.marks.live()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mark_runs_order_by_sort_then_image_then_page() {
        let mut keys = [
            run_order(6.0, 1, 0),
            run_order(6.0, 0, 3),
            run_order(6.0, 0, bsp::NO_LIGHTMAP),
            run_order(5.0, 9, 9),
            run_order(6.0, 0, 1),
        ];
        keys.sort_by(cmp_runs);
        assert_eq!(
            keys,
            [
                (5.0, 9, 9),
                (6.0, 0, -1),
                (6.0, 0, 1),
                (6.0, 0, 3),
                (6.0, 1, 0)
            ]
        );
    }

    #[test]
    fn marks_rebuild_only_when_the_set_or_a_fade_changes() {
        let fs = Pk3Fs::empty();
        let Some((mut r, _)) = Renderer::headless_sized(&fs, false, 1, (64, 64)) else {
            return;
        };
        r.marks.load(marks::tests::floor(), Vec::new());
        let req = |life_ms| MarkRequest {
            entity: None,
            shader: "gfx/impact/bullethole1".into(),
            origin: glam::Vec3::new(0.0, 0.0, 0.5),
            dir: glam::Vec3::Z,
            orientation: 0.0,
            rgba: [1.0; 4],
            fade: marks::Fade::Alpha,
            radius: 8.0,
            life_ms: Some(life_ms),
        };
        // seconds: add (2 s life), idle, idle, add a second, fade starts, expiry
        let steps: [(f64, Vec<MarkRequest>, u32); 6] = [
            (1.0, vec![req(2000)], 1),
            (1.1, vec![], 1),
            (1.2, vec![], 1),
            (1.3, vec![req(20_000)], 2),
            (2.5, vec![], 3),
            (3.1, vec![], 4),
        ];
        // The floor's two triangles meet under the origin: each mark is one
        // pooled fragment per triangle it touches.
        let mut per_mark = 0;
        for (time, requests, rebuilds) in steps {
            r.set_marks(&fs, &requests, &[], time, true);
            assert_eq!(r.marks.rebuilds, rebuilds, "at {time}");
            if per_mark == 0 {
                per_mark = r.mark_count();
            }
        }
        assert!(per_mark > 0);
        assert_eq!(r.mark_count(), per_mark, "only the 20 s mark is left");

        // CoD4's come in the pool's order, the last under the ones before it
        let stay = ["b", "a", "b"].map(|shader| MarkRequest {
            shader: shader.into(),
            life_ms: None,
            ..req(0)
        });
        r.clear_marks();
        r.set_marks(&fs, &stay, &[], 4.0, true);
        let runs: Vec<&str> = r.marks.runs.iter().map(|run| &*run.key.0).collect();
        assert_eq!(runs, ["b", "a", "b"], "one run a change of shader");
    }
}
