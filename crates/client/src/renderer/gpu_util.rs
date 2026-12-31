//! wgpu descriptor builders the passes share.

/// A texture binding seen by the fragment stage.
pub(crate) fn texture(
    binding: u32,
    sample_type: wgpu::TextureSampleType,
    view_dimension: wgpu::TextureViewDimension,
    multisampled: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension,
            multisampled,
        },
        count: None,
    }
}

pub(crate) fn texture_float(
    binding: u32,
    view_dimension: wgpu::TextureViewDimension,
) -> wgpu::BindGroupLayoutEntry {
    texture(
        binding,
        wgpu::TextureSampleType::Float { filterable: true },
        view_dimension,
        false,
    )
}

pub(crate) fn texture_2d(binding: u32) -> wgpu::BindGroupLayoutEntry {
    texture_float(binding, wgpu::TextureViewDimension::D2)
}

pub(crate) fn unfilterable_2d(binding: u32) -> wgpu::BindGroupLayoutEntry {
    texture(
        binding,
        wgpu::TextureSampleType::Float { filterable: false },
        wgpu::TextureViewDimension::D2,
        false,
    )
}

pub(crate) fn depth_2d(binding: u32, multisampled: bool) -> wgpu::BindGroupLayoutEntry {
    texture(
        binding,
        wgpu::TextureSampleType::Depth,
        wgpu::TextureViewDimension::D2,
        multisampled,
    )
}

pub(crate) fn sampler(binding: u32, ty: wgpu::SamplerBindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(ty),
        count: None,
    }
}

pub(crate) fn filtering_sampler(binding: u32) -> wgpu::BindGroupLayoutEntry {
    sampler(binding, wgpu::SamplerBindingType::Filtering)
}

pub(crate) fn buffer(
    binding: u32,
    visibility: wgpu::ShaderStages,
    ty: wgpu::BufferBindingType,
    has_dynamic_offset: bool,
    min_binding_size: Option<wgpu::BufferSize>,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset,
            min_binding_size,
        },
        count: None,
    }
}

pub(crate) fn uniform(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    buffer(
        binding,
        visibility,
        wgpu::BufferBindingType::Uniform,
        false,
        None,
    )
}

pub(crate) fn uniform_sized(
    binding: u32,
    visibility: wgpu::ShaderStages,
    dynamic: bool,
    size: u64,
) -> wgpu::BindGroupLayoutEntry {
    buffer(
        binding,
        visibility,
        wgpu::BufferBindingType::Uniform,
        dynamic,
        wgpu::BufferSize::new(size),
    )
}

pub(crate) fn storage_ro(
    binding: u32,
    visibility: wgpu::ShaderStages,
) -> wgpu::BindGroupLayoutEntry {
    buffer(
        binding,
        visibility,
        wgpu::BufferBindingType::Storage { read_only: true },
        false,
        None,
    )
}

/// The entries of a bind group whose `resources` sit at bindings 0, 1, 2
/// and on.
pub(crate) fn entries<const N: usize>(
    resources: [wgpu::BindingResource<'_>; N],
) -> [wgpu::BindGroupEntry<'_>; N] {
    std::array::from_fn(|i| wgpu::BindGroupEntry {
        binding: i as u32,
        resource: resources[i].clone(),
    })
}

/// `DeviceExt::create_buffer_init` panics when the buffer does not fit or the
/// device is lost; here the device's handler gets the error (`gpu_fault`).
/// The contents are whole 4-byte words.
pub(crate) fn buffer_init(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    desc: &wgpu::util::BufferInitDescriptor<'_>,
) -> wgpu::Buffer {
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: desc.label,
        size: desc.contents.len() as u64,
        usage: desc.usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&buf, 0, desc.contents);
    buf
}

pub(crate) fn uniform_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// What a pass draws into and a later one samples.
pub(crate) const TARGET: wgpu::TextureUsages =
    wgpu::TextureUsages::RENDER_ATTACHMENT.union(wgpu::TextureUsages::TEXTURE_BINDING);

/// A 2D texture of one level and one sample, at least a texel a side.
pub(crate) fn plain_texture(
    device: &wgpu::Device,
    label: Option<&str>,
    (width, height): (u32, u32),
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label,
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

/// A linear, clamp-to-edge sampler with one mip level: what the passes
/// sample their own targets with.
pub(crate) fn linear_clamp_sampler(device: &wgpu::Device, label: Option<&str>) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    })
}

/// `write` and `compare` on `format`, no stencil, no bias.
pub(crate) fn depth_state(
    format: wgpu::TextureFormat,
    write: bool,
    compare: wgpu::CompareFunction,
) -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format,
        depth_write_enabled: Some(write),
        depth_compare: Some(compare),
        stencil: Default::default(),
        bias: Default::default(),
    }
}

/// A pipeline of triangles drawn from both sides. `vs` and `fs` come from one
/// module.
pub(crate) struct Pipeline<'a> {
    pub label: Option<&'a str>,
    pub layout: Option<&'a wgpu::PipelineLayout>,
    pub module: &'a wgpu::ShaderModule,
    pub vs: &'a str,
    /// None: the vertex stage makes its own triangle (a full-screen pass, a
    /// blit, a depth clear).
    pub vertex: Option<wgpu::VertexBufferLayout<'a>>,
    /// None: no fragment stage.
    pub fs: Option<&'a str>,
    /// The one colour target; None: no colour attachment.
    pub target: Option<wgpu::ColorTargetState>,
    /// The fragment stage's override constants.
    pub constants: &'a [(&'a str, f64)],
    pub depth: Option<wgpu::DepthStencilState>,
    pub samples: u32,
}

impl<'a> Pipeline<'a> {
    /// `fs` into `target`, no vertex buffer, no depth, one sample, no constants.
    pub(crate) fn new(
        label: Option<&'a str>,
        layout: Option<&'a wgpu::PipelineLayout>,
        module: &'a wgpu::ShaderModule,
        vs: &'a str,
        fs: &'a str,
        target: wgpu::ColorTargetState,
    ) -> Self {
        Pipeline {
            label,
            layout,
            module,
            vs,
            vertex: None,
            fs: Some(fs),
            target: Some(target),
            constants: &[],
            depth: None,
            samples: 1,
        }
    }

    /// A depth-only pass: `fs` (None: no fragment stage) writes `depth`
    /// and no colour.
    pub(crate) fn depth(
        label: Option<&'a str>,
        layout: Option<&'a wgpu::PipelineLayout>,
        module: &'a wgpu::ShaderModule,
        vs: &'a str,
        fs: Option<&'a str>,
        depth: wgpu::DepthStencilState,
    ) -> Self {
        Pipeline {
            label,
            layout,
            module,
            vs,
            vertex: None,
            fs,
            target: None,
            constants: &[],
            depth: Some(depth),
            samples: 1,
        }
    }

    pub(crate) fn build(self, device: &wgpu::Device) -> wgpu::RenderPipeline {
        let vertex = [self.vertex];
        let one = [self.target];
        let targets: &[Option<wgpu::ColorTargetState>] = if one[0].is_some() { &one } else { &[] };
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: self.label,
            layout: self.layout,
            vertex: wgpu::VertexState {
                module: self.module,
                entry_point: Some(self.vs),
                compilation_options: Default::default(),
                buffers: if vertex[0].is_some() { &vertex } else { &[] },
            },
            fragment: self.fs.map(|fs| wgpu::FragmentState {
                module: self.module,
                entry_point: Some(fs),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: self.constants,
                    ..Default::default()
                },
                targets,
            }),
            primitive: Default::default(),
            depth_stencil: self.depth,
            multisample: wgpu::MultisampleState {
                count: self.samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        })
    }
}

/// A depth-only pipeline over the bind group `groups`, for a shadow map's
/// casters; `fs` as [`Pipeline::depth`]'s.
pub(crate) fn caster_pipeline(
    device: &wgpu::Device,
    label: &str,
    groups: &[Option<&wgpu::BindGroupLayout>],
    module: &wgpu::ShaderModule,
    (vs, vertex): (&str, wgpu::VertexBufferLayout<'_>),
    fs: Option<&str>,
    depth: wgpu::DepthStencilState,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: groups,
        immediate_size: 0,
    });
    Pipeline {
        vertex: Some(vertex),
        ..Pipeline::depth(Some(label), Some(&layout), module, vs, fs, depth)
    }
    .build(device)
}

/// A render pass into the depth `view` alone, stored.
pub(crate) fn depth_pass<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    label: Option<&str>,
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<f32>,
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
) -> wgpu::RenderPass<'e> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label,
        color_attachments: &[],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view,
            depth_ops: Some(wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

/// A render pass into `view` alone: no resolve target, no depth, stored.
pub(crate) fn color_pass<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    label: Option<&str>,
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
) -> wgpu::RenderPass<'e> {
    color_pass_timed(encoder, label, view, load, None)
}

pub(crate) fn color_pass_timed<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    label: Option<&str>,
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
) -> wgpu::RenderPass<'e> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label,
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

// The world vertex layout below is BSP DrawVert's, field for field.
const _: () = {
    use std::mem::offset_of;
    use vcod_common::bsp::DrawVert;
    let a = WORLD_VERTEX_ATTRS;
    assert!(std::mem::size_of::<DrawVert>() == 44);
    assert!(a[0].offset == offset_of!(DrawVert, pos) as u64);
    assert!(a[1].offset == offset_of!(DrawVert, uv) as u64);
    assert!(a[2].offset == offset_of!(DrawVert, lm_uv) as u64);
    assert!(a[3].offset == offset_of!(DrawVert, normal) as u64);
    assert!(a[4].offset == offset_of!(DrawVert, color) as u64);
};

/// DrawVert's fields at shader locations 0..=4: position, uv, lightmap uv,
/// normal, colour.
pub(crate) const WORLD_VERTEX_ATTRS: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
    0 => Float32x3, // pos
    1 => Float32x2, // uv
    2 => Float32x2, // lm_uv
    3 => Float32x3, // normal
    4 => Unorm8x4,  // color
];

/// The 44-byte world vertex stream, reading `attributes` of it (all of
/// [`WORLD_VERTEX_ATTRS`] or a subset).
pub(crate) const fn world_vertex_layout(
    attributes: &[wgpu::VertexAttribute],
) -> wgpu::VertexBufferLayout<'_> {
    wgpu::VertexBufferLayout {
        array_stride: 44,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes,
    }
}

/// The world's 24-byte tangent stream at shader locations 5 and 6:
/// tangent, binormal.
pub(crate) const TANGENT_ATTRS: [wgpu::VertexAttribute; 2] = wgpu::vertex_attr_array![
    5 => Float32x3, // tangent
    6 => Float32x3, // binormal
];

pub(crate) const fn tangent_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: 24,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &TANGENT_ATTRS,
    }
}

const FREE: u8 = 0;
const COPIED: u8 = 1;
const MAPPED: u8 = 2;
const MAPPING: u8 = 3;

/// A mappable copy of query results, read back a few frames late without
/// stalling: the copy is encoded into `buf`, mapped after the submit and
/// taken once the map lands.
pub(crate) struct Readback {
    pub(crate) buf: wgpu::Buffer,
    /// [`FREE`], [`COPIED`], [`MAPPING`] or [`MAPPED`]; the map callback
    /// writes it from wgpu's thread.
    state: std::sync::Arc<std::sync::atomic::AtomicU8>,
}

impl Readback {
    pub(crate) fn new(device: &wgpu::Device, label: &str, size: u64) -> Self {
        Readback {
            buf: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            state: Default::default(),
        }
    }

    fn state(&self) -> u8 {
        self.state.load(std::sync::atomic::Ordering::Acquire)
    }

    fn set(&self, s: u8) {
        self.state.store(s, std::sync::atomic::Ordering::Release);
    }

    /// Neither copied into, nor mapped, nor waiting on a map.
    pub(crate) fn is_free(&self) -> bool {
        self.state() == FREE
    }

    pub(crate) fn is_copied(&self) -> bool {
        self.state() == COPIED
    }

    pub(crate) fn copied(&self) {
        self.set(COPIED);
    }

    /// Frees a buffer marked copied that holds nothing to read.
    pub(crate) fn release(&self) {
        self.set(FREE);
    }

    /// After the submit; the buffer is free again if the map fails.
    pub(crate) fn map(&self) {
        self.set(MAPPING);
        let state = self.state.clone();
        self.buf.map_async(wgpu::MapMode::Read, .., move |r| {
            let s = if r.is_ok() { MAPPED } else { FREE };
            state.store(s, std::sync::atomic::Ordering::Release);
        });
    }

    /// Once mapped: hands `read` the bytes (`None` when the range cannot be
    /// read), then unmaps and frees the buffer. `None` before the map lands.
    pub(crate) fn take<R>(&self, read: impl FnOnce(Option<&[u8]>) -> R) -> Option<R> {
        if self.state() != MAPPED {
            return None;
        }
        let out = match self.buf.get_mapped_range(..) {
            Ok(view) => read(Some(&view[..])),
            Err(_) => read(None),
        };
        self.buf.unmap();
        self.set(FREE);
        Some(out)
    }

    /// The after-submit step of a reader that maps as late as it reads:
    /// maps a copied buffer, or takes a mapped one.
    pub(crate) fn collect<R>(&self, read: impl FnOnce(Option<&[u8]>) -> R) -> Option<R> {
        if self.is_copied() {
            self.map();
            return None;
        }
        self.take(read)
    }
}

/// A query set whose results a [`Readback`] brings back.
pub(crate) struct Queries {
    pub(crate) set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    pub(crate) read: Readback,
}

impl Queries {
    pub(crate) fn new(device: &wgpu::Device, label: &str, ty: wgpu::QueryType, count: u32) -> Self {
        let size = u64::from(count) * 8;
        Queries {
            set: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some(label),
                ty,
                count,
            }),
            resolve: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(&format!("{label} resolve")),
                size,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            read: Readback::new(device, &format!("{label} read"), size),
        }
    }

    /// The first `n` queries' results into the readback; after them, before the submit.
    pub(crate) fn resolve(&self, encoder: &mut wgpu::CommandEncoder, n: u32) {
        if n > 0 {
            encoder.resolve_query_set(&self.set, 0..n, &self.resolve, 0);
            encoder.copy_buffer_to_buffer(&self.resolve, 0, &self.read.buf, 0, u64::from(n) * 8);
        }
        self.read.copied();
    }

    /// After the submit: maps the copy, and once it landed gives the first `n` results and frees
    /// the set.
    pub(crate) fn collect(&self, n: usize) -> Option<Vec<u64>> {
        if n == 0 && self.read.is_copied() {
            self.read.release();
        }
        let first = |view: &[u8]| bytemuck::pod_collect_to_vec::<u8, u64>(&view[..n * 8]);
        self.read.collect(|view| view.map(first)).flatten()
    }
}

/// [`Queries`] taken in turn by the frames, so that none waits on the GPU. Query `i` of a frame is
/// its `i`th kind.
pub(crate) struct QueryRing<K> {
    sets: Vec<(Queries, u64, Vec<K>)>,
    next: usize,
    slot: Option<usize>,
}

impl<K> QueryRing<K> {
    pub(crate) fn new(device: &wgpu::Device, label: &str, ty: wgpu::QueryType, count: u32) -> Self {
        let set = |_| (Queries::new(device, label, ty, count), 0, Vec::new());
        QueryRing {
            sets: (0..4).map(set).collect(),
            next: 0,
            slot: None,
        }
    }

    /// Takes the next set for `frame`'s queries once its last results were read.
    pub(crate) fn begin(&mut self, frame: u64) {
        let (q, of, kinds) = &mut self.sets[self.next];
        self.slot = q.read.is_free().then(|| {
            *of = frame;
            kinds.clear();
            self.next
        });
    }

    /// The frame's set and how many queries it holds; `None` for a frame that got none.
    pub(crate) fn open(&self) -> Option<(&wgpu::QuerySet, u32)> {
        let (q, _, kinds) = &self.sets[self.slot?];
        Some((&q.set, kinds.len() as u32))
    }

    /// The set and index the frame's next query, a `kind`, goes to.
    pub(crate) fn push(&mut self, kind: K) -> Option<(&wgpu::QuerySet, u32)> {
        let (q, _, kinds) = &mut self.sets[self.slot?];
        kinds.push(kind);
        Some((&q.set, kinds.len() as u32 - 1))
    }

    /// After the frame's last query, before the submit.
    pub(crate) fn resolve(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let Some(i) = self.slot.take() else { return };
        let (q, _, kinds) = &self.sets[i];
        q.resolve(encoder, kinds.len() as u32);
        self.next = (i + 1) % self.sets.len();
    }

    /// After the submit: `each` gets the frames that landed, with their kinds and results.
    pub(crate) fn collect(&self, mut each: impl FnMut(u64, &[K], Vec<u64>)) {
        for (q, frame, kinds) in &self.sets {
            if let Some(results) = q.collect(kinds.len()) {
                each(*frame, kinds, results);
            }
        }
    }
}
