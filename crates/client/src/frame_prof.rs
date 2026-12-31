//! `VCOD_FRAME_PROFILE=<path>`: CPU ms per frame by stage and GPU ms per pass group, for
//! `tools/cod4_perf.py`. Stages are exclusive spans. Off, every call is one atomic load.
//!
//! Lines: `f <frame> <wall ms> <stage ms...> <count...>`, and a few frames late `g <frame> <pass
//! ms...>`, `p <frame> <fragments...>` ([`FragStats`]) and `q <frame> <ms...>` ([`GpuGroups`]). `#
//! stages`, `# counts`, `# gpu`, `# frags` and `# groups` name the columns; `# epoch` is frame 0's
//! start in unix seconds.

use std::io::Write;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use crate::renderer::gpu_util::{Queries, QueryRing};

/// Writes the enum and, as `NAMES`, its variants' names in the same order.
macro_rules! named {
    ($(#[$m:meta])* pub enum $e:ident { $($(#[$vm:meta])* $v:ident = $n:literal,)+ }) => {
        $(#[$m])*
        pub enum $e {
            $($(#[$vm])* $v,)+
        }

        impl $e {
            pub const NAMES: &[&str] = &[$($n),+];
        }
    };
}
pub(crate) use named;

named! {
    /// Where a frame's CPU time goes, in file order.
    #[derive(Clone, Copy)]
    pub enum Stage {
        /// `pace_frame`'s sleep (`com_maxfps`).
        Pace = "pace",
        /// The session's step: packets, snapshots, prediction, menus.
        Net = "net",
        /// The snapshot scene: entities interpolated, events gathered.
        Scene = "scene",
        /// Player bodies posed and skinned.
        Bodies = "bodies",
        /// The other models and brush models placed.
        Pose = "pose",
        /// The view weapon.
        Vm = "vm",
        /// Events: sounds and effects started.
        Events = "events",
        /// The session's effects started: tags, ambience, entity and loop fx.
        Fx = "fx",
        /// The effect system stepped.
        FxStep = "fxstep",
        /// The sound system stepped.
        Sound = "sound",
        /// Effect quads, clouds, marks and lights built and handed over.
        FxDraw = "fxdraw",
        /// The game HUD's 2D draw list.
        Hud = "hud",
        /// Menus, console and the rest of the 2D.
        Ui = "ui",
        /// The renderer's visibility walk.
        Cull = "cull",
        /// The visible soups' indices gathered and ordered, dlights, uploads.
        Gather = "gather",
        /// Buffers, instances and uniforms written before encoding.
        Build = "build",
        /// The surface texture acquired (blocks on the swap chain).
        Acquire = "acquire",
        Encode = "encode",
        /// `CommandEncoder::finish`: wgpu 30 validates, tracks and records into the driver only
        /// here.
        Finish = "finish",
        /// Queue submit and present.
        Submit = "submit",
    }
}

named! {
    /// Per-frame counts, printed after the stages.
    #[derive(Clone, Copy)]
    pub enum Count {
        /// Draw calls in the world pass list.
        Draws = "draws",
        /// Dynamic model instances handed to the renderer.
        Models = "models",
        Particles = "particles",
        /// World triangles gathered by the cull.
        Tris = "tris",
        Soups = "soups",
        /// A run of one instance's surfaces on one skin counts once.
        EntDraws = "entdraws",
        /// Depth prepass draws (`r_vc_depthprepass`), world and entity.
        Prepass = "prepass",
        /// Casters into the atlas and receivers into the dynamic shadow.
        CookieDraws = "cookiedraws",
        /// 1 when entities stayed out of the CoD2 depth prepass because a feathered effect draws.
        Feathered = "feathered",
        /// Pipelines set in the depth prepass and the main scene pass.
        Pipelines = "pipelines",
        /// Bind groups set in the depth prepass and the main scene pass.
        BindGroups = "bindgroups",
        /// `multi_draw_indexed_indirect` calls in the depth prepass and the main scene pass.
        MultiDraws = "multidraws",
        /// In the depth prepass and the main scene pass, each draw of a multi-draw counted
        /// (cod4-client-perf.md 38).
        Calls = "calls",
        /// Draw calls in CoD4's sun and spot shadow passes.
        ShadowDraws = "shadowdraws",
        /// The HUD's draw calls (its texture runs).
        HudDraws = "huddraws",
        /// In the depth prepass and the main scene pass, without the viewmodel's.
        EntCalls = "entcalls",
        /// Draws skipped because the frame's indirect args or entity records
        /// were past their reserve.
        SkippedDraws = "skippeddraws",
        /// Microseconds from the mouse's read to the present's return, 0 when nothing was
        /// presented.
        InputUs = "inputus",
    }
}

/// The GPU pass groups the renderer stamps, in file order: the main pass up to the split, the
/// split's work (shadow mask, SSAO, copies), the main pass after it, then the post passes and the
/// HUD.
pub const GPU_NAMES: [&str; 8] = [
    "vcshadow",
    "cookies",
    "sunshadow",
    "opaque",
    "split",
    "blend",
    "post",
    "gamma",
];

static ON: AtomicBool = AtomicBool::new(false);
static STATE: Mutex<Option<State>> = Mutex::new(None);

struct State {
    out: std::io::BufWriter<std::fs::File>,
    frame: u64,
    begun: Instant,
    ms: [f64; Stage::NAMES.len()],
    counts: [u64; Count::NAMES.len()],
    input_read: Instant,
    /// The open spans, innermost last, and the one being charged.
    open: Vec<usize>,
    running: Option<(usize, Instant)>,
}

/// Opens `VCOD_FRAME_PROFILE`'s file when it is set.
pub fn init() {
    let Some(path) = std::env::var_os("VCOD_FRAME_PROFILE") else {
        return;
    };
    match std::fs::File::create(&path) {
        Ok(f) => {
            let mut out = std::io::BufWriter::new(f);
            let _ = writeln!(out, "# stages {}", Stage::NAMES.join(" "));
            let _ = writeln!(out, "# counts {}", Count::NAMES.join(" "));
            let _ = writeln!(out, "# gpu {}", GPU_NAMES.join(" "));
            let _ = writeln!(out, "# frags {}", Frag::NAMES.join(" "));
            let _ = writeln!(out, "# groups {}", Group::NAMES.join(" "));
            // frame 0 begins here: a frame's start is this plus the walls
            // before it, to line frames up with another log's clock
            let epoch = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0.0, |d| d.as_secs_f64());
            let _ = writeln!(out, "# epoch {epoch:.6}");
            *STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(State {
                out,
                frame: 0,
                begun: Instant::now(),
                ms: [0.0; Stage::NAMES.len()],
                counts: [0; Count::NAMES.len()],
                input_read: Instant::now(),
                open: Vec::new(),
                running: None,
            });
            ON.store(true, Ordering::Relaxed);
        }
        Err(e) => log::warn!("VCOD_FRAME_PROFILE {}: {e}", path.to_string_lossy()),
    }
}

pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Times its scope into `stage`. Spans nest: an inner one pauses the
/// outer, so every stage's time is its own.
pub struct Span(bool);

pub fn span(stage: Stage) -> Span {
    if !on() {
        return Span(false);
    }
    with(|s| {
        s.switch(Some(stage as usize));
        s.open.push(stage as usize);
    });
    Span(true)
}

impl Span {
    /// Ends this span and starts `next` at the same instant.
    pub fn next(&mut self, next: Stage) {
        if self.0 {
            with(|s| {
                s.open.pop();
                s.switch(Some(next as usize));
                s.open.push(next as usize);
            });
        }
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        if self.0 {
            with(|s| {
                s.open.pop();
                let outer = s.open.last().copied();
                s.switch(outer);
            });
        }
    }
}

impl State {
    /// Charges the running stage up to now.
    fn switch(&mut self, stage: Option<usize>) {
        let now = Instant::now();
        if let Some((i, t)) = self.running {
            self.ms[i] += (now - t).as_secs_f64() * 1000.0;
        }
        self.running = stage.map(|i| (i, now));
    }
}

fn with(f: impl FnOnce(&mut State)) {
    if let Some(s) = STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        f(s);
    }
}

pub fn count(c: Count, n: usize) {
    if !on() {
        return;
    }
    if let Some(s) = STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        s.counts[c as usize] += n as u64;
    }
}

/// The frame takes the mouse now: [`Count::InputUs`] starts.
pub fn input_read() {
    if on() {
        with(|s| s.input_read = Instant::now());
    }
}

/// The frame's picture went to the screen's queue: [`Count::InputUs`] ends.
pub fn presented() {
    if on() {
        with(|s| s.counts[Count::InputUs as usize] = s.input_read.elapsed().as_micros() as u64);
    }
}

/// The frame number the renderer stamps its timestamps with.
pub fn frame() -> u64 {
    STATE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map_or(0, |s| s.frame)
}

/// Writes the frame's line and starts the next.
pub fn end_frame() {
    if !on() {
        return;
    }
    if let Some(s) = STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        let now = Instant::now();
        let wall = (now - s.begun).as_secs_f64() * 1000.0;
        let mut line = format!("f {} {wall:.3}", s.frame);
        for ms in s.ms {
            line += &format!(" {ms:.3}");
        }
        for n in s.counts {
            line += &format!(" {n}");
        }
        let _ = writeln!(s.out, "{line}");
        s.frame += 1;
        s.begun = now;
        s.ms = [0.0; Stage::NAMES.len()];
        s.counts = [0; Count::NAMES.len()];
        if s.frame.is_multiple_of(120) {
            let _ = s.out.flush();
        }
    }
}

/// A frame's GPU pass groups, [`GPU_NAMES`] order.
pub fn gpu(frame: u64, ms: &[f32]) {
    if let Some(s) = STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        let mut line = format!("g {frame}");
        for m in ms {
            line += &format!(" {m:.3}");
        }
        let _ = writeln!(s.out, "{line}");
    }
}

/// `--exec-after`'s `# exec <frame> <line>`, by which `cod4_perf.py --sweep` cuts the frames into
/// passes.
pub fn exec(line: &str) {
    if let Some(s) = STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        let _ = writeln!(s.out, "# exec {} {line}", s.frame);
    }
}

/// Flushes the file (at exit).
pub fn flush() {
    if let Some(s) = STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        let _ = s.out.flush();
    }
}

/// A ring of query sets, so that a frame's readback never waits on the GPU. Stamp `i` sits after
/// pass group `i - 1`.
pub struct GpuStamps {
    ring: Vec<Slot>,
    next: usize,
    ns_per_tick: f32,
}

struct Slot {
    queries: Queries,
    frame: u64,
}

const STAMPS: u32 = GPU_NAMES.len() as u32 + 1;

impl GpuStamps {
    /// `None` without `TIMESTAMP_QUERY_INSIDE_ENCODERS` or with the profile off.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<GpuStamps> {
        let need =
            wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
        if !on() || !device.features().contains(need) {
            return None;
        }
        let ring = (0..4)
            .map(|_| Slot {
                queries: Queries::new(
                    device,
                    "profile timestamps",
                    wgpu::QueryType::Timestamp,
                    STAMPS,
                ),
                frame: 0,
            })
            .collect();
        Some(GpuStamps {
            ring,
            next: 0,
            ns_per_tick: queue.get_timestamp_period(),
        })
    }

    /// The slot this frame stamps into, when one is free.
    pub fn begin(&mut self) -> Option<usize> {
        let i = self.next;
        self.ring[i].queries.read.is_free().then(|| {
            self.ring[i].frame = frame();
            i
        })
    }

    pub fn stamp(&self, slot: Option<usize>, encoder: &mut wgpu::CommandEncoder, index: u32) {
        if let Some(i) = slot {
            encoder.write_timestamp(&self.ring[i].queries.set, index);
        }
    }

    /// After the last stamp, before submit.
    pub fn resolve(&mut self, slot: Option<usize>, encoder: &mut wgpu::CommandEncoder) {
        let Some(i) = slot else { return };
        self.ring[i].queries.resolve(encoder, STAMPS);
        self.next = (i + 1) % self.ring.len();
    }

    /// After submit: maps the submitted copies and writes the mapped ones.
    pub fn collect(&mut self) {
        for s in &self.ring {
            if let Some(ticks) = s.queries.collect(STAMPS as usize) {
                let ms: Vec<f32> = ticks
                    .windows(2)
                    .map(|w| w[1].saturating_sub(w[0]) as f32 * self.ns_per_tick / 1.0e6)
                    .collect();
                gpu(s.frame, &ms);
            }
        }
    }
}

/// None with the profile off, so a normal run asks for nothing new.
pub fn extra_features() -> wgpu::Features {
    if on() {
        wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS
    } else {
        wgpu::Features::empty()
    }
}

/// `# size WxH samples N`, when either changes.
pub fn size(w: u32, h: u32, samples: u32) {
    if !on() {
        return;
    }
    static LAST: Mutex<(u32, u32, u32)> = Mutex::new((0, 0, 0));
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if *last != (w, h, samples) {
        *last = (w, h, samples);
        if let Some(s) = STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = writeln!(s.out, "# size {w}x{h} samples {samples}");
        }
    }
}

named! {
    /// What a main pass draw is, for the fragment counts ([`FragStats`]).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Frag {
        World = "world",
        /// Entity model surfaces.
        Ents = "ents",
        /// The view weapon.
        Gun = "gun",
        Marks = "marks",
        /// Effect runs in the plain pipelines (clouds and distortion too).
        Fx = "fx",
        /// Effect runs reading the depth copy (`zfeather`, `vc_softParticles`).
        FxSoft = "fxsoft",
        Dlight = "dlight",
        /// CoD1 static models (`misc_model` props); `World` elsewhere.
        Props = "props",
    }
}

/// `VCOD_FRAG_STATS` set, or the profile on: the main pass's fragment shader invocations are
/// counted by [`Frag`], a pixel's worth of overdraw per fragment whatever the MSAA.
pub fn frag_stats_on() -> bool {
    static ENV: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    on() || *ENV.get_or_init(|| std::env::var_os("VCOD_FRAG_STATS").is_some())
}

/// The device features [`FragStats`] needs, none while it is off.
pub fn frag_features() -> wgpu::Features {
    if frag_stats_on() {
        wgpu::Features::PIPELINE_STATISTICS_QUERY
    } else {
        wgpu::Features::empty()
    }
}

const FRAG_QUERIES: u32 = 4096;

/// Read back a few frames late, as [`GpuStamps`] are.
pub struct FragStats {
    ring: QueryRing<Frag>,
    open: Option<Frag>,
    /// The last frame read back: its number and counts.
    pub last: Option<(u64, [u64; Frag::NAMES.len()])>,
}

impl FragStats {
    /// `None` while [`frag_stats_on`] is off or without the feature.
    pub fn new(device: &wgpu::Device) -> Option<FragStats> {
        if !frag_stats_on()
            || !device
                .features()
                .contains(wgpu::Features::PIPELINE_STATISTICS_QUERY)
        {
            return None;
        }
        let counts = wgpu::PipelineStatisticsTypes::FRAGMENT_SHADER_INVOCATIONS;
        let ty = wgpu::QueryType::PipelineStatistics(counts);
        Some(FragStats {
            ring: QueryRing::new(device, "fragment counts", ty, FRAG_QUERIES),
            open: None,
            last: None,
        })
    }

    /// Takes a free slot for this frame's counts, if there is one.
    pub fn begin_frame(&mut self, frame: u64) {
        self.ring.begin(frame);
        self.open = None;
    }

    /// Whether [`Self::switch`] to `kind` ends or begins a query, which a
    /// multi-draw run must not span.
    pub fn switches(&self, kind: Option<Frag>) -> bool {
        self.open != kind && self.ring.open().is_some()
    }

    /// `None`: uncounted. Call with `None` before the pass ends.
    pub fn switch(&mut self, pass: &mut wgpu::RenderPass, kind: Option<Frag>) {
        if self.open == kind {
            return;
        }
        let Some((_, n)) = self.ring.open() else {
            return;
        };
        if self.open.take().is_some() {
            pass.end_pipeline_statistics_query();
        }
        if let Some(k) = kind
            && n < FRAG_QUERIES
            && let Some((set, i)) = self.ring.push(k)
        {
            pass.begin_pipeline_statistics_query(set, i);
            self.open = Some(k);
        }
    }

    /// After the main pass, before submit.
    pub fn resolve(&mut self, encoder: &mut wgpu::CommandEncoder) {
        self.ring.resolve(encoder);
    }

    /// After submit: maps the submitted copies and sums the mapped ones.
    pub fn collect(&mut self) {
        let last = &mut self.last;
        self.ring.collect(|frame, kinds, counts| {
            let mut sum = [0u64; Frag::NAMES.len()];
            for (k, n) in kinds.iter().zip(counts) {
                sum[*k as usize] += n;
            }
            *last = Some((frame, sum));
            if let Some(st) = STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                let mut line = format!("p {frame}");
                for n in sum {
                    line += &format!(" {n}");
                }
                let _ = writeln!(st.out, "{line}");
            }
        });
    }
}

named! {
    /// What a stretch of GPU work between two [`GpuGroups`] stamps was: the main pass's draws by
    /// kind, and each pass between and after it.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Group {
        /// The depth prepass (`r_vc_depthprepass`).
        Prepass = "prepass",
        /// CoD2's shadow cookie receivers drawn over the world's prepass.
        Receivers = "receivers",
        /// The main pass's clear and the sky.
        Sky = "sky",
        /// World surfaces, the static models' unlit and fx stages included.
        World = "world",
        /// The static models' lit sets (`fs_cod4_model`, CoD2's `fs_smodel`).
        Smodel = "smodel",
        /// Entity model surfaces.
        Ents = "ents",
        /// The view weapon.
        Gun = "gun",
        Marks = "marks",
        /// Effect runs in the plain pipelines (clouds and distortion too).
        Fx = "fx",
        /// Effect runs reading the depth copy.
        FxSoft = "fxsoft",
        Dlight = "dlight",
        /// The sun's flare and washes.
        Flare = "flare",
        /// `vc_shadows`' mask.
        ShadowMask = "shadowmask",
        Ssao = "ssao",
        /// The depth copy the feathered effects read.
        SoftCopy = "softcopy",
        /// The colour copy distortion reads.
        SceneCopy = "scenecopy",
        /// CoD4's depth of field.
        Dof = "dof",
        Shafts = "shafts",
        /// The glow and a CoD2 menu's world blur.
        Glow = "glow",
        Bloom = "bloom",
        /// The post pass: film, grade, the glow's add.
        PostFx = "postfx",
        /// The shellshock's and flashbang's screen blends.
        Shock = "shock",
        /// The game HUD and the debug text.
        Hud = "hud",
    }
}

const GROUP_STAMPS: u32 = 4096;

/// GPU ms per [`Group`]: a timestamp wherever the work changes group, in and between the passes.
/// Vulkan writes them at the bottom of the pipe, so overlapping draws land in the later group. Read
/// back late, as [`GpuStamps`] are.
pub struct GpuGroups {
    /// The group each stamp opens, `None` a gap no group owns.
    ring: QueryRing<Option<Group>>,
    open: Option<Group>,
    ns_per_tick: f32,
}

/// The device features [`GpuGroups`] needs, none with the profile off.
pub fn group_features() -> wgpu::Features {
    if on() && std::env::var_os("VCOD_GPU_GROUPS").is_none_or(|v| v != "0") {
        wgpu::Features::TIMESTAMP_QUERY
            | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS
            | wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES
    } else {
        wgpu::Features::empty()
    }
}

impl GpuGroups {
    /// `None` with the profile off, `VCOD_GPU_GROUPS=0` or without `TIMESTAMP_QUERY_INSIDE_PASSES`.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<GpuGroups> {
        let need = group_features();
        if need.is_empty() || !device.features().contains(need) {
            return None;
        }
        let ty = wgpu::QueryType::Timestamp;
        Some(GpuGroups {
            ring: QueryRing::new(device, "profile group timestamps", ty, GROUP_STAMPS),
            open: None,
            ns_per_tick: queue.get_timestamp_period(),
        })
    }

    /// Takes a free slot for this frame's stamps, if there is one.
    pub fn begin_frame(&mut self) {
        self.ring.begin(frame());
        self.open = None;
    }

    /// `None` when `group` changes nothing that is open; the last stamp is kept for the closing
    /// `None`.
    fn take(&mut self, group: Option<Group>) -> Option<(&wgpu::QuerySet, u32)> {
        let (_, n) = self.ring.open()?;
        if self.open == group || n + 1 >= GROUP_STAMPS && group.is_some() {
            return None;
        }
        self.open = group;
        self.ring.push(group)
    }

    /// The encoder's work from here on is `group`'s (between passes).
    pub fn enc(&mut self, encoder: &mut wgpu::CommandEncoder, group: Option<Group>) {
        if let Some((set, n)) = self.take(group) {
            encoder.write_timestamp(set, n);
        }
    }

    /// The group the work from here on is charged to.
    pub fn open(&self) -> Option<Group> {
        self.open
    }

    /// The pass's draws from here on are `group`'s.
    pub fn pass(&mut self, pass: &mut wgpu::RenderPass, group: Option<Group>) {
        if let Some((set, n)) = self.take(group) {
            pass.write_timestamp(set, n);
        }
    }

    /// After the last stamp (an `enc(None)`), before submit.
    pub fn resolve(&mut self, encoder: &mut wgpu::CommandEncoder) {
        self.ring.resolve(encoder);
    }

    /// After submit: maps the submitted copies and writes the mapped ones.
    pub fn collect(&mut self) {
        self.ring.collect(|frame, kinds, ticks| {
            let ms = group_ms(kinds, &ticks, self.ns_per_tick);
            if let Some(st) = STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                let mut line = format!("q {frame}");
                for m in ms {
                    line += &format!(" {m:.3}");
                }
                let _ = writeln!(st.out, "{line}");
            }
        });
    }
}

/// Each stamp's span to the next, in ms, summed by the group it opened.
fn group_ms(kinds: &[Option<Group>], ticks: &[u64], ns_per_tick: f32) -> [f32; Group::NAMES.len()] {
    let mut ms = [0.0f32; Group::NAMES.len()];
    for (k, w) in kinds.iter().zip(ticks.windows(2)) {
        if let Some(g) = k {
            ms[*g as usize] += w[1].saturating_sub(w[0]) as f32 * ns_per_tick / 1.0e6;
        }
    }
    ms
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_spans_charge_the_group_they_open() {
        let kinds = [
            Some(Group::Sky),
            Some(Group::World),
            Some(Group::Ents),
            Some(Group::World),
            None,
            Some(Group::Hud),
            None,
        ];
        let ticks = [
            0, 1_000_000, 3_000_000, 4_000_000, 8_000_000, 9_000_000, 9_500_000,
        ];
        let ms = group_ms(&kinds, &ticks, 1.0);
        assert_eq!(ms[Group::Sky as usize], 1.0);
        assert_eq!(ms[Group::World as usize], 6.0);
        assert_eq!(ms[Group::Ents as usize], 1.0);
        assert_eq!(ms[Group::Hud as usize], 0.5);
        assert_eq!(ms.iter().sum::<f32>(), 8.5);
    }
}
