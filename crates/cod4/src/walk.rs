//! The asset body walk: every body of a zone read as 1.7's `Load_*` stream functions read it, block
//! by block (`docs/research/cod4-fastfile.md` 9 and on). The walk keeps each block's position, as
//! `DB_SetStreamIndex` does, to resolve an offset token against what landed there and to hold the
//! final positions against the `XFile`'s `blockSize`.

use crate::anim::script_string;
use crate::assets::{AssetRef, Assets};
use crate::install::Install;
use crate::zone::{BLOCK_COUNT, Block, MAX_BLOCK_SIZE, Pointer, Zone, ZoneStream};
use anyhow::{Context, Result, bail, ensure};
use std::any::Any;
use std::collections::{BTreeMap, HashMap};
use std::io::BufRead;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
pub use vcod_common::bytes::{f32_at, i16_at, i32_at, u16_at, u32_at, vec3_at};

/// Which bulk arrays the walk keeps as raw bytes beyond names and headers, each more than the one
/// before. The others are read and dropped. A reader names the least walk that keeps its array.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Keep {
    #[default]
    None,
    /// What the clip map is built of.
    Collision,
    /// Vertices, indices, pixels, samples and the rest too.
    All,
}

/// Where the walk left each block.
#[derive(Clone, Debug, Default)]
pub struct WalkStats {
    /// Each block's position after the last body.
    pub end: [u32; BLOCK_COUNT],
    /// Each block's highest position: [`Block::Temp`] rewinds on every
    /// pop, so its size is this, not its end (and the linker counts the
    /// 16-byte `XAssetList` in it besides).
    pub peak: [u32; BLOCK_COUNT],
    /// Offset tokens that named nothing the walk recorded, by what the
    /// slot held.
    pub unresolved: HashMap<&'static str, u32>,
    /// Offset tokens into the middle of data another struct's array holds
    /// (a leaf brush node's list into the map's leaf brushes): copied
    /// when the walk kept that array, else only found.
    pub into_arrays: u32,
    /// The bytes of the data offset tokens named again, which the walk or
    /// its reader copies for each: at most [`MAX_COPIED`].
    pub copied: u64,
}

/// What a zone's offset tokens, its references to assets and its script string indices may name
/// again: the blocks bound what is read, not how often a slot of 2 or 4 bytes copies it. The stock
/// zone with the most, common_mp, reaches 52 MB.
pub(crate) const MAX_COPIED: u64 = 320 << 20;

/// A walked zone: its assets, listed and inline, and the block positions.
#[derive(Clone, Default)]
pub struct Walked<A = Assets> {
    pub assets: A,
    /// One per list entry: the asset its header slot holds, `None` for the
    /// loader-less types.
    pub list: Vec<Option<AssetRef>>,
    pub stats: WalkStats,
}

/// A zone file's walk ([`walk_file`]).
pub type WalkedFile = Walked<Arc<Assets>>;

/// The zone file at `path`, walked. A test run walks the zones its tests
/// share once a process ([`crate::testing::shared_walk`]).
pub fn walk_file(path: &Path, keep: Keep) -> Result<WalkedFile> {
    let read = || {
        let zone = Zone::open_path(path)?;
        let w = walk(zone, keep).with_context(|| path.display().to_string())?;
        Ok(Walked {
            assets: Arc::new(w.assets),
            list: w.list,
            stats: w.stats,
        })
    };
    #[cfg(any(test, feature = "testing"))]
    return crate::testing::shared_walk(path, keep, read);
    #[cfg(not(any(test, feature = "testing")))]
    read()
}

/// The assets of `install`'s `zones` (`mod` is the `fs_game`'s), in order,
/// walked side by side, `keep` naming what of each.
pub fn walk_zones(
    install: &Install,
    zones: &[&str],
    keep: impl Fn(&str) -> Keep + Sync,
) -> Result<Vec<Arc<Assets>>> {
    let walked = vcod_common::laps::par_map(zones, |name| {
        let path = install.zone_path("english", name)?;
        Ok(walk_file(&path, keep(name))?.assets)
    });
    walked.into_iter().collect()
}

/// Walks every asset body of `zone`, then inflates the rest and checks
/// that nothing follows the last body.
pub fn walk<R: BufRead>(mut zone: Zone<R>, keep: Keep) -> Result<Walked> {
    let entries = zone.assets.clone();
    let strings = zone.script_strings.clone();
    let vpos = zone.virtual_pos();
    let limit = zone.header.block_size;
    let mut w = W::new(zone.stream(), keep, vpos, limit);
    w.out.script_strings = strings;
    // The asset array sits at the end of the list in the virtual block;
    // each header slot is an alias later tokens may name.
    let array = vpos - 8 * entries.len() as u32;
    w.push(Block::Virtual);
    let mut list = Vec::with_capacity(entries.len());
    for (i, a) in entries.iter().enumerate() {
        let slot = addr(Block::Virtual, array + 8 * i as u32 + 4);
        let r = crate::assets::load_header(&mut w, a.kind, a.header, slot)
            .with_context(|| format!("asset {i} ({})", a.kind.name()))?;
        list.push(r);
    }
    w.pop()?;
    ensure!(w.stack.is_empty(), "block stack left {:?}", w.stack);
    let mut stats = std::mem::take(&mut w.stats);
    stats.end = w.pos;
    stats.peak = w.peak;
    let body_end = w.s.pos();
    let assets = std::mem::take(&mut w.out);
    drop(w);
    let len = zone.finish()?;
    ensure!(
        len == body_end,
        "last body ends at {body_end:#x}, stream at {len:#x}"
    );
    Ok(Walked {
        assets,
        list,
        stats,
    })
}

/// A packed `block << 28 | offset` address, as offset tokens carry them.
pub fn addr(block: Block, offset: u32) -> u32 {
    (block as u32) << 28 | offset
}

/// The byte size of `parts` multiplied (an element size and the counts a
/// zone gives), refused when it overflows.
pub fn product(parts: &[usize]) -> Result<usize> {
    parts
        .iter()
        .try_fold(1usize, |a, &b| a.checked_mul(b))
        .with_context(|| format!("array size {parts:?} overflows"))
}

/// Refuses `n` records of a kind past `max`, which every stock zone stays well under
/// (cod4-fastfile.md 11.2).
pub(crate) fn limit(what: &str, n: usize, max: usize) -> Result<usize> {
    ensure!(n <= max, "{n} {what}, past {max}");
    Ok(n)
}

pub fn u16s(b: &[u8]) -> Vec<u16> {
    b.as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect()
}

/// A struct as loaded: its bytes and where they landed.
pub struct S {
    pub at: u32,
    pub b: Vec<u8>,
}

impl S {
    #[inline]
    pub fn u8(&self, o: usize) -> u8 {
        self.b[o]
    }
    pub fn i8(&self, o: usize) -> i8 {
        self.b[o] as i8
    }
    #[inline]
    pub fn u16(&self, o: usize) -> u16 {
        u16_at(&self.b, o)
    }
    pub fn i16(&self, o: usize) -> i16 {
        i16_at(&self.b, o)
    }
    #[inline]
    pub fn u32(&self, o: usize) -> u32 {
        u32_at(&self.b, o)
    }
    #[inline]
    pub fn i32(&self, o: usize) -> i32 {
        i32_at(&self.b, o)
    }
    #[inline]
    pub fn f32(&self, o: usize) -> f32 {
        f32_at(&self.b, o)
    }
    pub fn vec3(&self, o: usize) -> [f32; 3] {
        vec3_at(&self.b, o)
    }
    #[inline]
    pub fn ptr(&self, o: usize) -> Pointer {
        Pointer::from_token(self.u32(o))
    }
    /// The address of the field at `o`, for slots later tokens may name.
    #[inline]
    pub fn slot(&self, o: usize) -> u32 {
        self.at + o as u32
    }
    /// The `len` bytes at `o` as their own struct (an array element or an
    /// embedded member).
    pub fn sub(&self, o: usize, len: usize) -> S {
        S {
            at: self.at + o as u32,
            b: self.b[o..o + len].to_vec(),
        }
    }
    /// Element `i` of an array of `size`-byte structs.
    pub fn elem(&self, i: usize, size: usize) -> S {
        self.sub(i * size, size)
    }
    pub fn len(&self) -> usize {
        self.b.len()
    }
    pub fn is_empty(&self) -> bool {
        self.b.is_empty()
    }
}

/// How a pointer slot's data is reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Follow {
    Null,
    /// The data follows; the current block is already aligned for it.
    Inline,
    /// Data already loaded, at this packed address.
    At(u32),
}

#[derive(Debug)]
struct Frame {
    block: Block,
    saved: u32,
}

/// A shared sub-struct and the bytes it was read from.
struct Kept {
    value: Box<dyn Any>,
    weight: u64,
}

/// What landed in each block, by offset. Offsets only rise, but for the temp
/// block's after a pop: what lands there drops everything from its start on.
struct Landed<T>([Vec<(u32, T)>; BLOCK_COUNT]);

impl<T> Landed<T> {
    fn new() -> Self {
        Self(std::array::from_fn(|_| Vec::new()))
    }

    fn insert(&mut self, at: u32, v: T) {
        let (block, offset) = (at >> 28, at & MAX_BLOCK_SIZE);
        let list = &mut self.0[block as usize];
        while list.last().is_some_and(|l| l.0 >= offset) {
            list.pop();
        }
        list.push((offset, v));
    }

    /// How far `a` lies past the last thing that landed at or before it in
    /// its block, and that thing.
    fn before(&self, a: u32) -> Option<(u32, &T)> {
        let offset = a & MAX_BLOCK_SIZE;
        let list = self.0.get((a >> 28) as usize)?;
        let (start, v) = &list[list.partition_point(|l| l.0 <= offset).checked_sub(1)?];
        Some((offset - start, v))
    }

    fn at(&self, a: u32) -> Option<&T> {
        self.before(a).filter(|b| b.0 == 0).map(|b| b.1)
    }
}

/// The walk's state: the stream, the block positions and stack, and what
/// has landed where.
pub struct W<'z, R: BufRead> {
    s: &'z mut ZoneStream<R>,
    pos: [u32; BLOCK_COUNT],
    peak: [u32; BLOCK_COUNT],
    /// The `XFile`'s `blockSize`: no block's position passes its own.
    limit: [u32; BLOCK_COUNT],
    stack: Vec<Frame>,
    keep: Keep,
    /// Pointer slots (and alias slots) holding an asset, by address:
    /// what `DB_ConvertOffsetToAlias` would read there.
    slots: HashMap<u32, AssetRef>,
    /// Assets by the address their struct landed at, for the types whose
    /// handles are plain pointers.
    objects: HashMap<u32, AssetRef>,
    /// Inline strings by address: where each lies in `text`.
    strings: Landed<Range<usize>>,
    text: String,
    /// Every loaded struct and array, start to length, so an offset token
    /// can be checked to land inside real data, and what
    /// [`Self::weighed`] read as it began.
    spans: Landed<(u32, u32)>,
    /// The bytes claimed off every block so far, and of what
    /// [`Self::weighed`] counts, those of whole assets.
    claimed: u64,
    in_assets: u64,
    /// Shared sub-structs (a texture table, a technique) by kind and
    /// address, for offset tokens that name one.
    memo: HashMap<(&'static str, u32), Kept>,
    /// Kept [`Self::shared`] data and [`Self::pool`] arrays by kind and
    /// start, the asset's own buffers: an offset token to one's start
    /// shares it, one into its middle copies the bytes.
    pools: HashMap<&'static str, BTreeMap<u32, Arc<[u8]>>>,
    scratch: Vec<u8>,
    pub out: Assets,
    pub stats: WalkStats,
}

impl<'z, R: BufRead> W<'z, R> {
    fn new(
        s: &'z mut ZoneStream<R>,
        keep: Keep,
        virtual_pos: u32,
        limit: [u32; BLOCK_COUNT],
    ) -> Self {
        // DB_InitStreams starts every block at 0; the list itself went to
        // a static, not the temp block.
        let mut pos = [0; BLOCK_COUNT];
        pos[Block::Virtual as usize] = virtual_pos;
        Self {
            s,
            pos,
            peak: pos,
            limit,
            stack: Vec::new(),
            keep,
            slots: HashMap::new(),
            objects: HashMap::new(),
            strings: Landed::new(),
            text: String::new(),
            spans: Landed::new(),
            claimed: 0,
            in_assets: 0,
            memo: HashMap::new(),
            pools: HashMap::new(),
            scratch: Vec::new(),
            out: Assets::default(),
            stats: WalkStats::default(),
        }
    }

    /// Whether the walk keeps an array that `least` and every fuller walk keep.
    pub fn keeps(&self, least: Keep) -> bool {
        self.keep >= least
    }

    fn block(&self) -> Result<Block> {
        Ok(self.stack.last().context("no block pushed")?.block)
    }

    /// `DB_PushStreamPos`.
    pub fn push(&mut self, block: Block) {
        let saved = self.pos[block as usize];
        self.stack.push(Frame { block, saved });
    }

    /// `DB_PopStreamPos`: only [`Block::Temp`]'s position rewinds.
    pub fn pop(&mut self) -> Result<()> {
        let f = self.stack.pop().context("block stack underflow")?;
        if f.block == Block::Temp {
            self.pos[Block::Temp as usize] = f.saved;
        }
        Ok(())
    }

    /// `DB_AllocStreamPos(a - 1)` in the current block.
    pub fn align(&mut self, a: u32) -> Result<()> {
        let b = self.block()? as usize;
        self.pos[b] = (self.pos[b] + a - 1) & !(a - 1);
        Ok(())
    }

    /// The packed address the current block's next byte lands at.
    pub fn here(&self) -> Result<u32> {
        let b = self.block()?;
        Ok(addr(b, self.pos[b as usize]))
    }

    /// Moves the current block's position `n` bytes on, refused past the
    /// block's `blockSize`. Every caller claims its bytes here before it
    /// allocates or reads them.
    fn advance(&mut self, n: usize) -> Result<Block> {
        let b = self.block()?;
        let i = b as usize;
        let (pos, limit) = (self.pos[i], self.limit[i]);
        self.pos[i] = u32::try_from(n)
            .ok()
            .and_then(|n| pos.checked_add(n))
            .filter(|&end| end <= limit)
            .with_context(|| {
                format!("{n} bytes at {b:?} {pos:#x} pass the block's size {limit:#x}")
            })?;
        self.peak[i] = self.peak[i].max(self.pos[i]);
        self.claimed += n as u64;
        Ok(b)
    }

    /// Counts `n` bytes that the zone names again.
    pub fn charge(&mut self, n: u64) -> Result<()> {
        self.stats.copied = self.stats.copied.saturating_add(n);
        ensure!(
            self.stats.copied <= MAX_COPIED,
            "offsets name the same data again and again, past {MAX_COPIED} bytes"
        );
        Ok(())
    }

    /// Charges a copy of the script string behind each of `ids`.
    pub fn charge_script_strings(&mut self, ids: &[u16]) -> Result<()> {
        let copy = |&i: &u16| size_of::<String>() + script_string(&self.out, i).len();
        self.charge(ids.iter().map(copy).sum::<usize>() as u64)
    }

    /// The bytes read and named again so far, but for those of assets: a
    /// struct holds an asset by its id. At most 3 GB: the blocks, the stream
    /// and the copies are each held to one.
    fn weighed(&self) -> u32 {
        (self.claimed + self.stats.copied - self.in_assets) as u32
    }

    /// `Load_Stream(true, ...)`: `n` bytes into the current block. The
    /// runtime block is zero-filled and reads nothing.
    fn read(&mut self, n: usize) -> Result<Vec<u8>> {
        Ok(match self.advance(n)? {
            Block::Runtime => vec![0; n],
            Block::LargeRuntime | Block::PhysicalRuntime => {
                bail!("deferred block data (no stock zone has any)")
            }
            _ => self.s.read_vec(n)?,
        })
    }

    /// Records the `n` bytes about to land at the current position as a
    /// span an offset token may point into.
    fn note_span(&mut self, n: usize) -> Result<()> {
        if n > 0 {
            let at = self.here()?;
            self.spans.insert(at, (n as u32, self.weighed()));
        }
        Ok(())
    }

    /// Loads a `size`-byte struct at the current (already aligned)
    /// position.
    pub fn load(&mut self, size: usize) -> Result<S> {
        let at = self.here()?;
        self.note_span(size)?;
        let b = self.read(size)?;
        Ok(S { at, b })
    }

    /// Aligns, then loads `size` bytes: `AllocLoad_*` and `Load_Stream`.
    pub fn load_at(&mut self, align: u32, size: usize) -> Result<S> {
        self.align(align)?;
        self.load(size)
    }

    /// Bulk data: aligned, then `n` bytes, dropped by a walk under `least`.
    pub fn bulk(&mut self, least: Keep, align: u32, n: usize) -> Result<Option<Vec<u8>>> {
        if self.keeps(least) {
            return self.bytes(align, n).map(Some);
        }
        self.skip(align, n)?;
        Ok(None)
    }

    /// [`Self::bulk`] that no walk keeps.
    pub fn skip(&mut self, align: u32, n: usize) -> Result<()> {
        self.align(align)?;
        self.note_span(n)?;
        match self.advance(n)? {
            Block::Runtime => {}
            Block::LargeRuntime | Block::PhysicalRuntime => {
                bail!("deferred block data (no stock zone has any)")
            }
            _ => {
                let mut left = n;
                let mut scratch = std::mem::take(&mut self.scratch);
                scratch.resize(n.min(1 << 16), 0);
                while left > 0 {
                    let k = left.min(scratch.len());
                    self.s.read_bytes(&mut scratch[..k])?;
                    left -= k;
                }
                self.scratch = scratch;
            }
        }
        Ok(())
    }

    /// `n` bytes of [`Block::Runtime`] space: claimed, never allocated.
    pub fn reserve(&mut self, align: u32, n: usize) -> Result<()> {
        ensure!(self.block()? == Block::Runtime, "reserve outside block 1");
        self.align(align)?;
        self.note_span(n)?;
        self.advance(n)?;
        Ok(())
    }

    /// Data a slot may share with an earlier struct: `n` bytes inline at `align`, or a copy of the
    /// pooled `kind` data an offset token names. A walk under `least` drops the data, and an offset
    /// to dropped data reads `None`.
    pub fn shared(
        &mut self,
        p: Pointer,
        align: u32,
        n: usize,
        kind: &'static str,
        least: Keep,
    ) -> Result<Option<Arc<[u8]>>> {
        Ok(self.shared_at(p, align, n, kind, least)?.1)
    }

    /// [`Self::shared`], with the packed address the data sits at (0 for a
    /// null slot).
    pub fn shared_at(
        &mut self,
        p: Pointer,
        align: u32,
        n: usize,
        kind: &'static str,
        least: Keep,
    ) -> Result<(u32, Option<Arc<[u8]>>)> {
        Ok(match self.follow(p, align)? {
            Follow::Null => (0, None),
            Follow::Inline => {
                let at = self.here()?;
                if self.keeps(least) {
                    let b: Arc<[u8]> = self.bytes(1, n)?.into();
                    self.pool(kind, at, b.clone());
                    (at, Some(b))
                } else {
                    self.bulk(least, 1, n)?;
                    (at, None)
                }
            }
            Follow::At(a) => {
                if let Some(b) = self.pooled(kind, a, n) {
                    self.charge(n as u64)?;
                    return Ok((a, Some(b)));
                }
                // Data another struct's array holds (a leaf's brushes into
                // the map's leaf brush list) that the walk did not keep.
                if self.in_span(a) {
                    self.stats.into_arrays += 1;
                } else {
                    self.unresolved(kind);
                }
                (a, None)
            }
        })
    }

    /// Records `b`, loaded at `at`, as `kind` data a later offset token
    /// may name the start or the middle of ([`Self::shared`]).
    pub fn pool(&mut self, kind: &'static str, at: u32, b: Arc<[u8]>) {
        self.pools.entry(kind).or_default().insert(at, b);
    }

    /// The `n` bytes at `a` inside pooled `kind` data, counting a token
    /// into the middle of an array in [`WalkStats::into_arrays`].
    fn pooled(&mut self, kind: &'static str, a: u32, n: usize) -> Option<Arc<[u8]>> {
        let (&start, b) = self.pools.get(kind)?.range(..=a).next_back()?;
        let o = (a - start) as usize;
        if o == 0 && n == b.len() {
            return Some(b.clone());
        }
        let out = b.get(o..o + n)?.into();
        if o > 0 {
            self.stats.into_arrays += 1;
        }
        Some(out)
    }

    /// Whether `a` lies in a loaded span.
    fn in_span(&self, a: u32) -> bool {
        self.spans.before(a).is_some_and(|(o, &(len, _))| o < len)
    }

    /// [`Self::bulk`]'s bytes kept by every walk: what a small array the server
    /// needs from every zone reads (an xmodel's collision triangles).
    pub fn bytes(&mut self, align: u32, n: usize) -> Result<Vec<u8>> {
        self.align(align)?;
        self.note_span(n)?;
        self.read(n)
    }

    /// The slot's data: inline (the block aligned to `align` for it), at
    /// an earlier address, or absent. A -2 token on a slot that is not an
    /// asset handle is refused.
    pub fn follow(&mut self, p: Pointer, align: u32) -> Result<Follow> {
        Ok(match p {
            Pointer::Null => Follow::Null,
            Pointer::Inline => {
                self.align(align)?;
                Follow::Inline
            }
            Pointer::InlineShared => bail!("-2 token on a plain pointer"),
            Pointer::Offset { block, offset } => Follow::At((block as u32) << 28 | offset),
        })
    }

    /// Whether the slot is followed inline; a slot retail only tests for
    /// null (no offset path) reads any other value as inline too.
    pub fn inline_only(&mut self, p: Pointer, align: u32) -> Result<bool> {
        if p == Pointer::Null {
            return Ok(false);
        }
        self.align(align)?;
        Ok(true)
    }

    /// `Load_XString`: a NUL-terminated string at alignment 1, or one
    /// already loaded.
    pub fn xstring(&mut self, p: Pointer) -> Result<Option<String>> {
        match self.follow(p, 1)? {
            Follow::Null => Ok(None),
            Follow::Inline => {
                let at = self.here()?;
                let b = self.block()? as usize;
                let room = self.limit[b].saturating_sub(self.pos[b]);
                let bytes = self.s.read_cstr(u64::from(room.saturating_sub(1)))?;
                self.advance(bytes.len() + 1)?;
                let s = match bytes.is_ascii() {
                    true => String::from_utf8(bytes)?,
                    false => vcod_common::text::latin1(&bytes),
                };
                let start = self.text.len();
                self.text.push_str(&s);
                self.strings.insert(at, start..self.text.len());
                Ok(Some(s))
            }
            Follow::At(a) => {
                let s = self.strings.at(a).map(|r| self.text[r.clone()].to_owned());
                match &s {
                    Some(s) => self.charge((s.len() + size_of::<String>()) as u64)?,
                    None => self.unresolved("string"),
                }
                Ok(s)
            }
        }
    }

    /// `Load_XStringArray`: `n` string slots loaded at once, then each
    /// string.
    pub fn xstring_array(&mut self, align: u32, n: usize) -> Result<Vec<Option<String>>> {
        let slots = self.load_at(align, 4 * n)?;
        self.xstrings_in(&slots, 0, n)
    }

    /// The `n` string slots at `o` of an already loaded struct.
    pub fn xstrings_in(&mut self, s: &S, o: usize, n: usize) -> Result<Vec<Option<String>>> {
        (0..n).map(|i| self.xstring(s.ptr(o + 4 * i))).collect()
    }

    /// Counts an offset token under `what` that named nothing loaded;
    /// `zone_census` and `Map::load` require the count empty.
    pub fn unresolved(&mut self, what: &'static str) {
        *self.stats.unresolved.entry(what).or_default() += 1;
    }

    /// An asset handle (`Load_*Ptr`) at `slot`, charged the asset's name ([`Assets::copied_name`]).
    /// `temp` pushes [`Block::Temp`] around it, a -2 token reserves the alias slot first. An offset
    /// names that slot (`DB_ConvertOffsetToAlias`) or, without `alias`, the struct's address.
    pub fn handle(
        &mut self,
        p: Pointer,
        slot: u32,
        how: Handle,
        what: &'static str,
        load: impl FnOnce(&mut Self) -> Result<AssetRef>,
    ) -> Result<Option<AssetRef>> {
        if how.temp {
            self.push(Block::Temp);
        }
        let r = match p {
            Pointer::Null => None,
            Pointer::Inline | Pointer::InlineShared => {
                ensure!(
                    p == Pointer::Inline || how.insert,
                    "-2 token on a {what} handle"
                );
                self.align(4)?;
                let alias = (p == Pointer::InlineShared)
                    .then(|| self.alias_slot())
                    .transpose()?;
                let at = self.here()?;
                let before = self.weighed();
                let r = load(self)?;
                self.in_assets += u64::from(self.weighed() - before);
                self.objects.insert(at, r);
                if let Some(a) = alias {
                    self.slots.insert(a, r);
                }
                Some(r)
            }
            Pointer::Offset { block, offset } => {
                let a = (block as u32) << 28 | offset;
                let found = if how.alias {
                    self.slots.get(&a)
                } else {
                    self.objects.get(&a)
                };
                match found.copied() {
                    Some(r) => Some(r),
                    None => {
                        self.unresolved(what);
                        None
                    }
                }
            }
        };
        if how.temp {
            self.pop()?;
        }
        if let Some(r) = r {
            self.slots.insert(slot, r);
            self.charge(self.out.copied_name(r).len() as u64)?;
        }
        Ok(r)
    }

    /// Records `v` as the `kind` struct loaded at `at`, up to here.
    pub fn remember<T: Any>(&mut self, kind: &'static str, at: u32, v: T) {
        self.remember_as(kind, at, at, v);
    }

    /// [`Self::remember`] under the address `key`, which offset tokens name.
    pub fn remember_as<T: Any>(&mut self, kind: &'static str, key: u32, at: u32, v: T) {
        let begun = self.spans.at(at).map(|&(_, begun)| begun);
        let weight = begun.map_or(0, |b| u64::from(self.weighed() - b));
        let value = Box::new(v);
        self.memo.insert((kind, key), Kept { value, weight });
    }

    /// A copy of the `kind` struct recorded at `at`, charged with all it was
    /// read from; counted as unresolved when there is none.
    pub fn recall<T: Any + Clone>(&mut self, kind: &'static str, at: u32) -> Result<Option<T>> {
        let kept = self.memo.get(&(kind, at));
        let weight = kept.map_or(0, |k| k.weight);
        let v = kept.and_then(|k| k.value.downcast_ref::<T>()).cloned();
        self.charge(weight)?;
        if v.is_none() {
            self.unresolved(kind);
        }
        Ok(v)
    }

    /// `DB_InsertPointer`: a 4-byte alias slot in [`Block::Virtual`].
    pub fn alias_slot(&mut self) -> Result<u32> {
        self.push(Block::Virtual);
        self.align(4)?;
        let a = self.here()?;
        self.advance(4)?;
        self.pop()?;
        Ok(a)
    }
}

/// How a type's `Load_*Ptr` treats its handle.
#[derive(Clone, Copy, Debug)]
pub struct Handle {
    /// Pushes [`Block::Temp`] around the body.
    pub temp: bool,
    /// Accepts -2 (inserts an alias slot).
    pub insert: bool,
    /// An offset names an alias slot (`DB_ConvertOffsetToAlias`) rather
    /// than the struct (`DB_ConvertOffsetToPointer`).
    pub alias: bool,
}

impl Handle {
    /// The reusable asset types: temp, insert, alias.
    pub const ASSET: Handle = Handle {
        temp: true,
        insert: true,
        alias: true,
    };
    /// A plain pointer to a struct loaded in the current block.
    pub const PLAIN: Handle = Handle {
        temp: false,
        insert: false,
        alias: false,
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::AssetRef;
    use crate::testing::{deflated, fastfile, le};

    const LOCAL_BLOCKS: [u32; 9] = [28, 0, 0, 0, 40, 0, 0, 0, 0];

    /// A rawfile inline, a localize entry inline behind an alias slot, and
    /// a second localize header naming that slot.
    fn localize_body() -> Vec<u8> {
        const INLINE: u32 = u32::MAX;
        let alias = (4 << 28 | 32) + 1;
        let mut body = le(&[0, 0, 3, INLINE]);
        body.extend(le(&[0x1F, INLINE, 0x16, INLINE - 1, 0x16, alias]));
        body.extend(le(&[INLINE, 3, INLINE]));
        body.extend(b"a\0xyz\0");
        body.extend(le(&[INLINE, INLINE]));
        body.extend(b"v\0n\0");
        body
    }

    fn zone() -> Vec<u8> {
        fastfile(&LOCAL_BLOCKS, &localize_body())
    }

    /// A fastfile whose XFile claims `size` bytes, `extra` inflated after `body`.
    fn ff_sized(size: u32, blocks: &[u32; 9], body: &[u8], extra: &[u8]) -> Vec<u8> {
        let mut inflated = le(&[size, 0]);
        inflated.extend(le(blocks));
        inflated.extend(body);
        inflated.extend(extra);
        deflated(&inflated)
    }

    /// One rawfile: a `name_len`-byte name and `data` under a header
    /// claiming `len` bytes.
    fn raw_file(name_len: usize, len: u32, data: &[u8]) -> Vec<u8> {
        const INLINE: u32 = u32::MAX;
        let mut body = le(&[0, 0, 1, INLINE, 0x1F, INLINE]);
        body.extend(le(&[INLINE, len, INLINE]));
        body.extend(std::iter::repeat_n(b'a', name_len));
        body.push(0);
        body.extend(data);
        body
    }

    fn walk_err(data: &[u8]) -> String {
        match Zone::open(data).and_then(|z| walk(z, Keep::All)) {
            Ok(_) => panic!("walked"),
            Err(e) => format!("{e:#}"),
        }
    }

    const BLOCKS: [u32; 9] = [64, 0, 0, 0, 1024, 0, 0, 0, 0];

    #[test]
    fn a_count_past_its_block_is_refused_before_allocating() {
        // 4 GiB of rawfile under a 1 KiB virtual block.
        let e = walk_err(&fastfile(&BLOCKS, &raw_file(1, u32::MAX - 1, b"xy\0")));
        assert!(e.contains("pass the block's size"), "{e}");
        walk(
            Zone::open(&fastfile(&BLOCKS, &raw_file(1, 2, b"xy\0"))[..]).unwrap(),
            Keep::All,
        )
        .unwrap();
    }

    #[test]
    fn a_string_longer_than_its_block_is_refused() {
        let e = walk_err(&fastfile(&BLOCKS, &raw_file(4096, 0, b"\0")));
        assert!(e.contains("no NUL"), "{e}");
    }

    #[test]
    fn inflated_data_past_the_xfile_size_is_refused() {
        let e = walk_err(&{
            let body = raw_file(1, 2, b"xy\0");
            ff_sized(body.len() as u32, &BLOCKS, &body, &[0; 4096])
        });
        assert!(e.contains("past the XFile size"), "{e}");
    }

    #[test]
    fn oversized_headers_are_refused() {
        let body = raw_file(1, 2, b"xy\0");
        let mut blocks = BLOCKS;
        blocks[7] = 1 << 28;
        assert!(walk_err(&fastfile(&blocks, &body)).contains("block 7 size"));
        let blocks = [MAX_BLOCK_SIZE; 9];
        assert!(walk_err(&fastfile(&blocks, &body)).contains("blocks total"));
        let e = walk_err(&ff_sized(u32::MAX, &BLOCKS, &body, &[]));
        assert!(e.contains("XFile size"), "{e}");
    }

    /// A string table whose first cell holds a string of `len` bytes and
    /// whose other cells all name it again.
    fn table(cells: u32, len: usize) -> Vec<u8> {
        const INLINE: u32 = u32::MAX;
        // the list's one entry, the table, its name aligned, the cells
        let at = 8 + 16 + 4 + 4 * cells;
        let mut body = le(&[0, 0, 1, INLINE, 0x20, INLINE]);
        body.extend(le(&[INLINE, 1, cells, INLINE]));
        body.extend(b"t\0");
        body.extend(le(&[INLINE]));
        body.extend(le(&vec![(4 << 28 | at) + 1; cells as usize - 1]));
        body.extend(std::iter::repeat_n(b'x', len));
        body.push(0);
        fastfile(&[64, 0, 0, 0, 1 << 20, 0, 0, 0, 0], &body)
    }

    /// `count` xanims whose 255 bones are all the script string `name`, or
    /// with `slots` as many slots of the script string list that name it.
    fn script_names(slots: u32, count: u32, name: &[u8]) -> Vec<u8> {
        const INLINE: u32 = u32::MAX;
        let mut z = Bodies::default();
        z.add(4, &le(&[INLINE]));
        z.add(
            4,
            &le(&vec![
                addr(Block::Virtual, 4 * slots + 4) + 1;
                slots as usize
            ]),
        );
        z.add(1, &[name, &[0]].concat());
        z.add(4, &le(&[2, INLINE].repeat(count as usize)));
        for _ in 0..count {
            z.bytes
                .extend(record(0x58, &[(0, INLINE), (24, 255 << 24), (48, INLINE)]));
            z.add(1, b"a\0");
            z.add(2, &[0; 2 * 255]);
        }
        let head = le(&[slots + 1, INLINE, count, INLINE]);
        fastfile(
            &[0x1000, 0, 0, 0, 1 << 26, 0, 0, 0, 0],
            &[head, z.bytes].concat(),
        )
    }

    #[test]
    fn a_string_named_over_and_over_is_refused() {
        let walked = |data: &[u8]| walk(Zone::open(data).unwrap(), Keep::None);
        let w = walked(&table(100, 1000)).unwrap();
        assert!(w.stats.unresolved.is_empty(), "{:?}", w.stats.unresolved);
        assert!(
            w.assets.string_tables[0]
                .values
                .iter()
                .flatten()
                .all(|v| v.len() == 1000)
        );
        assert_eq!(w.stats.copied, 99 * (1000 + size_of::<String>() as u64));
        let long = [b'x'; 65_000];
        let map = |models, name: &[u8]| {
            let blocks = [0x1000, 1 << 26, 0, 0, 1 << 26, 0, 0, 0x1000, 0x1000];
            fastfile(&blocks, &map_bodies(models, name))
        };
        let unnamed = {
            let mut z = Bodies::default();
            z.bytes.extend(le(&[0, 0, 1, u32::MAX, 7, u32::MAX]));
            z.bytes.extend(le(&[u32::MAX, u32::MAX, 100_000]));
            z.at = 8;
            z.add(1, &[&long[..], &[0]].concat());
            z.add(4, &vec![0; 0x5C * 100_000]);
            fastfile(&[0x1000, 0, 0, 0, 1 << 26, 0, 0, 0, 0], &z.bytes)
        };
        let shared = |lists: usize| {
            let mut z = Bodies::default();
            z.bytes.extend(le(&[0, 0, lists as u32, u32::MAX]));
            z.add(4, &le(&[7, u32::MAX].repeat(lists)));
            z.bytes.extend(le(&[0, u32::MAX, 730]));
            let array = z.add(4, &vec![0; 0x5C * 730]);
            for _ in 1..lists {
                z.bytes.extend(le(&[0, array, 730]));
            }
            fastfile(&[0x1000, 0, 0, 0, 1 << 20, 0, 0, 0, 0], &z.bytes)
        };
        assert_eq!(
            walked(&shared(3)).unwrap().assets.sounds[2].aliases.len(),
            730
        );
        walked(&script_names(2, 2, b"tag_origin")).unwrap();
        let w = walked(&map(3, b"crate")).unwrap();
        assert_eq!(w.assets.gfx_worlds[0].static_models.len(), 3);
        for (what, zone) in [
            ("cells", table(60_000, 65_000)),
            ("static models", map(100_000, &long)),
            ("script string slots", script_names(17_000, 0, &long)),
            ("bone names", script_names(0, 100, &long)),
            ("aliases without a name", unnamed),
            ("aliases many lists share", shared(2000)),
        ] {
            let e = walk_err(&zone);
            assert!(e.contains("again and again"), "{what}: {e}");
        }
    }

    #[test]
    fn a_recalled_struct_is_charged_what_it_was_read_from() {
        let data = zone();
        let mut z = Zone::open(&data[..]).unwrap();
        let limit = [1 << 20; BLOCK_COUNT];
        let mut w = W::new(z.stream(), Keep::None, 0, limit);
        w.push(Block::Runtime);
        let at = w.here().unwrap();
        w.load(100).unwrap();
        w.charge(7).unwrap();
        let slot = addr(Block::Virtual, 0);
        w.handle(Pointer::Inline, slot, Handle::PLAIN, "asset", |w| {
            w.load(1000)?;
            Ok(AssetRef::RawFile(crate::assets::Id::new(0)))
        })
        .unwrap();
        w.remember("table", at, 5u8);
        assert_eq!(w.recall::<u8>("table", at).unwrap(), Some(5));
        assert_eq!(w.stats.copied, 7 + 107);
        for sizes in [[4, 8], [2, 2]] {
            w.push(Block::Temp);
            for n in sizes {
                w.load(n).unwrap();
            }
            w.pop().unwrap();
        }
        assert!(
            w.in_span(3) && !w.in_span(4),
            "a rewound temp block's spans"
        );
    }

    #[test]
    fn walks_blocks_and_resolves_alias_slots() {
        let data = zone();
        let w = walk(Zone::open(&data[..]).unwrap(), Keep::None).unwrap();
        assert_eq!(w.assets.raw_files[0].name, "a");
        assert_eq!(w.assets.raw_files[0].data, b"xyz");
        assert_eq!(w.assets.localize.len(), 1);
        assert_eq!(w.assets.localize[0].value.as_deref(), Some("v"));
        assert!(matches!(w.list[1], Some(AssetRef::Localize(_))));
        assert_eq!(w.list[2], w.list[1]);
        // The list's 24 bytes, the strings, the alias slot at 32.
        assert_eq!(w.stats.end[Block::Virtual as usize], 40);
        assert_eq!(w.stats.peak[Block::Temp as usize], 12);
        assert_eq!(w.stats.end[Block::Temp as usize], 0);
        assert!(w.stats.unresolved.is_empty());
    }

    #[test]
    fn a_zone_with_more_assets_than_a_pool_is_refused() {
        let zone = |tables: usize| {
            let mut body = le(&[0, 0, tables as u32, u32::MAX]);
            body.extend(le(&[0x20, u32::MAX].repeat(tables)));
            body.extend(vec![0; 16 * tables]);
            fastfile(&[64, 0, 0, 0, 1 << 14, 0, 0, 0, 0], &body)
        };
        let data = zone(200);
        let w = walk(Zone::open(&data[..]).unwrap(), Keep::None).unwrap();
        assert_eq!(w.assets.string_tables.len(), 200);
        let e = walk_err(&zone(201));
        assert!(e.contains("more than 200 StringTables"), "{e}");
    }

    #[test]
    fn a_record_past_what_a_zone_may_hold_is_refused() {
        let blocks = [0x1000, 1 << 26, 0, 0, 1 << 26, 0, 0, 0x1000, 0x1000];
        for (what, zone) in [
            ("string table cells", table((1 << 16) + 1, 1)),
            (
                "static models",
                fastfile(&blocks, &map_bodies((1 << 18) + 1, b"m")),
            ),
        ] {
            let e = walk_err(&zone);
            assert!(e.contains(&format!("{what}, past")), "{e}");
        }
        let len = (8 << 20) + 1;
        let large = raw_file(1, len, &vec![b'x'; len as usize + 1]);
        let large = fastfile(&[64, 0, 0, 0, 1 << 24, 0, 0, 0, 0], &large);
        let w = walk(Zone::open(&large[..]).unwrap(), Keep::None).unwrap();
        assert!(w.assets.raw_files[0].data.is_empty(), "the zone stays");
    }

    /// A map zone's bodies as the walk reads them.
    #[derive(Default)]
    struct Bodies {
        bytes: Vec<u8>,
        /// Where the virtual block stands.
        at: u32,
    }

    impl Bodies {
        /// `b` in the virtual block; the token that names it.
        fn add(&mut self, align: u32, b: &[u8]) -> u32 {
            self.at = self.at.next_multiple_of(align);
            let token = addr(Block::Virtual, self.at) + 1;
            self.bytes.extend(b);
            self.at += b.len() as u32;
            token
        }
    }

    /// A struct of `len` bytes, 0 but for the words at their offsets.
    fn record(len: usize, words: &[(usize, u32)]) -> Vec<u8> {
        let mut b = vec![0; len];
        for &(o, w) in words {
            b[o..o + 4].copy_from_slice(&w.to_le_bytes());
        }
        b
    }

    fn floats(at: usize, v: &[f32]) -> Vec<(usize, u32)> {
        (v.iter().enumerate())
            .map(|(i, f)| (at + 4 * i, f.to_bits()))
            .collect()
    }

    const fn pair(lo: u16, hi: u16) -> u32 {
        lo as u32 | (hi as u32) << 16
    }

    /// A map zone's clip map, gfx world and light list, the static model `name` placed `models` times:
    /// two leafs, a sloped brush, terrain with a border and a submodel; two cells with portals, a
    /// surface tree, a brush model, a cull group and a light grid.
    fn map_bodies(models: usize, name: &[u8]) -> Vec<u8> {
        const INLINE: u32 = u32::MAX;
        const LO: [f32; 3] = [-256.0; 3];
        const HI: [f32; 3] = [256.0; 3];
        let bounds = |at: usize| floats(at, &[LO, HI].concat());
        let with = |len: usize, parts: &[Vec<(usize, u32)>]| record(len, &parts.concat());
        let mut z = Bodies {
            bytes: le(&[0, 0, 3, INLINE, 0x0B, INLINE, 0x10, INLINE, 0x0C, INLINE]),
            at: 24,
        };

        let clip = [
            8, 16, 24, 32, 48, 56, 64, 72, 88, 96, 108, 116, 124, 132, 140, 148, 152,
        ]
        .into_iter()
        .zip([2, 1, 1, 1, 1, 2, 2, 1, 4, 2, 1, 1, 1, 1, 1, 1, 1]);
        let slots = [
            0, 12, 20, 28, 36, 44, 52, 60, 68, 76, 92, 100, 104, 112, 120, 128, 136, 144, 156, 164,
        ];
        let slots = slots.map(|o| (o, INLINE)).to_vec();
        z.bytes
            .extend(with(0x11C, &[clip.collect(), slots, vec![(40, 3)]]));
        z.add(1, b"maps/mp/a.d3dbsp\0");
        let slope = std::f32::consts::FRAC_1_SQRT_2;
        let planes = [
            record(0x14, &floats(0, &[1.0, 0.0, 0.0, 0.0])),
            with(
                0x14,
                &[floats(0, &[slope, 0.0, slope, 40.0]), vec![(16, 3)]],
            ),
        ];
        let planes = z.add(4, &planes.concat());

        let placed = [
            vec![(4, INLINE)],
            floats(8, &[100.0, 0.0, 0.0]),
            floats(20, &[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]),
            floats(56, &[90.0, -10.0, -10.0, 110.0, 10.0, 10.0]),
        ];
        let clip_model = z.add(4, &with(0x50, &placed)) + 4;
        // the model: a surface with its material, one LOD, a collision triangle
        let model = [(0, INLINE), (4, 1 << 16), (32, INLINE), (36, INLINE)].to_vec();
        let model = [
            model,
            floats(40, &[1000.0]),
            vec![(44, 1), (152, INLINE), (156, 1), (160, 1), (196, 1)],
        ];
        z.bytes.extend(with(0xDC, &model));
        z.add(1, &[name, &[0]].concat());
        z.add(
            4,
            &record(0x38, &[(0, 3 << 16), (4, 1), (12, INLINE), (28, INLINE)]),
        );
        let corner = |x: f32, y: f32| record(0x20, &floats(0, &[x, y, 10.0, 1.0]));
        let corners = [corner(-10.0, -10.0), corner(10.0, -10.0), corner(0.0, 10.0)];
        z.bytes.extend(corners.concat());
        z.bytes.extend([0, 0, 1, 0, 2, 0]);
        z.add(4, &le(&[INLINE]));
        z.bytes.extend(record(0x50, &[(0, INLINE)]));
        z.add(1, b"wood\0");
        let hull = floats(8, &[-10.0, -10.0, 0.0, 10.0, 10.0, 10.0]);
        z.add(4, &with(0x2C, &[vec![(0, INLINE), (4, 1), (36, 1)], hull]));
        let tri = [
            0.0, 0.0, 1.0, 10.0, 0.05, 0.0, 0.0, 0.5, 0.0, 0.05, 0.0, 0.5,
        ];
        z.add(4, &record(0x30, &floats(0, &tri)));

        z.add(
            4,
            &with(0x48, &[vec![(0, u32::from_le_bytes(*b"wood")), (68, 1)]]),
        );
        let sides = z.add(4, &le(&[planes + 0x14, 0, pair(0, 3)]));
        let edges = z.add(1, &[0, 1, 2]);
        z.add(4, &le(&[planes, pair(-1i16 as u16, -2i16 as u16)]));
        // both leafs hold the terrain and the brush
        let leaf = with(
            0x2C,
            &[vec![(0, pair(0, 1)), (4, 1), (8, 1), (36, 1)], bounds(12)],
        );
        z.add(4, &[&leaf[..], &leaf].concat());
        let brushes = z.add(2, &0u16.to_le_bytes());
        let holder = record(0x14, &[]);
        let list = record(0x14, &[(0, pair(0, 1)), (4, 1), (8, brushes)]);
        z.add(4, &[holder, list].concat());
        let ground = [LO, [256.0, -256.0, -256.0], [256.0, 256.0, -256.0]];
        let ground = [ground.concat(), vec![-256.0, 256.0, -256.0]].concat();
        z.add(4, &record(0x30, &floats(0, &ground)));
        z.add(2, &[0u16, 1, 2, 0, 2, 3].map(u16::to_le_bytes).concat());
        z.add(1, &[0x3F, 0, 0, 0]);
        let border = [0.0, 1.0, 256.0, -256.0, 0.0, -256.0, 512.0];
        let borders = z.add(4, &record(0x1C, &floats(0, &border)));
        z.add(4, &le(&[2 | 1 << 8, 0, borders]));
        let half = floats(0, &[0.0, 0.0, -256.0, 256.0, 256.0, 1.0]);
        z.add(4, &record(0x20, &half));
        let submodel = [bounds(0), floats(24, &[443.0])];
        z.add(4, &[&with(0x1C, &submodel)[..], &leaf].concat());
        let brush = [
            floats(0, &[-64.0, -64.0, 0.0]),
            vec![(12, 1), (28, 1), (32, sides), (48, edges)],
            floats(16, &[64.0, 64.0, 32.0]),
        ];
        z.add(16, &with(0x50, &brush));
        z.add(1, &[0xFF]);
        let ents = b"{\n\"classname\" \"worldspawn\"\n}\n\0";
        z.bytes.extend(le(&[INLINE, INLINE, ents.len() as u32]));
        z.add(1, b"maps/mp/a.d3dbsp\0");
        z.add(1, ents);

        let world = [
            (0, INLINE),
            // planes, dpvs nodes, indices, surfaces, sky surfaces, vertices
            (8, 2),
            (244, planes),
            (12, 4),
            (248, INLINE),
            (16, 6),
            (20, INLINE),
            (24, 1),
            (660, INLINE),
            (32, 1),
            (36, INLINE),
            (48, 4),
            (52, INLINE),
            // the sun and the lights, cull groups, probes, cells
            (216, 1),
            (220, 2),
            (224, 1),
            (664, INLINE),
            (228, 1),
            (232, INLINE),
            (240, 2),
            (260, INLINE),
            // the light grid: one row along x of one column
            (292, 0),
            (296, 1),
            (300, INLINE),
            (304, 16),
            (308, INLINE),
            (312, 1),
            (316, INLINE),
            (320, 1),
            (324, INLINE),
            // brush models, materials, light regions
            (336, 2),
            (340, INLINE),
            (372, 1),
            (376, INLINE),
            (576, INLINE),
            // static models, sorted surfaces
            (580, models as u32),
            (584, 1),
            (652, INLINE),
            (656, INLINE),
            (668, INLINE),
        ];
        z.bytes.extend(with(0x2DC, &[world.to_vec(), bounds(344)]));
        z.add(1, b"maps/mp/a.d3dbsp\0");
        z.add(2, &[0u16, 1, 2, 0, 2, 3].map(u16::to_le_bytes).concat());
        z.add(4, &le(&[0]));
        z.add(4, &record(0x10, &[]));
        // in front of the plane cell 0, behind it cell 1
        z.add(2, &[3u16, 3, 1, 2].map(u16::to_le_bytes).concat());
        let cells = (z.at.next_multiple_of(4) | 4 << 28) + 1;
        let cell = |trees| [(24, trees), (28, INLINE), (32, 1), (36, INLINE)].to_vec();
        let lists = vec![(40, 1), (44, INLINE), (48, 1), (52, INLINE)];
        let front = floats(0, &[&[0.0, -256.0, -256.0][..], &HI].concat());
        let back = floats(0, &[&LO[..], &[0.0, 256.0, 256.0]].concat());
        let both = [
            with(0x38, &[front, cell(3), lists]),
            with(0x38, &[back, cell(1)]),
        ];
        z.add(4, &both.concat());
        let portal = |x: f32, to: u32| {
            let plane = floats(12, &[x, 0.0, 0.0, 0.0]);
            let axes = floats(44, &[0.0, 256.0, 0.0, 0.0, 0.0, 256.0]);
            let slots = vec![(32, cells + 0x38 * to), (36, INLINE), (40, 4)];
            with(0x44, &[plane, slots, axes])
        };
        let gate = [
            [-256.0, -256.0],
            [256.0, -256.0],
            [256.0, 256.0],
            [-256.0, 256.0],
        ];
        let gate = gate
            .map(|[y, z]| floats(0, &[0.0, y, z]))
            .map(|v| record(12, &v));
        let tree = |kids: u16, own: &[(usize, u32)]| {
            let surfaces = vec![(24, pair(kids, 1)), (28, pair(0, 1))];
            with(0x2C, &[bounds(0), surfaces, own.to_vec()])
        };
        let trees = [
            tree(2, &[(40, 0x2C)]),
            tree(0, &[(32, pair(0, 1)), (36, INLINE)]),
            tree(0, &[]),
        ];
        z.add(4, &trees.concat());
        z.add(2, &0u16.to_le_bytes());
        z.add(4, &portal(-1.0, 1));
        z.add(4, &gate.concat());
        z.add(4, &le(&[0]));
        z.add(1, &[0]);
        z.add(4, &tree(0, &[]));
        z.add(4, &portal(1.0, 0));
        z.add(4, &gate.concat());

        z.add(2, &0u16.to_le_bytes());
        z.add(
            1,
            &record(16, &[(0, pair(0, 1)), (4, pair(0, 1)), (12, 0x0101)]),
        );
        z.add(4, &le(&[1 << 16]));
        z.add(4, &[0x80; 0xA8]);
        let submodel = with(0x38, &[bounds(0), vec![(48, pair(1, 0))]]);
        z.add(4, &[&submodel[..], &submodel].concat());
        let material = z.add(4, &le(&[INLINE, 0]));
        z.bytes
            .extend(record(0x50, &[(0, INLINE), (60, 1), (76, INLINE)]));
        z.add(1, b"dirt\0");
        z.add(4, &le(&[0x0001_8812, 0xD]));
        let verts = (ground.chunks(3)).map(|p| record(0x2C, &floats(0, p)));
        z.add(4, &verts.collect::<Vec<_>>().concat());
        // the sun has no region, the other light one hull with an axis
        z.add(4, &le(&[0, 0, 1, INLINE]));
        let hull = [floats(36, &[256.0; 9]), vec![(72, 1), (76, INLINE)]];
        z.add(4, &with(0x50, &hull));
        z.add(4, &record(0x14, &floats(0, &[0.0, 0.0, 1.0, 0.0, 256.0])));
        z.add(2, &0u16.to_le_bytes());
        let inst = record(0x1C, &floats(0, &[90.0, -10.0, 0.0, 110.0, 10.0, 10.0]));
        z.add(4, &inst.repeat(models));
        let no_lightmap = u32::from(crate::map::NO_LIGHTMAP);
        let surface = vec![(8, pair(4, 2)), (16, material), (20, no_lightmap | 1 << 16)];
        z.add(4, &with(0x30, &[surface, bounds(24)]));
        z.add(4, &with(0x20, &[bounds(0), vec![(24, 1)]]));
        let placed = [
            floats(0, &[1000.0, 100.0, 0.0, 0.0]),
            floats(16, &[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0]),
            vec![(56, clip_model), (68, 1 << 8)],
        ];
        z.add(4, &with(0x4C, &placed).repeat(models));

        z.bytes.extend(le(&[INLINE, 0, 2, INLINE]));
        z.add(1, b"maps/mp/a.d3dbsp\0");
        let lamp = [vec![(0, 2)], floats(28, &[0.0, 0.0, 100.0, 300.0])];
        z.add(4, &[record(0x44, &[(0, 1)]), with(0x44, &lamp)].concat());
        z.bytes
    }

    /// The map in `a` as a server (a walk with [`Keep::Collision`]) or a client loads it, and a few
    /// looks and traces through it: whether each part was taken.
    fn load_map(a: &crate::assets::Assets, keep: Keep) -> bool {
        use crate::map::{Map, ServerMap};
        use glam::{Mat4, Vec3};
        use vcod_common::vis::{Frustum, WorldVis};
        const EYE: Vec3 = Vec3::new(100.0, 0.0, 60.0);
        let clip = crate::collision::ClipMap::from_assets(a);
        let map = match keep {
            Keep::All => Map::from_assets(a).map(Some),
            _ => ServerMap::from_assets(a).map(|_| None),
        };
        let (Ok(clip), Ok(map)) = (clip, map) else {
            return false;
        };
        let end = Vec3::new(-100.0, 20.0, -300.0);
        for box_ in [Vec3::ZERO, Vec3::splat(15.0)] {
            for model in 0..clip.submodels.len().min(4) {
                let mut t = clip.trace_model(model, EYE, end, -box_, box_, u32::MAX);
                clip.trace_static_models(EYE, end, u32::MAX, &mut t);
                clip.point_contents_model(model, end);
                clip.submodel_brush_planes(model);
            }
        }
        for b in 0..clip.brush_adjacent.len() {
            clip.brush_faces(b);
        }
        let Some(map) = map else {
            return true;
        };
        map.cell_at(EYE.to_array());
        map.probe_finder().at(EYE.to_array());
        let Ok((world, _)) = crate::mapworld::to_mapworld(&map, &[]) else {
            return false;
        };
        let look = Frustum::from_view_proj(Mat4::IDENTITY);
        WorldVis::build(&world).visible(EYE, &look, None);
        true
    }

    #[test]
    fn a_hostile_zone_never_panics() {
        let inflated = |blocks: &[u32; 9], body: &[u8]| {
            let mut v = le(&[body.len() as u32, 0]);
            v.extend(le(blocks));
            v.extend(body);
            v
        };
        let raw = raw_file(1, 2, b"xy\0");
        let map_blocks = [0x1000, 1 << 16, 0, 0, 1 << 16, 0, 0, 0x1000, 0x1000];
        for (name, blocks, body, rounds) in [
            ("localize zone", LOCAL_BLOCKS, localize_body(), 1000),
            ("rawfile zone", BLOCKS, raw, 1000),
            ("map zone", map_blocks, map_bodies(1, b"crate"), 4000),
        ] {
            let good = inflated(&blocks, &body);
            let is_map = name == "map zone";
            for keep in [Keep::None, Keep::Collision, Keep::All] {
                let w = Zone::open(&deflated(&good)[..]).and_then(|z| walk(z, keep));
                let w = w.unwrap_or_else(|e| panic!("{name}: {e:#}"));
                assert!(w.stats.unresolved.is_empty(), "{:?}", w.stats.unresolved);
                assert!(
                    !is_map || keep == Keep::None || load_map(&w.assets, keep),
                    "{name} walked with {keep:?}"
                );
            }
            vcod_common::testing::fuzz(name, &good, rounds, |m| {
                let zone = deflated(m);
                for keep in [Keep::None, Keep::Collision, Keep::All] {
                    // A map with an offset unresolved is refused (`Map::walk_zone`).
                    if let Ok(w) = Zone::open(&zone[..]).and_then(|z| walk(z, keep))
                        && w.stats.unresolved.is_empty()
                        && keep != Keep::None
                    {
                        load_map(&w.assets, keep);
                    }
                }
            });
        }
    }
}
