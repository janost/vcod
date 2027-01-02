//! The frame's draw list on the CPU: draw kinds, the sorted shader order and
//! the merge of world, mark, entity and fx draws.

use super::*;

/// Layers (polygonOffset terrain blends) and overlays (decals, masked cutouts)
/// are coplanar with the world and draw depth-biased on top. `Stage` batches
/// expand into per-stage draws instead.
#[derive(Copy, Clone, PartialEq)]
pub(super) enum Pass {
    /// `fs_main`: the image's alpha cut at 0.5.
    Opaque,
    /// An `Opaque` CoD1 batch whose image has no texel the cut drops: no
    /// discard, so early depth writes hold.
    Solid,
    /// Static models (`fs_prop`): `culled` as retail culls a one-sided
    /// skin, `solid` as [`Pass::Solid`] (cod11-client-perf.md 5).
    Prop {
        culled: bool,
        solid: bool,
    },
    Layer,
    Overlay,
    Stage,
}

pub(super) struct DrawCall {
    pub(super) bind_group: usize,
    pub(super) pass: Pass,
}

/// A per-frame draw: `batch` picks the bind group and pass, the range is in
/// the gathered index buffer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DrawRange {
    pub batch: u32,
    pub first: u32,
    pub count: u32,
}

/// One entry of a frame's emission-ordered list.
#[derive(Copy, Clone)]
pub(super) enum DrawRef {
    /// A legacy batch on its fixed pipeline.
    Legacy(Pass),
    /// An authored stage draw; index into `WorldGpu::stage_batches`.
    Stage(u32),
}

pub(super) struct FrameDraw {
    pub(super) kind: DrawRef,
    /// The batch's material sort and its place in the sorted shader list
    /// (`WorldGpu::batch_keys`).
    pub(super) sort: f32,
    pub(super) rank: u32,
    /// Index into `WorldGpu::draws`, the gathered visible range.
    pub(super) src: u32,
}

/// One entry of the frame's world list: a [`FrameDraw`]'s sort and rank,
/// the draw set it is in ([`Renderer::world_sets`]) and its index in that
/// set's frame draws.
#[derive(Clone, Copy)]
pub(super) struct WorldItem {
    pub(super) sort: f32,
    pub(super) rank: u32,
    pub(super) set: usize,
    pub(super) draw: u32,
}

/// Where a draw stands to `r_vc_depthprepass`: its own pipeline, the
/// prepass's depth-only draw, or its colour draw under EQUAL after it.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub(super) enum Depth {
    Plain,
    Prepass,
    /// The prepass writing `floatZ` too (cod4-client-perf.md 35).
    FloatZ,
    Equal,
    /// The frame's point lights over the first stage (`EntStageDraw::points`).
    Points,
}

/// Before the first entity or view weapon surface, so the copy holds the world
/// alone, as retail's `floatZ` under `r_depthPrepassModels 0`
/// (cod2-materials.md 9.5); never past the frame's `split`.
pub(super) fn feather_copy_at(items: &[SortedItem], split: usize) -> usize {
    items
        .iter()
        .position(|it| matches!(it, SortedItem::Model(_)))
        .map_or(split, |m| m.min(split))
}

/// After the last draw that sorts up to decal, so it darkens the opaque
/// surfaces with the layers and marks on them and none of the blends.
pub(super) fn ssao_split(
    items: &[SortedItem],
    world: &[f32],
    marks: &[f32],
    models: &[f32],
    fx: &[f32],
) -> usize {
    items
        .iter()
        .rposition(|it| {
            let sort = match *it {
                SortedItem::World(i) => world[i],
                SortedItem::Mark(i) => marks[i],
                SortedItem::Model(i) => models[i],
                SortedItem::Fx(i) => fx[i],
            };
            sort <= SORT_DECAL
        })
        .map_or(0, |at| at + 1)
}

/// The emission order: by place in the sorted shader list (`keys`), each
/// batch's stages back to back, as retail's draw loop does (shader doc 5). Sky
/// soups are never in `draws`.
pub(super) fn order_draws(
    keys: &[(f32, u32)],
    calls: &[DrawCall],
    stages_of_batch: &[Vec<u32>],
    draws: &[DrawRange],
    out: &mut Vec<FrameDraw>,
) {
    out.clear();
    for (di, d) in draws.iter().enumerate() {
        let b = d.batch as usize;
        let (sort, rank) = keys[b];
        let at = |kind| FrameDraw {
            kind,
            sort,
            rank,
            src: di as u32,
        };
        match calls[b].pass {
            Pass::Stage => out.extend(stages_of_batch[b].iter().map(|&sb| at(DrawRef::Stage(sb)))),
            p => out.push(at(DrawRef::Legacy(p))),
        }
    }
    // stable: a batch keeps its stage order
    out.sort_by_key(|fd| fd.rank);
}

/// A shader as R_SortNewShader (CoDMP.exe 0x4fb790) reads it: its sort and
/// its first stage's bundle 0 and 1 image numbers (0 for none), `None` for
/// a shader without stages.
#[derive(Copy, Clone, Debug)]
pub(super) struct SortEntry {
    pub(super) sort: f32,
    pub(super) images: Option<[u32; 2]>,
}

/// A scripted shader's entry: its stages' images numbered in stage order,
/// then its sort and its sorting stage's two bundle images.
pub(super) fn staged_sort_entry(
    sh: &Material,
    image: &mut dyn FnMut(&ImageRef) -> u32,
) -> SortEntry {
    for st in &sh.stages {
        for bu in &st.bundles {
            image(&bu.image);
            for p in bu.anim.iter().flat_map(|a| &a.paths) {
                image(&ImageRef::Path(p.clone()));
            }
        }
    }
    SortEntry {
        sort: sh.sort,
        images: sh.sort_tie.as_ref().map(|tie| match tie {
            SortTie::Images(imgs) => {
                let mut at = |i: usize| imgs.get(i).map_or(0, &mut *image);
                [at(0), at(1)]
            }
            // the set loaded last first, its materials as they load
            SortTie::TechniqueSet(set) => [
                u32::MAX - image(&ImageRef::Path(set.clone())),
                image(&ImageRef::Path(format!("materials/{}", sh.name))),
            ],
        }),
    }
}

/// Numbers a CoD2 map's technique sets and materials as retail loads them: with the static models,
/// then with the surfaces (cod2-materials.md 2.4).
pub(super) fn number_cod2_materials(
    lib: &MaterialLib,
    prop_skins: &[String],
    bsp: &MapWorld,
    images: &mut ImageNumbers,
) {
    let of_soups = (bsp.soups.iter()).map(|s| &bsp.materials[s.material as usize].name);
    for sh in prop_skins.iter().chain(of_soups).filter_map(|n| lib.get(n)) {
        staged_sort_entry(sh, &mut |r: &ImageRef| match r {
            ImageRef::Path(p) => images.number(p),
            _ => images.number("$white"),
        });
    }
}

/// R_SortNewShader (0x4fb790) over `entries` in order: walks back from the end
/// and puts the new shader after the first that sorts lower, or the same with a
/// lower bundle 0 image, or the same image and a bundle 1 image no higher.
pub(super) fn sorted_places(entries: &[SortEntry]) -> Vec<u32> {
    let mut list: Vec<usize> = Vec::with_capacity(entries.len());
    for n in 0..entries.len() {
        insert_sorted(entries, &mut list, n);
    }
    let mut place = vec![0; entries.len()];
    for (p, &e) in list.iter().enumerate() {
        place[e] = p as u32;
    }
    place
}

/// R_SortNewShader's walk for `entries[n]` into `list` (indices into
/// `entries` in sorted order).
fn insert_sorted(entries: &[SortEntry], list: &mut Vec<usize>, n: usize) {
    let new = &entries[n];
    let [b0, b1] = new.images.unwrap_or([0, 0]);
    let mut at = list.len();
    while at > 0 {
        let e = &entries[list[at - 1]];
        if e.sort < new.sort {
            break;
        }
        if e.sort == new.sort
            && let Some([e0, e1]) = e.images
        {
            let b0_holds = e0 == 0 || e0 == b0;
            if e0 != 0 && e0 < b0 {
                break;
            }
            if b0_holds && e1 != 0 && e1 <= b1 {
                break;
            }
        }
        at -= 1;
    }
    list.insert(at, n);
}

/// No world shader of a model's sort follows it in the sorted list: it draws
/// after them.
pub(crate) const AFTER_THE_WORLD: u32 = u32::MAX;

/// A CoD1 map's sorted shader list kept past the load, so the cgame's model
/// shaders register into it as R_SortNewShader (CoDMP.exe 0x4fb790) puts them
/// (shader doc 5).
pub(crate) struct ShaderList {
    entries: Vec<SortEntry>,
    list: Vec<usize>,
    /// The world's entries lead `entries`.
    world: usize,
    images: ImageNumbers,
}

impl ShaderList {
    pub(super) fn new(entries: Vec<SortEntry>, images: ImageNumbers) -> Self {
        let mut list = Vec::with_capacity(entries.len());
        for n in 0..entries.len() {
            insert_sorted(&entries, &mut list, n);
        }
        let world = entries.len();
        ShaderList {
            entries,
            list,
            world,
            images,
        }
    }

    /// Registers a model's shader: its stages' images numbered in stage
    /// order, `skin_image` standing for `$texturename`, `Lightmap` and
    /// `White` for `$white`.
    pub(crate) fn register(&mut self, sh: &Material, skin_image: &str) {
        let images = &mut self.images;
        let entry = staged_sort_entry(sh, &mut |r: &ImageRef| match r {
            ImageRef::Path(p) if p.eq_ignore_ascii_case(crate::entity_material::TEXTURE_NAME) => {
                images.number(skin_image)
            }
            ImageRef::Path(p) => images.number(p),
            ImageRef::Lightmap | ImageRef::White | ImageRef::Water(_) => images.number("$white"),
        });
        self.insert(entry);
    }

    fn insert(&mut self, entry: SortEntry) {
        self.entries.push(entry);
        insert_sorted(&self.entries, &mut self.list, self.entries.len() - 1);
    }

    /// Each registered model shader's place among the model shaders, and the
    /// world rank it draws before on a sort tie, or [`AFTER_THE_WORLD`].
    pub(crate) fn model_keys(&self) -> Vec<(u32, u32)> {
        let mut keys = vec![(0, AFTER_THE_WORLD); self.entries.len() - self.world];
        // from the end, so that the next world shader is the last one met
        let (mut world_seen, mut models_seen) = (self.world as u32, keys.len() as u32);
        let mut next_world = None;
        for &e in self.list.iter().rev() {
            let sort = self.entries[e].sort;
            if e < self.world {
                world_seen -= 1;
                next_world = Some(sort);
                continue;
            }
            models_seen -= 1;
            let anchor = match next_world == Some(sort) {
                true => world_seen,
                false => AFTER_THE_WORLD,
            };
            keys[e - self.world] = (models_seen, anchor);
        }
        keys
    }
}

/// The level's effect shaders in the order the cgame registers them.
#[derive(Clone)]
pub enum FxNames {
    Cod1(Vec<Arc<str>>),
    Cod2(Vec<Arc<str>>),
}

/// Where a CoD2 effect draws among the sorts: its surfaces' keys lie above every other's
/// (`fx_sort`, Mac 0xc5a04).
const SORT_BLAST: f32 = 40.0;

/// The sort an effect's run draws at: only a CoD2 effect has a `blast`, any other's draws at its
/// material's. The refractive ones go before every blast (`CompareSortedEffects`, Mac 0x58d06).
pub(super) fn run_sort(blast: u32, material: Option<&Material>) -> f32 {
    let refractive = material.is_some_and(|m| m.distortion.is_some());
    match blast {
        0 => material.map_or(SORT_BLEND, |m| m.sort),
        _ if refractive => SORT_BLAST - 1.0,
        _ => SORT_BLAST,
    }
}

/// The effect shaders' places in one sort or blast.
pub(super) enum FxOrder {
    Cod1(SortedShaders),
    /// By the materials' addresses, which the hunk gives out downward (Mac 0x38358,
    /// CoD2MP_s.exe 0x42cb80): the last registered draws first.
    Cod2(HashMap<Arc<str>, u32>),
}

impl FxOrder {
    pub(super) fn new(lib: &MaterialLib, names: &FxNames) -> Self {
        match names {
            FxNames::Cod1(names) => FxOrder::Cod1(SortedShaders::new(lib, names)),
            FxNames::Cod2(names) => {
                let places = names.iter().cloned().zip((0..u32::MAX).rev());
                FxOrder::Cod2(places.collect())
            }
        }
    }

    /// The place of `name`, registered now when the level did not name it.
    pub(super) fn place(&mut self, lib: &MaterialLib, name: &str) -> u32 {
        match self {
            FxOrder::Cod1(list) => list.place(lib, name),
            FxOrder::Cod2(places) => {
                if let Some(&p) = places.get(name) {
                    return p;
                }
                let next = u32::MAX - 1 - places.len() as u32;
                places.insert(name.into(), next);
                next
            }
        }
    }
}

/// CoD1's sorted shader list (cod11-events-and-fx.md 10).
pub(super) struct SortedShaders {
    list: ShaderList,
    /// Index into `places`.
    ids: HashMap<String, usize>,
    places: Vec<u32>,
}

impl SortedShaders {
    fn new(lib: &MaterialLib, names: &[Arc<str>]) -> Self {
        let mut order = SortedShaders {
            list: ShaderList::new(Vec::new(), ImageNumbers::default()),
            ids: HashMap::new(),
            places: Vec::new(),
        };
        for name in names {
            order.register(lib, name);
        }
        order.update_places();
        order
    }

    fn place(&mut self, lib: &MaterialLib, name: &str) -> u32 {
        if !self.ids.contains_key(name) {
            self.register(lib, name);
            self.update_places();
        }
        self.places[self.ids[name]]
    }

    fn register(&mut self, lib: &MaterialLib, name: &str) {
        if self.ids.contains_key(name) {
            return;
        }
        self.ids.insert(name.to_string(), self.ids.len());
        match fx_material(lib, name) {
            Some(sh) => self.list.register(sh, name),
            None => {
                let image = self.list.images.number(name);
                self.list.insert(SortEntry {
                    sort: SORT_BLEND,
                    images: Some([image, 0]),
                });
            }
        }
    }

    fn update_places(&mut self) {
        self.places = self.list.model_keys().into_iter().map(|k| k.0).collect();
    }
}

/// Each entry's place in a CoD4 frame: by sort, then the first place in 1.7's
/// lit draw order any of its soups holds (cod4-world.md 12). Entries past the
/// world's batches keep their registration order after them.
pub(super) fn cod4_places(
    entries: &[SortEntry],
    ranges: &[Option<IndexRange>],
    order: &[u64],
) -> Vec<u32> {
    let mut first = vec![u64::MAX; entries.len()];
    for (r, &o) in ranges.iter().zip(order) {
        if let Some(f) = r.and_then(|r| first.get_mut(r.batch as usize)) {
            *f = (*f).min(o);
        }
    }
    let mut by: Vec<usize> = (0..entries.len()).collect();
    by.sort_by(|&a, &b| {
        let (ea, eb) = (&entries[a], &entries[b]);
        ea.sort
            .total_cmp(&eb.sort)
            .then(first[a].cmp(&first[b]))
            .then(a.cmp(&b))
    });
    let mut place = vec![0; entries.len()];
    for (p, &e) in by.iter().enumerate() {
        place[e] = p as u32;
    }
    place
}

/// Retail's image numbers in load order (`image+0x58`, CoDMP.exe
/// 0x4ec310: the creation count plus 0x400); 0 stays "no image".
#[derive(Default)]
pub(super) struct ImageNumbers(HashMap<String, u32>);

impl ImageNumbers {
    pub(super) fn number(&mut self, name: &str) -> u32 {
        let mut key = name.to_ascii_lowercase();
        for ext in [".tga", ".jpg", ".dds"] {
            if let Some(stem) = key.strip_suffix(ext) {
                key.truncate(stem.len());
                break;
            }
        }
        let next = self.0.len() as u32 + 1;
        *self.0.entry(key).or_insert(next)
    }
}

/// One entry of the frame's merged draw list.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) enum SortedItem {
    World(usize),
    /// A run of impact marks (`mark_pass::MarkPass::runs`).
    Mark(usize),
    /// An entity or viewmodel surface.
    Model(usize),
    Fx(usize),
}

/// Merges lists already in sort order. On a tie the world goes first, then the
/// marks, the models and the fx, as the world registers before the cgame
/// (0x4fb790). The marks' place among the cgame's lists is a guess.
#[cfg(test)]
pub(super) fn merge_by_sort(
    world: &[f32],
    marks: &[f32],
    models: &[f32],
    fx: &[f32],
) -> Vec<SortedItem> {
    let world: Vec<(f32, u32)> = world.iter().map(|&s| (s, 0)).collect();
    let models: Vec<(f32, u32)> = models.iter().map(|&s| (s, AFTER_THE_WORLD)).collect();
    merge_by_place(&world, marks, &models, fx)
}

/// [`merge_by_sort`] with the world's ranks and the models' anchors
/// ([`ShaderList::model_keys`]): on a tie an anchored model draws before that
/// world shader.
pub(super) fn merge_by_place(
    world: &[(f32, u32)],
    marks: &[f32],
    models: &[(f32, u32)],
    fx: &[f32],
) -> Vec<SortedItem> {
    // the world by rank, an anchored model before its rank, the rest after the
    // world in list order
    let key = |l: usize, i: usize| -> (f32, u32, u8) {
        match l {
            0 => (world[i].0, world[i].1, 1),
            1 => (marks[i], u32::MAX, 2),
            2 if models[i].1 == AFTER_THE_WORLD => (models[i].0, u32::MAX, 3),
            2 => (models[i].0, models[i].1, 0),
            _ => (fx[i], u32::MAX, 4),
        }
    };
    let less =
        |a: (f32, u32, u8), b: (f32, u32, u8)| a.0 < b.0 || (a.0 == b.0 && (a.1, a.2) < (b.1, b.2));
    let lens = [world.len(), marks.len(), models.len(), fx.len()];
    let mut at = [0usize; 4];
    let mut out = Vec::with_capacity(lens.iter().sum());
    loop {
        let mut best: Option<usize> = None;
        for l in 0..4 {
            if at[l] < lens[l] && best.is_none_or(|b| less(key(l, at[l]), key(b, at[b]))) {
                best = Some(l);
            }
        }
        let Some(l) = best else {
            break;
        };
        out.push(match l {
            0 => SortedItem::World(at[l]),
            1 => SortedItem::Mark(at[l]),
            2 => SortedItem::Model(at[l]),
            _ => SortedItem::Fx(at[l]),
        });
        at[l] += 1;
    }
    out
}

/// What a run of world draws left bound.
#[derive(Clone, Copy, Default)]
pub(super) struct WorldRunState {
    /// The draw set whose camera group is bound ([`Renderer::world_sets`]).
    pub(super) set: Option<usize>,
    /// The last draw was a lit one: the tables group is at group 1, the
    /// tangents are in vertex slot 1.
    pub(super) lit: bool,
}

/// What a merged list's last draw left bound.
pub(super) enum Emit {
    None,
    World(WorldRunState),
    /// Entity runs: the camera, tables and bone groups are bound.
    Ent,
    /// The view model's draws, last of this part.
    Gun(u32),
    /// Effect quads: the camera and the fx buffers are bound.
    Fx,
}

/// [`gather`]'s scratch, kept between frames.
#[derive(Default)]
pub(crate) struct GatherScratch {
    /// Per batch, the ranges the last gather gave it.
    pub(super) per_batch: Vec<Vec<IndexRange>>,
    /// The batches that got any, ascending.
    touched: Vec<u32>,
}

/// Copies the visible `ranges` out of `src` batch by batch into `out`, one
/// `DrawRange` per batch that got anything.
pub(crate) fn gather(
    src: &[u32],
    ranges: impl IntoIterator<Item = IndexRange>,
    batch_count: usize,
    out: &mut Vec<u32>,
    GatherScratch { per_batch, touched }: &mut GatherScratch,
) -> Vec<DrawRange> {
    for batch in touched.drain(..) {
        per_batch[batch as usize].clear();
    }
    per_batch.resize_with(batch_count, Vec::new);
    for r in ranges {
        let rs = &mut per_batch[r.batch as usize];
        if rs.is_empty() {
            touched.push(r.batch);
        }
        rs.push(r);
    }
    touched.sort_unstable();
    out.clear();
    let mut draws = Vec::with_capacity(touched.len());
    for &batch in &*touched {
        let first = out.len() as u32;
        for r in &per_batch[batch as usize] {
            out.extend_from_slice(&src[r.first as usize..(r.first + r.count) as usize]);
        }
        draws.push(DrawRange {
            batch,
            first,
            count: out.len() as u32 - first,
        });
    }
    draws
}
