//! Multi-draw runs: draws on one pipeline and geometry become one
//! `multi_draw_indexed_indirect` over a per-frame args buffer.

/// One indexed draw's arguments, 20 bytes, as the indirect buffer holds them.
pub type Args = wgpu::util::DrawIndexedIndirectArgs;

/// Bytes of one [`Args`] in the buffer.
const ARGS_BYTES: u64 = size_of::<Args>() as u64;

/// The frame's indirect args. Callers [`Self::reserve`] before encoding;
/// a [`Self::push`] past the reserve skips its draw.
pub struct FrameDraws {
    buf: wgpu::Buffer,
    args: Vec<Args>,
    /// Args the buffer holds.
    cap: u32,
    skipped: u32,
}

impl FrameDraws {
    /// Room for `cap` args (at least one: a buffer needs bytes).
    pub fn new(device: &wgpu::Device, cap: u32) -> Self {
        let cap = cap.max(1);
        FrameDraws {
            buf: make_buf(device, cap),
            args: Vec::new(),
            cap,
            skipped: 0,
        }
    }

    /// Starts a frame: drops last frame's args and skip count.
    pub fn begin(&mut self) {
        self.args.clear();
        self.skipped = 0;
    }

    /// Grows the buffer to hold `n` args. Call before encoding only: the
    /// new buffer is empty until [`Self::flush`]. Returns whether it grew.
    pub fn reserve(&mut self, device: &wgpu::Device, n: u32) -> bool {
        if n <= self.cap {
            return false;
        }
        self.cap = n.max(self.cap.saturating_mul(2));
        self.buf = make_buf(device, self.cap);
        true
    }

    /// Appends `a` and returns its index, or `None` past the reserve (the
    /// caller skips the draw).
    pub fn push(&mut self, a: Args) -> Option<u32> {
        if self.args.len() as u32 >= self.cap {
            self.skipped += 1;
            static WARNED: std::sync::Once = std::sync::Once::new();
            WARNED.call_once(|| {
                log::warn!("indirect draw args past the frame's reserve; draws skipped")
            });
            return None;
        }
        self.args.push(a);
        Some(self.args.len() as u32 - 1)
    }

    /// Draws skipped since [`Self::begin`].
    #[cfg_attr(not(test), expect(dead_code, reason = "the tests read it"))]
    pub fn skipped(&self) -> u32 {
        self.skipped
    }

    /// Writes the args in one `write_buffer`; an empty frame writes
    /// nothing. Reports the skipped draws to the profiler.
    pub fn flush(&self, queue: &wgpu::Queue) {
        crate::frame_prof::count(
            crate::frame_prof::Count::SkippedDraws,
            self.skipped as usize,
        );
        if self.args.is_empty() {
            return;
        }
        let bytes: Vec<u8> = self
            .args
            .iter()
            .flat_map(|a| a.as_bytes().iter().copied())
            .collect();
        queue.write_buffer(&self.buf, 0, &bytes);
    }

    pub fn buffer(&self) -> &wgpu::Buffer {
        &self.buf
    }
}

fn make_buf(device: &wgpu::Device, cap: u32) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("frame indirect args"),
        size: u64::from(cap) * ARGS_BYTES,
        usage: wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Which vertex and index buffers a run draws from; [`RunEncoder`] binds
/// them from [`GeometryBufs`] when a run opens on a geometry it has not bound.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Geometry {
    World,
    Pool,
}

/// One geometry's vertex buffer (slot 0), index buffer and index format.
#[derive(Clone, Copy)]
pub struct GeomBuf<'a> {
    pub vertices: &'a wgpu::Buffer,
    pub indices: &'a wgpu::Buffer,
    pub format: wgpu::IndexFormat,
}

/// The buffers of each [`Geometry`] a pass section draws from, borrowed per
/// [`RunEncoder::draw`] call so the encoder holds no lifetime and a section
/// that switches worlds passes the new ones. A geometry's buffers stay the
/// same between [`RunEncoder::break_run`]s.
#[derive(Clone, Copy, Default)]
pub struct GeometryBufs<'a> {
    pub world: Option<GeomBuf<'a>>,
    pub pool: Option<GeomBuf<'a>>,
}

/// What a run shares: draws with an equal key go in one multi-draw.
#[derive(Clone, PartialEq, Eq)]
pub struct RunKey {
    pub pipeline: wgpu::RenderPipeline,
    pub geometry: Geometry,
}

/// The split [`RunEncoder`] follows: one `(first key, args range)` per run
/// of equal consecutive keys, key `i` owning args `i`.
#[cfg_attr(not(test), expect(dead_code, reason = "no draw site uses it yet"))]
pub fn runs(keys: &[RunKey]) -> Vec<(usize, std::ops::Range<u32>)> {
    let mut out: Vec<(usize, std::ops::Range<u32>)> = Vec::new();
    for (i, k) in keys.iter().enumerate() {
        match out.last_mut() {
            Some((first, r)) if keys[*first] == *k => r.end = i as u32 + 1,
            _ => out.push((i, i as u32..i as u32 + 1)),
        }
    }
    out
}

/// Which [`PassCensus`] draw count a run's draw adds to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DrawKind {
    World,
    Ents,
    PrepassWorld,
    PrepassEnts,
    /// A shadow caster's: the census counts the prepass and the main pass
    /// alone, so it adds none.
    Caster,
}

/// What [`RunEncoder::trace`] records, in pass order.
#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TraceOp {
    Multi {
        first: u32,
        count: u32,
    },
    /// A [`RunEncoder::break_run`].
    Direct,
    /// A geometry's buffers bound.
    Bind(Geometry),
    /// A world batch's dlight draws (`Renderer::emit_batch_dlights`).
    Dlights {
        batch: u32,
        draws: u32,
    },
}

/// Turns a pass's draws into runs (the split of [`runs`], for draws pushed
/// back to back). A run that opens sets the pipeline and, when the geometry
/// differs from the last bound, binds its buffers; direct draws bind theirs
/// through [`Self::bind`]. [`Self::flush`] issues the open run. A caller that
/// draws directly (it may rebind buffers), ends the pass or stamps the
/// profiler calls [`Self::break_run`] first.
#[derive(Default)]
pub struct RunEncoder {
    /// The open run: its key, first arg and arg count.
    open: Option<(RunKey, u32, u32)>,
    /// The geometry whose buffers the pass has bound.
    bound: Option<Geometry>,
    /// What the runs issued: one multi-draw per flush, a pipeline per run
    /// opened, a draw of its [`DrawKind`] per [`Args`]. The caller adds it
    /// to the frame's at the pass end.
    pub census: PassCensus,
    #[cfg(test)]
    pub trace: Vec<TraceOp>,
}

impl RunEncoder {
    /// Draws `a` under `key`, counted as `kind`. A key change, or an arg
    /// not next to the run's last, flushes the open run first (under the
    /// old geometry), then sets the pipeline and binds the new geometry. A
    /// push past the reserve, or a geometry `geo` lacks, skips the draw.
    pub fn draw(
        &mut self,
        pass: &mut wgpu::RenderPass,
        draws: &mut FrameDraws,
        geo: &GeometryBufs,
        (key, kind): (&RunKey, DrawKind),
        a: Args,
    ) {
        let buf = match key.geometry {
            Geometry::World => geo.world,
            Geometry::Pool => geo.pool,
        };
        let Some(buf) = buf else {
            debug_assert!(false, "no buffers for {:?}", key.geometry);
            return;
        };
        let Some(i) = draws.push(a) else { return };
        let c = &mut self.census;
        match kind {
            DrawKind::World => c.world += 1,
            DrawKind::Ents => c.ents += 1,
            DrawKind::PrepassWorld => c.prepass_world += 1,
            DrawKind::PrepassEnts => c.prepass_ents += 1,
            DrawKind::Caster => {}
        }
        if let Some((k, first, count)) = &mut self.open
            && k == key
            && *first + *count == i
        {
            *count += 1;
            return;
        }
        self.flush(pass, draws);
        pass.set_pipeline(&key.pipeline);
        self.census.pipelines += 1;
        self.bind_buf(pass, key.geometry, buf);
        self.open = Some((key.clone(), i, 1));
    }

    /// Binds geometry `g`'s buffers unless they are bound, for direct
    /// draws on them. Call with no run open, or on the open run's geometry.
    pub fn bind(&mut self, pass: &mut wgpu::RenderPass, geo: &GeometryBufs, g: Geometry) {
        let buf = match g {
            Geometry::World => geo.world,
            Geometry::Pool => geo.pool,
        };
        match buf {
            Some(buf) => self.bind_buf(pass, g, buf),
            None => debug_assert!(false, "no buffers for {g:?}"),
        }
    }

    fn bind_buf(&mut self, pass: &mut wgpu::RenderPass, g: Geometry, buf: GeomBuf) {
        if self.bound == Some(g) {
            return;
        }
        pass.set_vertex_buffer(0, buf.vertices.slice(..));
        pass.set_index_buffer(buf.indices.slice(..), buf.format);
        self.bound = Some(g);
        #[cfg(test)]
        self.trace.push(TraceOp::Bind(g));
    }

    /// Issues the open run as one multi-draw and closes it.
    pub fn flush(&mut self, pass: &mut wgpu::RenderPass, draws: &FrameDraws) {
        if let Some((_, first, count)) = self.open.take()
            && count > 0
        {
            pass.multi_draw_indexed_indirect(draws.buffer(), u64::from(first) * ARGS_BYTES, count);
            self.census.multidraws += 1;
            #[cfg(test)]
            self.trace.push(TraceOp::Multi { first, count });
        }
    }

    /// Traces a world batch's `draws` dlight draws; nothing outside tests.
    #[cfg_attr(
        not(test),
        expect(unused_variables, reason = "only the trace reads them")
    )]
    pub fn note_dlights(&mut self, batch: u32, draws: u32) {
        #[cfg(test)]
        self.trace.push(TraceOp::Dlights { batch, draws });
    }

    /// Flushes before a direct draw, a pass end or a profiler stamp. The
    /// pipeline and buffers are unknown after them, so the next draw sets
    /// both.
    pub fn break_run(&mut self, pass: &mut wgpu::RenderPass, draws: &FrameDraws) {
        self.flush(pass, draws);
        self.bound = None;
        #[cfg(test)]
        self.trace.push(TraceOp::Direct);
    }
}

/// What a shadow caster pass draws through: the tables group (its images,
/// records and instances), and the frame's entity records and indirect
/// args, both reserved before encoding (`Renderer::reserve_ent_records`,
/// `reserve_frame_draws`).
pub struct CastFrame<'a> {
    pub tables: &'a wgpu::BindGroup,
    pub records: &'a std::cell::RefCell<super::tables::Table<super::tables::EntRecord>>,
    pub draws: &'a std::cell::RefCell<FrameDraws>,
}

impl CastFrame<'_> {
    /// Draws `indices` over `base_vertex` once per record of `recs`, under
    /// `key`: the records go into the frame's table, the first of them the
    /// draw's first instance. Past either reserve the draw is skipped.
    pub fn draw_records(
        &self,
        pass: &mut wgpu::RenderPass,
        (enc, geo): (&mut RunEncoder, &GeometryBufs),
        key: &RunKey,
        (indices, base_vertex): (std::ops::Range<u32>, i32),
        recs: impl ExactSizeIterator<Item = super::tables::EntRecord>,
    ) {
        use super::dynamic::RecordSink;
        let instance_count = recs.len() as u32;
        let Some(first_instance) = self.records.borrow_mut().push_records(recs) else {
            return;
        };
        let a = Args {
            index_count: indices.end - indices.start,
            instance_count,
            first_index: indices.start,
            base_vertex,
            first_instance,
        };
        self.draw(pass, (enc, geo), key, a);
    }

    /// Draws `a` under `key` as a caster draw.
    pub fn draw(
        &self,
        pass: &mut wgpu::RenderPass,
        (enc, geo): (&mut RunEncoder, &GeometryBufs),
        key: &RunKey,
        a: Args,
    ) {
        enc.draw(
            pass,
            &mut self.draws.borrow_mut(),
            geo,
            (key, DrawKind::Caster),
            a,
        );
    }

    /// Issues `enc`'s open run: before a state change the run can't span,
    /// or the pass end.
    pub fn flush(&self, pass: &mut wgpu::RenderPass, enc: &mut RunEncoder) {
        enc.flush(pass, &self.draws.borrow());
    }
}

/// A frame's draw calls by kind and its pipeline and bind group sets, in
/// the depth prepass and the main scene pass (cod4-client-perf.md 21).
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct PassCensus {
    pub sky: u32,
    pub world: u32,
    pub ents: u32,
    pub gun: u32,
    pub marks: u32,
    pub fx: u32,
    pub dlights: u32,
    pub prepass_world: u32,
    pub prepass_ents: u32,
    pub pipelines: u32,
    pub bind_groups: u32,
    /// `multi_draw_indexed_indirect` calls; their draws are in the kind counts.
    pub multidraws: u32,
}

impl std::ops::AddAssign for PassCensus {
    fn add_assign(&mut self, o: Self) {
        self.sky += o.sky;
        self.world += o.world;
        self.ents += o.ents;
        self.gun += o.gun;
        self.marks += o.marks;
        self.fx += o.fx;
        self.dlights += o.dlights;
        self.prepass_world += o.prepass_world;
        self.prepass_ents += o.prepass_ents;
        self.pipelines += o.pipelines;
        self.bind_groups += o.bind_groups;
        self.multidraws += o.multidraws;
    }
}

/// Adds to a frame's [`PassCensus`].
pub(crate) fn tally(c: &std::cell::Cell<PassCensus>, f: impl FnOnce(&mut PassCensus)) {
    let mut v = c.get();
    f(&mut v);
    c.set(v);
}

impl PassCensus {
    pub fn draws(&self) -> u32 {
        self.sky
            + self.world
            + self.ents
            + self.gun
            + self.marks
            + self.fx
            + self.dlights
            + self.prepass_world
            + self.prepass_ents
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::headless::{Need, test_device};

    fn pipeline(device: &wgpu::Device) -> wgpu::RenderPipeline {
        let m = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(
                "@vertex fn vs() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }".into(),
            ),
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: wgpu::VertexState {
                module: &m,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: None,
            multiview_mask: None,
            cache: None,
        })
    }

    fn key(p: &wgpu::RenderPipeline, geometry: Geometry) -> RunKey {
        RunKey {
            pipeline: p.clone(),
            geometry,
        }
    }

    #[test]
    fn runs_split_on_pipeline_change() {
        let Some((device, _)) = test_device(Need::Any) else {
            return;
        };
        let (a, b) = (pipeline(&device), pipeline(&device));
        let k = |p, g| key(p, g);
        let keys = [
            k(&a, Geometry::World),
            k(&a, Geometry::World),
            k(&b, Geometry::World),
            k(&b, Geometry::World),
            k(&b, Geometry::World),
            k(&a, Geometry::World),
        ];
        let got: Vec<_> = runs(&keys).into_iter().map(|(_, r)| r).collect();
        assert_eq!(got, [0..2, 2..5, 5..6]);
    }

    #[test]
    fn runs_split_on_geometry_change() {
        let Some((device, _)) = test_device(Need::Any) else {
            return;
        };
        let a = pipeline(&device);
        let keys = [key(&a, Geometry::World), key(&a, Geometry::Pool)];
        assert_eq!(runs(&keys), [(0, 0..1), (1, 1..2)]);
    }

    #[test]
    fn runs_of_nothing_is_empty() {
        assert!(runs(&[]).is_empty());
    }

    #[test]
    fn push_past_reserve_skips() {
        let Some((device, _)) = test_device(Need::Any) else {
            return;
        };
        let mut d = FrameDraws::new(&device, 2);
        let a = Args::default();
        assert_eq!(d.push(a), Some(0));
        assert_eq!(d.push(a), Some(1));
        assert_eq!(d.push(a), None);
        assert_eq!(d.skipped(), 1);
        d.begin();
        assert_eq!(d.skipped(), 0);
        assert_eq!(d.push(a), Some(0));
        assert!(d.reserve(&device, 5));
        assert!(!d.reserve(&device, 5));
        for i in 1..5 {
            assert_eq!(d.push(a), Some(i));
        }
    }

    #[test]
    fn flush_skips_an_empty_frame() {
        let Some((device, queue)) = test_device(Need::Any) else {
            return;
        };
        let mut d = FrameDraws::new(&device, 4);
        d.begin();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        d.flush(&queue);
        queue.submit([]);
        assert!(pollster::block_on(scope.pop()).is_none());
    }

    /// A real pass over two geometries (u16 and u32 indices) and two
    /// pipelines: the trace follows the split, a geometry binds when a run
    /// opens on it and again after a break, a push past the reserve skips,
    /// a direct draw sits between runs, and no validation error.
    #[test]
    fn encoder_follows_the_split_in_a_real_pass() {
        use wgpu::util::DeviceExt;
        let Some((device, queue)) = test_device(Need::Any) else {
            return;
        };
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let (a, b) = (pipeline(&device), pipeline(&device));
        let verts = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: &[0u8; 24],
            usage: wgpu::BufferUsages::VERTEX,
        });
        let idx16 = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: &[0u8; 6],
            usage: wgpu::BufferUsages::INDEX,
        });
        let idx32 = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: &[0u8; 12],
            usage: wgpu::BufferUsages::INDEX,
        });
        let geo = GeometryBufs {
            world: Some(GeomBuf {
                vertices: &verts,
                indices: &idx32,
                format: wgpu::IndexFormat::Uint32,
            }),
            pool: Some(GeomBuf {
                vertices: &verts,
                indices: &idx16,
                format: wgpu::IndexFormat::Uint16,
            }),
        };
        let depth = device
            .create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: 4,
                    height: 4,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Depth32Float,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&Default::default());
        let args = Args {
            index_count: 3,
            instance_count: 1,
            first_index: 0,
            base_vertex: 0,
            first_instance: 0,
        };
        let mut draws = FrameDraws::new(&device, 6);
        draws.begin();
        let mut enc = RunEncoder::default();
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            let (aw, bw) = (key(&a, Geometry::World), key(&b, Geometry::World));
            let bp = key(&b, Geometry::Pool);
            enc.draw(&mut pass, &mut draws, &geo, (&aw, DrawKind::World), args);
            enc.draw(&mut pass, &mut draws, &geo, (&aw, DrawKind::World), args);
            enc.draw(&mut pass, &mut draws, &geo, (&bw, DrawKind::World), args); // pipeline change
            enc.draw(&mut pass, &mut draws, &geo, (&bp, DrawKind::World), args); // geometry change
            enc.break_run(&mut pass, &draws);
            pass.set_pipeline(&a.clone());
            pass.draw(0..3, 0..1); // a direct draw
            enc.draw(&mut pass, &mut draws, &geo, (&aw, DrawKind::World), args);
            enc.draw(&mut pass, &mut draws, &geo, (&aw, DrawKind::World), args);
            enc.draw(&mut pass, &mut draws, &geo, (&aw, DrawKind::World), args); // past the reserve
            enc.break_run(&mut pass, &draws); // the pass end
        }
        draws.flush(&queue);
        queue.submit([encoder.finish()]);
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        assert!(pollster::block_on(scope.pop()).is_none());
        use TraceOp::*;
        assert_eq!(
            enc.trace,
            [
                Bind(Geometry::World),
                Multi { first: 0, count: 2 },
                Multi { first: 2, count: 1 },
                Bind(Geometry::Pool),
                Multi { first: 3, count: 1 },
                Direct,
                Bind(Geometry::World),
                Multi { first: 4, count: 2 },
                Direct,
            ]
        );
        assert_eq!(draws.skipped(), 1);
        assert_eq!(enc.census.multidraws, 4);
        assert_eq!(enc.census.world, 6, "one draw per arg pushed");
        assert_eq!(enc.census.pipelines, 4, "one pipeline per run opened");
    }
}
