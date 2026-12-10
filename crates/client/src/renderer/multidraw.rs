//! Multi-draw runs: draws on one pipeline and geometry become one
//! `multi_draw_indexed_indirect` over a per-frame args buffer.

/// One indexed draw's arguments, 20 bytes, as the indirect buffer holds them.
pub type Args = wgpu::util::DrawIndexedIndirectArgs;

/// Bytes of one [`Args`] in the buffer.
const ARGS_BYTES: u64 = size_of::<Args>() as u64;

/// The frame's indirect args. Callers [`Self::reserve`] before encoding;
/// a [`Self::push`] past the reserve skips its draw.
#[cfg_attr(not(test), expect(dead_code, reason = "no draw site uses it yet"))]
pub struct FrameDraws {
    buf: wgpu::Buffer,
    args: Vec<Args>,
    /// Args the buffer holds.
    cap: u32,
    skipped: u32,
}

#[cfg_attr(not(test), expect(dead_code, reason = "no draw site uses it yet"))]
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

/// Which vertex and index buffers a run draws from; the caller binds them,
/// the encoder only breaks the run when they change.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(not(test), expect(dead_code, reason = "no draw site uses it yet"))]
pub enum Geometry {
    World,
    Pool,
}

/// What a run shares: draws with an equal key go in one multi-draw.
#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(not(test), expect(dead_code, reason = "no draw site uses it yet"))]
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

#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[expect(dead_code, reason = "no draw site uses it yet")]
pub enum TraceOp {
    Multi { first: u32, count: u32 },
    Direct,
}

/// Turns a pass's draws into runs. [`Self::draw`] sets the pipeline on a key
/// change and extends the open run; [`Self::flush`] issues it. A caller
/// that draws directly, ends the pass or stamps the profiler calls
/// [`Self::break_run`] first.
#[derive(Default)]
#[expect(dead_code, reason = "no draw site uses it yet")]
pub struct RunEncoder {
    /// The open run: its key, first arg and arg count.
    open: Option<(RunKey, u32, u32)>,
    /// `multi_draw_indexed_indirect` calls issued, for [`PassCensus`].
    pub multidraws: u32,
    #[cfg(test)]
    pub trace: Vec<TraceOp>,
}

#[expect(dead_code, reason = "no draw site uses it yet")]
impl RunEncoder {
    /// Draws `a` under `key`. A key change, or an arg not next to the run's
    /// last, flushes the open run first; a push past the reserve skips.
    pub fn draw(
        &mut self,
        pass: &mut wgpu::RenderPass,
        draws: &mut FrameDraws,
        key: &RunKey,
        a: Args,
    ) {
        let Some(i) = draws.push(a) else { return };
        if let Some((k, first, count)) = &mut self.open
            && k == key
            && *first + *count == i
        {
            *count += 1;
            return;
        }
        self.flush(pass, draws);
        pass.set_pipeline(&key.pipeline);
        self.open = Some((key.clone(), i, 1));
    }

    /// Issues the open run as one multi-draw and closes it.
    pub fn flush(&mut self, pass: &mut wgpu::RenderPass, draws: &FrameDraws) {
        if let Some((_, first, count)) = self.open.take()
            && count > 0
        {
            pass.multi_draw_indexed_indirect(draws.buffer(), u64::from(first) * ARGS_BYTES, count);
            self.multidraws += 1;
            #[cfg(test)]
            self.trace.push(TraceOp::Multi { first, count });
        }
    }

    /// Flushes before a direct draw, a pass end or a profiler stamp. The
    /// pipeline is unknown after them, so the next draw sets it.
    pub fn break_run(&mut self, pass: &mut wgpu::RenderPass, draws: &FrameDraws) {
        self.flush(pass, draws);
        #[cfg(test)]
        self.trace.push(TraceOp::Direct);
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
}
