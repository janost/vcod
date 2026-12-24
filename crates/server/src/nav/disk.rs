//! The bots' graphs kept on disk between runs: the next start of the same server binary on the same map loads
//! the graph its build proved instead of building it again, and the
//! measuring tools' graphs load into any build with the same graph code
//! ([`set_dir_by_sources`]). A file is read as hostile input: a wrong key, length or hash, an index past the nodes
//! or a float that is not finite is a miss, and the graph is built.

use super::{CacheKey, Columns, Edge, FRAME_MS, NavGraph, SPACING_MAX, SPACING_MIN};
use glam::{Vec2, Vec3};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use vcod_common::collision::CollisionWorld;
use vcod_common::pmove::MoveRules;

/// Bumped with any change to what a file holds or how it lays it out.
const FORMAT: u32 = 2;
const MAGIC: [u8; 8] = *b"vcodnav\0";
/// The largest file read: a stock map's graph is a few MB.
const MAX_BYTES: u64 = 256 << 20;

/// What a kept graph has to share with the process that asks for it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Proof {
    /// The whole binary: what a server keeps.
    Binary,
    /// The sources a graph is built by (`nav_sources.rs`, hashed into
    /// `VCOD_NAV_SOURCES` by `build.rs`): a
    /// build that changed only the bots' play loads the last one's graphs.
    Sources,
}

impl Proof {
    fn hash(self) -> Option<u64> {
        match self {
            Proof::Binary => exe_hash(),
            Proof::Sources => u64::from_str_radix(env!("VCOD_NAV_SOURCES"), 16).ok(),
        }
    }

    /// The most graph files and bytes its directory keeps: each new binary
    /// writes its own, and those longest unused go. By sources one directory
    /// holds every map's, and `bas` alone asks for a graph per set of
    /// breached walls.
    fn room(self) -> Room {
        let (files, bytes) = match self {
            Proof::Binary => (64, u64::MAX),
            Proof::Sources => (2048, 4 << 30),
        };
        Room { files, bytes }
    }
}

#[derive(Clone, Copy)]
struct Room {
    files: usize,
    bytes: u64,
}

static DIR: Mutex<Option<(PathBuf, Proof)>> = Mutex::new(None);

/// Keeps graphs under `dir` from now on; `None`, the default, keeps none.
pub fn set_dir(dir: Option<PathBuf>) {
    *DIR.lock().unwrap_or_else(|e| e.into_inner()) = dir.map(|d| (d, Proof::Binary));
}

/// [`set_dir`] for the measuring tools, over many builds: a graph loads into
/// any build whose graph code is the one that proved it. Only for 1.1 and
/// United Offensive: CoD2's and CoD4's graphs are built by more than
/// `nav_sources.rs` names.
pub fn set_dir_by_sources(dir: PathBuf) {
    *DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some((dir, Proof::Sources));
}

fn dir() -> Option<(PathBuf, Proof)> {
    DIR.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn fnv(h: u64, bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(h, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

const FNV_BASIS: u64 = 0xcbf2_9ce4_8422_2325;

/// The running binary's bytes, hashed once a process: a graph loads only
/// into the build that proved it, so a change to the walks or the rules
/// never meets a graph an older binary wrote. The binary compares only its
/// own hashes, so `DefaultHasher::new()`'s fixed keys do.
fn exe_hash() -> Option<u64> {
    static HASH: OnceLock<Option<u64>> = OnceLock::new();
    *HASH.get_or_init(|| {
        use std::hash::Hasher;
        let bytes = std::fs::read(std::env::current_exe().ok()?).ok()?;
        let mut h = std::hash::DefaultHasher::new();
        h.write(&bytes);
        Some(h.finish())
    })
}

/// Where one graph's file lives and the key it must carry.
pub(super) struct DiskKey {
    bytes: Vec<u8>,
    path: PathBuf,
    room: Room,
}

/// `key`'s file for a graph over `world`; `None` with no cache directory, no
/// map file named (`CollisionWorld::source`) or no readable binary. The
/// static models go in by content, which `key` only counts: they come from
/// the paks, so the map file's checksum does not cover them. No walk clips
/// them today (movement never does); a walk that comes to is covered.
pub(super) fn key(key: &CacheKey, world: &CollisionWorld) -> Option<DiskKey> {
    let (dir, proof) = dir()?;
    key_in(&dir, proof, key, world)
}

fn key_in(dir: &Path, proof: Proof, key: &CacheKey, world: &CollisionWorld) -> Option<DiskKey> {
    let source = world.source();
    if source == 0 {
        return None;
    }
    let mut w = Writer::default();
    w.u32(FORMAT);
    w.u64(proof.hash()?);
    // From `server.rs`, outside the hashed sources.
    w.u32(FRAME_MS as u32);
    w.u64(source);
    w.u64(world.statics_hash());
    let (
        map,
        rules,
        step,
        brushes,
        tris,
        model_tris,
        hazards,
        spawns,
        cover,
        goals,
        linked,
        placed,
    ) = key;
    w.str(map);
    w.u32(rules_id(*rules));
    match step {
        Some(s) => {
            w.u32(1);
            w.str(s);
        }
        None => w.u32(0),
    }
    for n in [brushes, tris, model_tris, hazards] {
        w.u64(*n as u64);
    }
    for points in [spawns, cover, goals] {
        w.len(points.len());
        points.iter().flatten().for_each(|&c| w.u32(c));
    }
    w.len(linked.len());
    linked.iter().for_each(|&l| w.u32(u32::from(l)));
    w.len(placed.len());
    placed.iter().for_each(|&p| w.u32(p));
    let stem: String = map
        .chars()
        .take(48)
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let path = dir.join(format!("{stem}-{:016x}.nav", fnv(FNV_BASIS, &w.0)));
    Some(DiskKey {
        bytes: w.0,
        path,
        room: proof.room(),
    })
}

fn rules_id(r: MoveRules) -> u32 {
    match r {
        MoveRules::V1_1 => 0,
        MoveRules::V1_5 => 1,
        MoveRules::Uo => 2,
    }
}

/// The graph `k`'s file holds, walked by `rules` and `step` as the build
/// would have; `None` on any miss.
pub(super) fn load(
    k: &DiskKey,
    rules: MoveRules,
    step: Option<Arc<dyn super::WalkStep>>,
) -> Option<NavGraph> {
    let len = std::fs::metadata(&k.path).ok()?.len();
    if len > MAX_BYTES {
        log::warn!(
            "{}: {len} bytes, past the cap; rebuilding",
            k.path.display()
        );
        return None;
    }
    let bytes = std::fs::read(&k.path).ok()?;
    let g = parse(&bytes, &k.bytes, rules, step);
    if g.is_none() {
        log::warn!(
            "{}: not a graph for this map and build; rebuilding",
            k.path.display()
        );
    } else if let Ok(f) = std::fs::File::options().append(true).open(&k.path) {
        // [`prune`] drops the graphs longest unused.
        let _ = f.set_modified(std::time::SystemTime::now());
    }
    g
}

/// Writes `g` to `k`'s file, through a temporary file renamed over it so a
/// reader never sees half a graph, then drops the oldest files past
/// [`Proof::room`]. A failure only logs.
pub(super) fn store(k: &DiskKey, g: &NavGraph) {
    if let Err(e) = write(&k.path, &file_bytes(&k.bytes, g)) {
        log::warn!("keeping the nav graph in {}: {e}", k.path.display());
    }
    if let Some(dir) = k.path.parent() {
        prune(dir, k.room);
    }
}

/// How old a temporary file is when the run that wrote it must be gone.
const TMP_LIFE: std::time::Duration = std::time::Duration::from_secs(3600);

/// Drops the graphs longest unused past `room`, and what killed runs left.
fn prune(dir: &Path, room: Room) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    // [`write`]'s own name, `tmp` and a process id: the directory may hold
    // other programs' files.
    let ours = |ext: &str| {
        ext.strip_prefix("tmp")
            .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
    };
    let mut files = Vec::new();
    for p in entries.flatten().map(|e| e.path()) {
        let Some((at, len)) = std::fs::metadata(&p)
            .ok()
            .and_then(|m| Some((m.modified().ok()?, m.len())))
        else {
            continue;
        };
        let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("");
        if ext == "nav" {
            files.push((at, p, len));
        } else if ours(ext) && at.elapsed().is_ok_and(|t| t > TMP_LIFE) {
            let _ = std::fs::remove_file(p);
        }
    }
    files.sort();
    let mut bytes = 0;
    for (i, (_, p, len)) in files.into_iter().rev().enumerate() {
        bytes += len;
        if i >= room.files || bytes > room.bytes {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// `MAGIC`, the key, then the graph and an FNV-1a 64 over it.
fn file_bytes(key: &[u8], g: &NavGraph) -> Vec<u8> {
    let body = encode(g);
    let mut w = Writer::default();
    w.0.extend_from_slice(&MAGIC);
    w.len(key.len());
    w.0.extend_from_slice(key);
    w.u64(body.len() as u64);
    w.0.extend_from_slice(&body);
    w.u64(fnv(FNV_BASIS, &body));
    w.0
}

fn parse(
    bytes: &[u8],
    key: &[u8],
    rules: MoveRules,
    step: Option<Arc<dyn super::WalkStep>>,
) -> Option<NavGraph> {
    let mut r = Reader(bytes);
    if r.take(MAGIC.len())? != MAGIC {
        return None;
    }
    let n = r.len(1)?;
    if r.take(n)? != key {
        return None;
    }
    let n = usize::try_from(r.u64()?).ok()?;
    let body = r.take(n)?;
    if r.u64()? != fnv(FNV_BASIS, body) || !r.0.is_empty() {
        return None;
    }
    decode(body, rules, step)
}

fn encode(g: &NavGraph) -> Vec<u8> {
    let mut w = Writer::default();
    w.f32(g.spacing);
    w.len(g.nodes.len());
    g.nodes.iter().for_each(|&p| w.vec3(p));
    for out in &g.edges {
        w.len(out.len());
        out.iter().for_each(|e| w.u32(e.to));
    }
    let kinds: [fn(&Edge) -> bool; 5] = [
        |e| e.jump,
        |e| e.leap,
        |e| e.crouched,
        |e| e.risky,
        |e| e.mantle,
    ];
    for kind in kinds {
        w.pairs(sorted(g.edges_where(kind)));
    }
    w.ids(sorted(g.perches.iter().copied()));
    let all: Vec<((u32, u32), Edge)> = (g.edges.iter().enumerate())
        .flat_map(|(a, out)| out.iter().map(move |e| ((a as u32, e.to), *e)))
        .collect();
    let aims = sorted(
        all.iter()
            .filter_map(|(k, e)| Some((*k, e.aim?.to_array().map(f32::to_bits)))),
    );
    w.len(aims.len());
    for (e, a) in aims {
        w.pair(e);
        a.iter().for_each(|&c| w.u32(c));
    }
    let lands = sorted(
        all.iter()
            .filter_map(|(k, e)| Some((*k, e.land?.to_array().map(f32::to_bits)))),
    );
    w.len(lands.len());
    for (e, p) in lands {
        w.pair(e);
        p.iter().for_each(|&c| w.u32(c));
    }
    w.ids(g.seeds.clone());
    // A column's order is the order `find` tries its nodes in.
    let columns = sorted(g.columns.iter().map(|(&c, ids)| (c, ids.clone())));
    w.len(columns.len());
    for ((x, y), ids) in columns {
        w.u32(x as u32);
        w.u32(y as u32);
        w.ids(ids);
    }
    w.len(g.ladder_boxes.len());
    for &(lo, hi) in &g.ladder_boxes {
        w.vec3(lo);
        w.vec3(hi);
    }
    w.0
}

fn decode(
    body: &[u8],
    rules: MoveRules,
    step: Option<Arc<dyn super::WalkStep>>,
) -> Option<NavGraph> {
    let mut r = Reader(body);
    let spacing = r.f32()?;
    if !(SPACING_MIN..=SPACING_MAX).contains(&spacing) {
        return None;
    }
    let count = r.len(12)?;
    let nodes: Vec<Vec3> = (0..count).map(|_| r.vec3()).collect::<Option<_>>()?;
    let node = |id: u32| (id as usize) < nodes.len();
    let mut edges: Vec<Vec<Edge>> = Vec::with_capacity(count);
    for _ in 0..count {
        let out = r.ids()?;
        let fresh: HashSet<u32> = out.iter().copied().collect();
        if !out.iter().all(|&b| node(b)) || fresh.len() != out.len() {
            return None;
        }
        edges.push(out.into_iter().map(Edge::to).collect());
    }
    // Each kind, aim and landing names an edge the lists above hold.
    fn edge(edges: &mut [Vec<Edge>], (a, b): (u32, u32)) -> Option<&mut Edge> {
        edges.get_mut(a as usize)?.iter_mut().find(|e| e.to == b)
    }
    let kinds: [fn(&mut Edge); 5] = [
        |e| e.jump = true,
        |e| e.leap = true,
        |e| e.crouched = true,
        |e| e.risky = true,
        |e| e.mantle = true,
    ];
    for set in kinds {
        for pair in r.pairs()? {
            set(edge(&mut edges, pair)?);
        }
    }
    let perches = r.ids()?;
    for _ in 0..r.len(16)? {
        let e = r.pair()?;
        let a = Vec2::new(r.f32()?, r.f32()?);
        edge(&mut edges, e)?.aim = Some(a);
    }
    for _ in 0..r.len(20)? {
        let e = r.pair()?;
        let p = r.vec3()?;
        edge(&mut edges, e)?.land = Some(p);
    }
    let seeds = r.ids()?;
    let mut columns = Columns::default();
    for _ in 0..r.len(12)? {
        let c = (r.u32()? as i32, r.u32()? as i32);
        let ids = r.ids()?;
        if !ids.iter().all(|&n| node(n)) || columns.insert(c, ids).is_some() {
            return None;
        }
    }
    let mut ladder_boxes = Vec::new();
    for _ in 0..r.len(24)? {
        ladder_boxes.push((r.vec3()?, r.vec3()?));
    }
    if !r.0.is_empty() || !perches.iter().chain(&seeds).all(|&n| node(n)) {
        return None;
    }
    let mut g = NavGraph {
        nodes,
        edges,
        perches: perches.into_iter().collect(),
        seeds,
        spacing,
        columns,
        comp: Vec::new(),
        members: Vec::new(),
        reach: Vec::new(),
        safe: Vec::new(),
        ladder_boxes,
        rules,
        falls: super::falls(),
        step,
    };
    g.index_components();
    Some(g)
}

fn sorted<T: Ord>(it: impl Iterator<Item = T>) -> Vec<T> {
    let mut v: Vec<T> = it.collect();
    v.sort_unstable();
    v
}

/// Little-endian words.
#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn len(&mut self, n: usize) {
        self.u32(n as u32);
    }
    fn f32(&mut self, v: f32) {
        self.u32(v.to_bits());
    }
    fn vec3(&mut self, v: Vec3) {
        v.to_array().iter().for_each(|&c| self.f32(c));
    }
    fn str(&mut self, s: &str) {
        self.len(s.len());
        self.0.extend_from_slice(s.as_bytes());
    }
    fn pair(&mut self, (a, b): (u32, u32)) {
        self.u32(a);
        self.u32(b);
    }
    fn pairs(&mut self, v: Vec<(u32, u32)>) {
        self.len(v.len());
        v.into_iter().for_each(|p| self.pair(p));
    }
    fn ids(&mut self, v: Vec<u32>) {
        self.len(v.len());
        v.into_iter().for_each(|n| self.u32(n));
    }
}

/// [`Writer`]'s words back, each read bounded by what is left: a count
/// that claims more than the bytes hold fails before anything is
/// allocated for it.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    /// A count of items at least `size` bytes each.
    fn len(&mut self, size: usize) -> Option<usize> {
        let n = self.u32()? as usize;
        (n.checked_mul(size)? <= self.0.len()).then_some(n)
    }
    fn f32(&mut self) -> Option<f32> {
        Some(f32::from_bits(self.u32()?)).filter(|v| v.is_finite())
    }
    fn vec3(&mut self) -> Option<Vec3> {
        Some(Vec3::new(self.f32()?, self.f32()?, self.f32()?))
    }
    fn pair(&mut self) -> Option<(u32, u32)> {
        Some((self.u32()?, self.u32()?))
    }
    fn pairs(&mut self) -> Option<Vec<(u32, u32)>> {
        (0..self.len(8)?).map(|_| self.pair()).collect()
    }
    fn ids(&mut self) -> Option<Vec<u32>> {
        (0..self.len(4)?).map(|_| self.u32()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    include!("../../nav_sources.rs");

    fn cache_key(map: &str) -> CacheKey {
        let spawns = vec![[1, 2, 3]];
        (
            map.into(),
            MoveRules::Uo,
            None,
            1,
            2,
            3,
            4,
            spawns,
            Vec::new(),
            Vec::new(),
            vec![true],
            vec![7],
        )
    }

    /// A world of nothing but the map file it names.
    fn world(source: u64) -> CollisionWorld {
        let mut c = CollisionWorld::build(&Default::default(), &[]);
        c.set_source(source);
        c
    }

    /// Every field the build fills, each set and map non-empty.
    fn graph() -> NavGraph {
        let mut g = NavGraph::from_parts(
            vec![
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(32.0, 0.0, 0.0),
                Vec3::new(64.0, 0.0, 8.0),
                Vec3::new(32.0, 64.0, 0.0),
                Vec3::new(96.0, 0.0, -100.0),
            ],
            vec![vec![1, 3], vec![0, 2], vec![1, 4], vec![0, 2], vec![]],
        );
        g.edge_mut(1, 2).unwrap().jump = true;
        g.edge_mut(1, 2).unwrap().leap = true;
        g.edge_mut(0, 3).unwrap().crouched = true;
        g.edge_mut(1, 2).unwrap().aim = Some(Vec2::new(60.0, 2.0));
        g.edge_mut(2, 4).unwrap().risky = true;
        g.perches.insert(4);
        g.edge_mut(3, 2).unwrap().mantle = true;
        g.edge_mut(3, 2).unwrap().land = Some(Vec3::new(60.0, 4.0, 8.0));
        g.seeds = vec![0, 3];
        g.ladder_boxes = vec![(Vec3::new(1.0, 2.0, 3.0), Vec3::new(4.0, 5.0, 6.0))];
        g.index_components();
        g
    }

    fn parsed(bytes: &[u8], key: &[u8]) -> Option<NavGraph> {
        parse(bytes, key, MoveRules::Uo, None)
    }

    #[test]
    fn a_graph_comes_back_off_disk_as_it_went() {
        let g = graph();
        let bytes = file_bytes(b"key", &g);
        let back = parsed(&bytes, b"key").expect("a good file loads");
        assert_eq!(encode(&back), encode(&g));
        assert_eq!(back.columns, g.columns);
        assert_eq!(back.comp, g.comp);
        assert_eq!(back.members, g.members);
        assert_eq!(back.reach, g.reach);
        assert_eq!(back.safe, g.safe);
        assert_eq!(back.rules, MoveRules::Uo);
    }

    #[test]
    fn another_key_or_a_damaged_file_is_a_miss() {
        let bytes = file_bytes(b"key", &graph());
        assert!(parsed(&bytes, b"kez").is_none());
        assert!(parsed(&bytes[..bytes.len() - 1], b"key").is_none());
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(parsed(&longer, b"key").is_none());
        // A byte of the graph's own, past the header: the hash misses it.
        let mut flipped = bytes.clone();
        flipped[MAGIC.len() + 4 + 3 + 8 + 9] ^= 1;
        assert!(parsed(&flipped, b"key").is_none());
    }

    /// The hash only proves the file whole: what it holds is checked too.
    #[test]
    fn a_whole_file_with_a_bad_graph_is_refused() {
        let mut g = graph();
        g.edges[0].push(Edge::to(5));
        assert!(parsed(&file_bytes(b"k", &g), b"k").is_none());
        let mut g = graph();
        g.edge_mut(3, 2).unwrap().land = Some(Vec3::new(f32::NAN, 0.0, 0.0));
        assert!(parsed(&file_bytes(b"k", &g), b"k").is_none());
        let mut g = graph();
        g.spacing = 1.0;
        assert!(parsed(&file_bytes(b"k", &g), b"k").is_none());
        // A node count past what the bytes hold allocates nothing.
        let mut body = encode(&graph());
        body[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode(&body, MoveRules::Uo, None).is_none());
    }

    #[test]
    fn the_file_moves_with_the_map_file_and_the_key() {
        let dir = Path::new("cache");
        let k = |map, source| key_in(dir, Proof::Binary, &cache_key(map), &world(source));
        assert!(k("mp_a", 0).is_none(), "no map checksum, no file");
        let a = k("mp_a", 1).unwrap();
        for other in [k("mp_a", 2).unwrap(), k("mp_b", 1).unwrap()] {
            assert_ne!(other.bytes, a.bytes);
            assert_ne!(other.path, a.path);
        }
        assert_eq!(k("mp_a", 1).unwrap().path, a.path);
        assert!(a.path.starts_with(dir));
        let odd = k("../x y", 1).unwrap();
        assert_eq!(odd.path.parent(), Some(dir));
    }

    /// A mod's xmodel in a stock one's place can keep the triangle count,
    /// all the in-memory key reads of the static models.
    #[test]
    fn the_key_reads_the_static_models_not_their_count() {
        use vcod_common::collision::ModelTri;
        let bytes = |top: f32, contents| {
            let tri = [Vec3::ZERO, Vec3::X * 64.0, Vec3::new(0.0, 64.0, top)];
            let tri = ModelTri {
                tri,
                contents,
                surface_flags: 0,
            };
            let mut c = CollisionWorld::build(&Default::default(), &[tri]);
            c.set_source(1);
            let dir = Path::new("cache");
            key_in(dir, Proof::Binary, &cache_key("mp_a"), &c)
                .unwrap()
                .bytes
        };
        assert_eq!(bytes(0.0, 1), bytes(0.0, 1));
        assert_ne!(bytes(8.0, 1), bytes(0.0, 1), "a taller model");
        assert_ne!(bytes(0.0, 3), bytes(0.0, 1), "another material");
    }

    #[test]
    fn a_stored_graph_loads_and_another_binary_s_does_not() {
        let dir = std::env::temp_dir().join(format!("vcod-navdisk-{}", std::process::id()));
        let k = key_in(&dir, Proof::Binary, &cache_key("mp_a"), &world(1)).unwrap();
        assert!(load(&k, MoveRules::Uo, None).is_none(), "nothing kept yet");
        store(&k, &graph());
        let back = load(&k, MoveRules::Uo, None).expect("kept");
        assert_eq!(encode(&back), encode(&graph()));
        // Another binary's key under the same name reads as a miss.
        let other = DiskKey {
            bytes: [&k.bytes[..4], &[0; 8], &k.bytes[12..]].concat(),
            path: k.path.clone(),
            room: k.room,
        };
        assert!(load(&other, MoveRules::Uo, None).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// By sources a graph outlives its binary, so the key holds the sources'
    /// hash and not the binary's.
    #[test]
    fn a_graph_kept_by_sources_is_keyed_on_them() {
        let dir = Path::new("cache");
        let k = |proof| key_in(dir, proof, &cache_key("mp_a"), &world(1)).unwrap();
        let (bin, src) = (k(Proof::Binary), k(Proof::Sources));
        assert_eq!(bin.bytes[4..12], exe_hash().unwrap().to_le_bytes());
        let sources = u64::from_str_radix(env!("VCOD_NAV_SOURCES"), 16).unwrap();
        assert_eq!(src.bytes[4..12], sources.to_le_bytes());
        assert_ne!(bin.path, src.path);
    }

    /// The graph code and what makes its inputs name nothing of this crate
    /// outside the hashed `nav_sources.rs` but the names below: a file they
    /// come to use goes in there, else a stale graph loads. It reads names,
    /// so an `impl NavGraph` or `impl World` in another file passes it.
    #[test]
    fn the_graph_code_uses_only_the_hashed_sources() {
        fn rust_files(p: &Path, out: &mut Vec<PathBuf>) {
            if p.is_dir() {
                for e in std::fs::read_dir(p).unwrap() {
                    rust_files(&e.unwrap().path(), out);
                }
            } else {
                out.push(p.into());
            }
        }
        let outside = [
            // In the key by value.
            "server::FRAME_MS",
            // The follower's, which walks a finished graph.
            "bots::Goal",
            "bots::team::Mates",
            // An entity's link box, no part of the map a graph is built over.
            "game::wire::link_box",
        ];
        let ours: Vec<&str> = (NAV_SOURCES.iter())
            .filter_map(|s| s.strip_prefix("src/"))
            .collect();
        let modules: Vec<String> = (ours.iter())
            .map(|s| s.trim_end_matches(".rs").replace('/', "::"))
            .collect();
        let hashed = |name: &str| {
            (modules.iter()).any(|m| {
                (name.strip_prefix(m.as_str()))
                    .is_some_and(|r| !r.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
            })
        };
        let src = Path::new(vcod_common::manifest_dir!()).join("src");
        let mut files = Vec::new();
        for s in &ours {
            rust_files(&src.join(s), &mut files);
        }
        assert!(files.len() > 12, "{files:?}");
        for f in files {
            // Under `nav/` a `super::` a module deep stays in the hashed
            // code; anywhere else the first one leaves it.
            let rel = f.strip_prefix(&src).unwrap();
            let deep = rel.starts_with("nav").then(|| rel.components().count());
            let up = "super::".repeat(deep.unwrap_or(1));
            let text = std::fs::read_to_string(&f).unwrap();
            let code = text.split("mod tests {").next().unwrap();
            for line in code.lines().filter(|l| !l.trim_start().starts_with("//")) {
                let at = || format!("{}: {}", rel.display(), line.trim());
                for (i, w) in line.match_indices("crate::") {
                    let name = &line[i + w.len()..];
                    assert!(
                        hashed(name) || outside.iter().any(|o| name.starts_with(o)),
                        "{} is not in nav_sources.rs",
                        at()
                    );
                }
                assert!(!line.contains(&up), "{} leaves the hashed code", at());
                for (i, _) in line.match_indices("vcod_") {
                    let name = &line[i..];
                    assert!(
                        // A column index's hasher: its order reaches no graph.
                        name.starts_with("vcod_common::") || name.starts_with("vcod_gsc::fxhash"),
                        "{} is a crate nav_sources.rs lacks",
                        at()
                    );
                }
            }
        }
    }

    #[test]
    fn a_directory_keeps_the_newest_graphs() {
        let dir = std::env::temp_dir().join(format!("vcod-navprune-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let t0 = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1 << 30);
        // e.tmp7 is a killed run's, the two after it another program's.
        for (i, name) in [
            "a.nav", "b.nav", "c.nav", "d.txt", "e.tmp7", "g.tmp", "h.tmpl",
        ]
        .iter()
        .enumerate()
        {
            let p = dir.join(name);
            std::fs::write(&p, [0; 10]).unwrap();
            let f = std::fs::File::options().append(true).open(p).unwrap();
            f.set_modified(t0 + std::time::Duration::from_secs(i as u64))
                .unwrap();
        }
        std::fs::write(dir.join("f.tmp8"), "being written").unwrap();
        let left = || {
            let mut left: Vec<_> = std::fs::read_dir(&dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            left.sort();
            left
        };
        let room = |files, bytes| Room { files, bytes };
        prune(&dir, room(2, u64::MAX));
        assert_eq!(
            left(),
            ["b.nav", "c.nav", "d.txt", "f.tmp8", "g.tmp", "h.tmpl"]
        );
        prune(&dir, room(2, 15));
        assert_eq!(left(), ["c.nav", "d.txt", "f.tmp8", "g.tmp", "h.tmpl"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
