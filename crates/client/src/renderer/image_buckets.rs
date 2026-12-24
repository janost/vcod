//! The bindless image store: every 2D image the lit passes sample lives in
//! a layer of a `texture_2d_array` ("bucket") holding one (format, size,
//! mip count). A [`Handle`] packs the bucket and the layer into a `u32` a
//! shader reads as `textureSample(images[bucket], s, uv, layer)`.
//!
//! [`BucketIndex`] is the pure allocator; [`ImageBuckets`] owns the arrays
//! and the GPU copies a growing or fitted bucket needs.

use std::collections::HashMap;

use super::gpu_caps::MAX_BUCKETS;

/// Layers a new bucket starts with, fewer when they pass [`START_BYTES`];
/// it grows as [`grown`] says, and [`ImageBuckets::fit_plan`] shrinks it to
/// its use once a load is done.
const START_LAYERS: u32 = 4;
const START_BYTES: u64 = 8 << 20;
/// A bucket of layers past this many bytes grows by a half, not double.
const BIG_LAYER: u64 = 4 << 20;
/// The layer index is 16 bits in a [`Handle`].
const MAX_LAYER_BITS: u32 = 1 << 16;
/// [`ImageBuckets::fit_plan`] shrinks a bucket only when its spare layers hold
/// this many bytes: each bucket costs a copy a mip, and the small ones
/// free little (cod4-client-perf.md 54.8.5).
const FIT_MIN_SPARE: u64 = 1 << 20;
/// The new arrays one batch of a fit makes at most; a bucket over it is a
/// batch alone. Each batch's old arrays go before the next one allocates,
/// so the fit's peak is its largest batch (cod4-client-perf.md 54.8.5).
const FIT_BATCH: u64 = 64 << 20;

/// What makes two images share a bucket.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Shape {
    pub format: wgpu::TextureFormat,
    pub width: u32,
    pub height: u32,
    pub mips: u32,
}

/// An image's place: the bucket in the high 16 bits, the layer in the low 16.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Handle(pub u32);

impl Handle {
    fn new(bucket: u32, layer: u32) -> Self {
        Handle(bucket << 16 | layer)
    }
    pub fn bucket(self) -> u32 {
        self.0 >> 16
    }
    pub fn layer(self) -> u32 {
        self.0 & 0xffff
    }
}

/// The fixed images' handles: [`ImageBuckets::new`] places them in this
/// order, the first three sharing one shape, the other two each their own.
pub const WHITE: Handle = Handle(0);
pub const BLACK: Handle = Handle(1);
pub const FLAT_NORMAL: Handle = Handle(2);
pub const LIGHTMAP_WEIGHTS: Handle = Handle(1 << 16);
pub const SPECULARITY: Handle = Handle(2 << 16);
const FIXED: [Handle; 5] = [WHITE, BLACK, FLAT_NORMAL, LIGHTMAP_WEIGHTS, SPECULARITY];

/// Who loaded an image. Owners load one path at their own picmip, so the
/// owner is part of the dedup key. Skins pass no key: they dedup by name in
/// their own maps, which a reopen clears.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ImageOwner {
    Fixed,
    WorldColour,
    WorldRaw,
    WorldCache,
    EntOwn,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct ImageKey {
    pub owner: ImageOwner,
    pub name: String,
}

/// One fixed image: its shape and the texels of mip 0.
pub struct FixedImage {
    pub shape: Shape,
    pub texels: Vec<u8>,
}

/// What [`BucketIndex::place`] decided.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Placed {
    /// Already placed (or over the bucket limit: white).
    Old(Handle),
    /// A new layer. `grow` is the layer count the bucket's array must be
    /// remade with first; `None` when it has room, or when `handle` starts
    /// a bucket (whose array starts at [`start_layers`] or the device max).
    New { handle: Handle, grow: Option<u32> },
}

/// The layers a new bucket of `shape` starts with: one for a 4096 x 4096
/// image, which would else hold three more of its 85 MB.
fn start_layers(shape: Shape) -> u32 {
    (START_BYTES / shape.layer_bytes().max(1)).clamp(1, START_LAYERS.into()) as u32
}

/// The layers a full bucket of `cap` grows to.
fn grown(shape: Shape, cap: u32) -> u32 {
    match shape.layer_bytes() > BIG_LAYER {
        true => cap + cap.div_ceil(2),
        false => cap * 2,
    }
}

#[derive(Clone)]
struct Bucket {
    shape: Shape,
    used: u32,
    cap: u32,
}

/// The allocator: which handle each key and shape gets. No GPU.
pub struct BucketIndex {
    max_layers: u32,
    buckets: Vec<Bucket>,
    /// The newest bucket of each shape.
    open: HashMap<Shape, usize>,
    keys: HashMap<ImageKey, Handle>,
    /// Buckets and layers [`Self::reset`] keeps: the fixed images'.
    sealed: Vec<u32>,
    warned: bool,
}

impl BucketIndex {
    /// `max_layers` is the device's `max_texture_array_layers`.
    pub fn new(max_layers: u32) -> Self {
        BucketIndex {
            max_layers: max_layers.clamp(1, MAX_LAYER_BITS),
            buckets: Vec::new(),
            open: HashMap::new(),
            keys: HashMap::new(),
            sealed: Vec::new(),
            warned: false,
        }
    }

    /// Places the five fixed images in constant order and keeps them
    /// through [`Self::reset`]. Call on an empty index.
    pub fn place_fixed(&mut self, shapes: [Shape; 5]) -> [Handle; 5] {
        let names = [
            "white",
            "black",
            "flat_normal",
            "lightmap_weights",
            "specularity",
        ];
        let mut out = [WHITE; 5];
        for (i, shape) in shapes.into_iter().enumerate() {
            let key = ImageKey {
                owner: ImageOwner::Fixed,
                name: names[i].to_string(),
            };
            out[i] = match self.place(Some(key), shape) {
                Placed::Old(h) | Placed::New { handle: h, .. } => h,
            };
        }
        self.sealed = self.buckets.iter().map(|b| b.used).collect();
        out
    }

    /// The handle for `key` (`None`: an image nobody dedups, a new layer
    /// each time) of `shape`.
    pub fn place(&mut self, key: Option<ImageKey>, shape: Shape) -> Placed {
        if let Some(h) = key.as_ref().and_then(|k| self.keys.get(k)) {
            return Placed::Old(*h);
        }
        let (bucket, grow) = match self.open.get(&shape).copied() {
            Some(b) if self.buckets[b].used < self.buckets[b].cap => (b, None),
            Some(b) if self.buckets[b].cap < self.max_layers => {
                let cap = grown(shape, self.buckets[b].cap).min(self.max_layers);
                self.buckets[b].cap = cap;
                (b, Some(cap))
            }
            // no bucket of this shape, or the newest is at the device's max
            _ => {
                if self.buckets.len() as u32 >= MAX_BUCKETS {
                    if !self.warned {
                        self.warned = true;
                        log::warn!("more than {MAX_BUCKETS} image buckets; the rest draw white");
                    }
                    return Placed::Old(WHITE);
                }
                self.buckets.push(Bucket {
                    shape,
                    used: 0,
                    cap: start_layers(shape).min(self.max_layers),
                });
                self.open.insert(shape, self.buckets.len() - 1);
                (self.buckets.len() - 1, None)
            }
        };
        let b = &mut self.buckets[bucket];
        let handle = Handle::new(bucket as u32, b.used);
        b.used += 1;
        if let Some(k) = key {
            self.keys.insert(k, handle);
        }
        Placed::New { handle, grow }
    }

    /// Forgets every image but the fixed ones. Bucket capacities stay, so
    /// the arrays that survive are still the size the index thinks.
    pub fn reset(&mut self) {
        self.buckets.truncate(self.sealed.len());
        for (b, used) in self.buckets.iter_mut().zip(&self.sealed) {
            b.used = *used;
        }
        self.keys.retain(|k, _| k.owner == ImageOwner::Fixed);
        self.open.clear();
        // the newest bucket of a shape is the last one that has it
        for (i, b) in self.buckets.iter().enumerate() {
            self.open.insert(b.shape, i);
        }
        self.warned = false;
    }

    pub fn buckets(&self) -> usize {
        self.buckets.len()
    }

    /// Per bucket, its layers in use.
    #[cfg(test)]
    pub fn used(&self) -> Vec<u32> {
        self.buckets.iter().map(|b| b.used).collect()
    }

    /// Layers the bucket's array holds.
    fn capacity(&self, bucket: usize) -> u32 {
        self.buckets[bucket].cap
    }

    /// Sets the capacity of each bucket with [`FIT_MIN_SPARE`] bytes spare
    /// to its layers in use; those buckets, with their shape and layer
    /// count, largest first, in batches of at most [`FIT_BATCH`] bytes.
    fn fit(&mut self) -> Vec<FitBatch> {
        let mut shrunk = Vec::new();
        for (i, b) in self.buckets.iter_mut().enumerate() {
            if u64::from(b.cap - b.used) * b.shape.layer_bytes() >= FIT_MIN_SPARE {
                b.cap = b.used;
                shrunk.push((i, b.shape, b.used));
            }
        }
        let bytes = |&(_, s, n): &(usize, Shape, u32)| u64::from(n) * s.layer_bytes();
        shrunk.sort_by_key(|b| std::cmp::Reverse(bytes(b)));
        let mut batches: Vec<FitBatch> = Vec::new();
        let mut room = 0;
        for b in shrunk {
            let n = bytes(&b);
            match batches.last_mut() {
                Some(last) if n <= room => {
                    last.push(b);
                    room -= n;
                }
                _ => {
                    room = FIT_BATCH.saturating_sub(n);
                    batches.push(vec![b]);
                }
            }
        }
        batches
    }
}

/// Buckets a fit shrinks in one submit: each one's index, shape and the
/// layers it keeps.
pub type FitBatch = Vec<(usize, Shape, u32)>;

/// The arrays behind the handles.
pub struct ImageBuckets {
    index: BucketIndex,
    arrays: Vec<(wgpu::Texture, wgpu::TextureView)>,
    /// Set when `views` changed since the last [`Self::clear_dirty`]: the
    /// tables group is stale.
    dirty: bool,
    /// [`Self::fit`] ran since the last [`Self::reset`].
    fitted: bool,
}

fn make_array(
    device: &wgpu::Device,
    shape: Shape,
    layers: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("image bucket"),
        size: wgpu::Extent3d {
            width: shape.width,
            height: shape.height,
            depth_or_array_layers: layers,
        },
        mip_level_count: shape.mips,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: shape.format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    (texture, view)
}

/// Records the copy of `layers` layers of `shape`, every mip in whole
/// blocks, from `src` at layer `from` into `dst` at layer `to`.
pub fn copy_layers(
    enc: &mut wgpu::CommandEncoder,
    shape: Shape,
    (src, from): (&wgpu::Texture, u32),
    (dst, to): (&wgpu::Texture, u32),
    layers: u32,
) {
    // a compressed mip copies in whole blocks: its physical size
    let (bw, bh) = shape.format.block_dimensions();
    let at = |texture, mip, z| wgpu::TexelCopyTextureInfo {
        texture,
        mip_level: mip,
        origin: wgpu::Origin3d { x: 0, y: 0, z },
        aspect: wgpu::TextureAspect::All,
    };
    for mip in 0..shape.mips {
        enc.copy_texture_to_texture(
            at(src, mip, from),
            at(dst, mip, to),
            wgpu::Extent3d {
                width: (shape.width >> mip).max(1).next_multiple_of(bw),
                height: (shape.height >> mip).max(1).next_multiple_of(bh),
                depth_or_array_layers: layers,
            },
        );
    }
}

impl Shape {
    /// Bytes one layer takes over its mips, in whole blocks.
    pub fn layer_bytes(self) -> u64 {
        let (bw, bh) = self.format.block_dimensions();
        let block = u64::from(self.format.block_copy_size(None).unwrap_or(4));
        (0..self.mips)
            .map(|mip| {
                let w = (self.width >> mip).max(1).div_ceil(bw);
                let h = (self.height >> mip).max(1).div_ceil(bh);
                u64::from(w) * u64::from(h) * block
            })
            .sum()
    }
}

/// What the buckets hold ([`ImageBuckets::usage`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    pub buckets: usize,
    pub layers: u32,
    /// Layers the arrays hold, used or not.
    pub capacity: u32,
    pub bytes: u64,
    pub capacity_bytes: u64,
}

impl ImageBuckets {
    /// Uploads the fixed images, white, black, flat normal,
    /// `$lightmapweights` and `$specularity`, so their handles are the
    /// constants above.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, fixed: [FixedImage; 5]) -> Self {
        let mut b = ImageBuckets {
            index: BucketIndex::new(device.limits().max_texture_array_layers),
            arrays: Vec::new(),
            dirty: true,
            fitted: false,
        };
        let handles = b.index.place_fixed(fixed.each_ref().map(|f| f.shape));
        assert_eq!(
            handles, FIXED,
            "the fixed images' shapes break the constants"
        );
        // `place_fixed` ran the placements; make the arrays the handles name
        for (i, f) in fixed.iter().enumerate() {
            let h = handles[i];
            if h.bucket() as usize == b.arrays.len() {
                let cap = b.index.capacity(h.bucket() as usize);
                b.arrays.push(make_array(device, f.shape, cap));
            }
            let texture = &b.arrays[h.bucket() as usize].0;
            let (bw, bh) = f.shape.format.block_dimensions();
            let bytes = f
                .shape
                .format
                .block_copy_size(None)
                .expect("fixed image format");
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: h.layer(),
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &f.texels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(f.shape.width.div_ceil(bw) * bytes),
                    rows_per_image: Some(f.shape.height.div_ceil(bh)),
                },
                wgpu::Extent3d {
                    width: f.shape.width,
                    height: f.shape.height,
                    depth_or_array_layers: 1,
                },
            );
        }
        b
    }

    /// The handle for `key` of `shape`, calling `upload(array, layer)` to
    /// fill the layer when it is new. A full bucket first grows: a larger
    /// array takes a GPU copy of the old layers.
    pub fn get_or_upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: Option<ImageKey>,
        shape: Shape,
        upload: impl FnOnce(&wgpu::Texture, u32),
    ) -> Handle {
        let (handle, grow) = match self.index.place(key, shape) {
            Placed::Old(h) => return h,
            Placed::New { handle, grow } => (handle, grow),
        };
        let b = handle.bucket() as usize;
        if b == self.arrays.len() {
            self.arrays
                .push(make_array(device, shape, self.index.capacity(b)));
            self.dirty = true;
        } else if let Some(layers) = grow {
            let start = std::time::Instant::now();
            let new = make_array(device, shape, layers);
            let mut enc = device.create_command_encoder(&Default::default());
            let old = (&self.arrays[b].0, 0);
            copy_layers(&mut enc, shape, old, (&new.0, 0), handle.layer());
            queue.submit([enc.finish()]);
            self.arrays[b] = new;
            self.dirty = true;
            if self.fitted {
                // CPU time of the make and submit; the copy runs on the GPU after
                log::debug!(
                    "image bucket {b} grew after the fit: {:?} {}x{} x{} mips, {} -> {} layers, {:.1} MiB, {:.2} ms",
                    shape.format,
                    shape.width,
                    shape.height,
                    shape.mips,
                    handle.layer(),
                    layers,
                    (shape.layer_bytes() * u64::from(layers)) as f64 / (1 << 20) as f64,
                    start.elapsed().as_secs_f64() * 1e3,
                );
            }
        }
        upload(&self.arrays[b].0, handle.layer());
        handle
    }

    /// Plans the fit of each bucket with [`FIT_MIN_SPARE`] bytes spare to
    /// its layers in use: what the buckets held before and the batches
    /// for [`Self::fit_batch`], once a reset (`None` after). Call it when
    /// the load has placed its images (the world's and the level
    /// prewarm's); `Tables::fit_images` runs the batches. A shape placed
    /// after it grows its bucket again.
    pub fn fit_plan(&mut self) -> Option<(Usage, Vec<FitBatch>)> {
        if std::mem::replace(&mut self.fitted, true) {
            return None;
        }
        let before = self.usage();
        Some((before, self.index.fit()))
    }

    /// Copies `batch`'s buckets into arrays of their kept layers, one GPU
    /// copy a bucket, in one submit.
    pub fn fit_batch(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, batch: &FitBatch) {
        let mut enc = device.create_command_encoder(&Default::default());
        for &(b, shape, layers) in batch {
            let new = make_array(device, shape, layers);
            copy_layers(&mut enc, shape, (&self.arrays[b].0, 0), (&new.0, 0), layers);
            // wgpu's reference counts keep the old array alive while the
            // recorded copy and the still-bound tables group hold it
            self.arrays[b] = new;
        }
        queue.submit([enc.finish()]);
        self.dirty = true;
    }

    /// `key`'s handle and shape, once placed.
    pub fn find(&self, key: &ImageKey) -> Option<(Handle, Shape)> {
        let h = *self.index.keys.get(key)?;
        Some((h, self.index.buckets[h.bucket() as usize].shape))
    }

    /// The layers in use and the arrays' size, in layers and bytes.
    pub fn usage(&self) -> Usage {
        self.index.buckets.iter().fold(
            Usage {
                buckets: self.index.buckets.len(),
                ..Usage::default()
            },
            |u, b| Usage {
                layers: u.layers + b.used,
                capacity: u.capacity + b.cap,
                bytes: u.bytes + u64::from(b.used) * b.shape.layer_bytes(),
                capacity_bytes: u.capacity_bytes + u64::from(b.cap) * b.shape.layer_bytes(),
                ..u
            },
        )
    }

    /// The array holding `h`'s layer, for an image rewritten in place.
    pub fn texture(&self, h: Handle) -> &wgpu::Texture {
        &self.arrays[h.bucket() as usize].0
    }

    /// Per bucket, its layers in use.
    #[cfg(test)]
    pub fn layers(&self) -> Vec<u32> {
        self.index.used()
    }

    /// One view per bucket, in bucket order.
    pub fn views(&self) -> Vec<&wgpu::TextureView> {
        self.arrays.iter().map(|(_, v)| v).collect()
    }

    pub fn dirty(&self) -> bool {
        self.dirty
    }

    pub fn clear_dirty(&mut self) {
        self.dirty = false;
    }

    /// A map unload: drops every image but the fixed ones.
    pub fn reset(&mut self) {
        self.index.reset();
        self.arrays.truncate(self.index.buckets());
        self.dirty = true;
        self.fitted = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::headless::test_device;

    const F: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    fn shape(w: u32) -> Shape {
        Shape {
            format: F,
            width: w,
            height: w,
            mips: 1,
        }
    }

    fn key(owner: ImageOwner, name: &str) -> Option<ImageKey> {
        Some(ImageKey {
            owner,
            name: name.to_string(),
        })
    }

    fn handle(p: Placed) -> Handle {
        match p {
            Placed::Old(h) | Placed::New { handle: h, .. } => h,
        }
    }

    #[test]
    fn same_key_same_handle() {
        let mut i = BucketIndex::new(256);
        let k = key(ImageOwner::WorldColour, "a");
        let first = handle(i.place(k.clone(), shape(4)));
        assert_eq!(i.place(k, shape(4)), Placed::Old(first));
    }

    #[test]
    fn owners_do_not_share_a_path() {
        let mut i = BucketIndex::new(256);
        let a = handle(i.place(key(ImageOwner::WorldColour, "a"), shape(4)));
        let b = handle(i.place(key(ImageOwner::EntOwn, "a"), shape(4)));
        assert_ne!(a, b);
    }

    #[test]
    fn shapes_get_their_own_bucket() {
        let mut i = BucketIndex::new(256);
        let a = handle(i.place(key(ImageOwner::EntOwn, "a"), shape(4)));
        let b = handle(i.place(key(ImageOwner::EntOwn, "b"), shape(8)));
        assert_ne!(a.bucket(), b.bucket());
    }

    #[test]
    fn fifth_layer_grows_the_bucket() {
        let mut i = BucketIndex::new(256);
        for n in 0..4 {
            let p = i.place(key(ImageOwner::EntOwn, &n.to_string()), shape(4));
            assert!(matches!(p, Placed::New { grow: None, .. }), "{p:?}");
        }
        let p = i.place(key(ImageOwner::EntOwn, "4"), shape(4));
        assert_eq!(
            p,
            Placed::New {
                handle: Handle::new(0, 4),
                grow: Some(8)
            }
        );
    }

    /// A big image's bucket reserves no layers it may never use: 4096 x
    /// 4096 starts at one and grows by a half, 64 x 64 at four and doubles.
    #[test]
    fn a_bucket_of_big_images_reserves_little() {
        let caps = |w| {
            let shape = Shape {
                format: F,
                width: w,
                height: w,
                mips: w.ilog2() + 1,
            };
            let mut i = BucketIndex::new(256);
            let caps = (0..8).map(|_| {
                i.place(None, shape);
                i.capacity(0)
            });
            caps.collect::<Vec<_>>()
        };
        assert_eq!(caps(4096), [1, 2, 3, 5, 5, 8, 8, 8]);
        assert_eq!(caps(64), [4, 4, 4, 4, 8, 8, 8, 8]);
    }

    #[test]
    fn a_bucket_at_the_device_max_opens_a_second() {
        let mut i = BucketIndex::new(4);
        let last = (0..5)
            .map(|n| handle(i.place(key(ImageOwner::EntOwn, &n.to_string()), shape(4))))
            .last()
            .unwrap();
        assert_eq!((last.bucket(), last.layer()), (1, 0));
        assert_eq!(i.buckets(), 2);
    }

    #[test]
    fn unkeyed_always_places() {
        let mut i = BucketIndex::new(256);
        let a = handle(i.place(None, shape(4)));
        let b = handle(i.place(None, shape(4)));
        assert_ne!(a, b);
    }

    #[test]
    fn reset_keeps_the_fixed_images() {
        let mut i = BucketIndex::new(256);
        i.place_fixed([shape(1), shape(1), shape(1), shape(32), shape(64)]);
        let k = key(ImageOwner::WorldColour, "a");
        i.place(k.clone(), shape(4));
        i.place(key(ImageOwner::WorldColour, "b"), shape(1));
        assert_eq!(i.buckets(), 4);
        i.reset();
        assert_eq!(i.buckets(), 3);
        assert!(matches!(i.place(k, shape(4)), Placed::New { .. }));
        // the shared 1x1 bucket took the fixed layers back, not the stale one
        let p = handle(i.place(None, shape(1)));
        assert_eq!((p.bucket(), p.layer()), (0, 3));
    }

    #[test]
    fn too_many_buckets_draw_white() {
        let mut i = BucketIndex::new(256);
        for n in 0..MAX_BUCKETS {
            assert!(matches!(i.place(None, shape(n + 1)), Placed::New { .. }));
        }
        assert_eq!(i.place(None, shape(MAX_BUCKETS + 1)), Placed::Old(WHITE));
    }

    /// A fit's batches go largest bucket first, each at most 64 MiB of new
    /// arrays, a bucket over that alone, and a bucket under a MiB spare in
    /// none.
    #[test]
    fn fit_batches_hold_at_most_64_mib() {
        let mut i = BucketIndex::new(256);
        let rect = |w, h| Shape {
            format: F,
            width: w,
            height: h,
            mips: 1,
        };
        // new MiB: 6 x 16, 6 x 8, 9 x 4, 5 x 2, 5 x 1; 5 of 8 at 256 x 256
        // leave 0.75 MiB spare
        let placed = [
            (2048, 2048, 6),
            (2048, 1024, 6),
            (1024, 1024, 9),
            (1024, 512, 5),
            (512, 512, 5),
            (256, 256, 5),
        ];
        for (w, h, n) in placed {
            for _ in 0..n {
                i.place(None, rect(w, h));
            }
        }
        let mib = |batch: &FitBatch| -> Vec<u64> {
            batch
                .iter()
                .map(|&(_, s, n)| (u64::from(n) * s.layer_bytes()) >> 20)
                .collect()
        };
        let batches: Vec<Vec<u64>> = i.fit().iter().map(mib).collect();
        assert_eq!(batches, [vec![96], vec![48], vec![36, 10, 5]]);
    }

    #[test]
    fn fixed_handles_are_the_constants() {
        let mut i = BucketIndex::new(256);
        let h = i.place_fixed([shape(1), shape(1), shape(1), shape(32), shape(64)]);
        assert_eq!(h, FIXED);
    }

    /// Image `n`'s RGBA texels at `w` x `w`, distinct per `n`.
    fn texels(n: u8, w: u32) -> Vec<u8> {
        (0..w * w * 4)
            .map(|b| n.wrapping_mul(37).wrapping_add(b as u8))
            .collect()
    }

    fn fixed(w: u32, format: wgpu::TextureFormat, bpp: usize) -> FixedImage {
        FixedImage {
            shape: Shape {
                format,
                width: w,
                height: w,
                mips: 1,
            },
            texels: vec![255; (w * w) as usize * bpp],
        }
    }

    /// Every batch of a fit, as `Tables::fit_images` runs them.
    fn fit(b: &mut ImageBuckets, (device, queue): (&wgpu::Device, &wgpu::Queue)) -> Option<Usage> {
        let (before, batches) = b.fit_plan()?;
        for batch in &batches {
            b.fit_batch(device, queue, batch);
        }
        Some(before)
    }

    /// The buckets with the fixed images in their own shapes.
    fn test_buckets(device: &wgpu::Device, queue: &wgpu::Queue) -> ImageBuckets {
        ImageBuckets::new(
            device,
            queue,
            [
                fixed(1, F, 4),
                fixed(1, F, 4),
                fixed(1, F, 4),
                fixed(32, F, 4),
                fixed(64, wgpu::TextureFormat::R8Unorm, 1),
            ],
        )
    }

    /// Places `w` x `w` image `n`, [`texels`]`(n, w)`, under its own key.
    fn place(
        b: &mut ImageBuckets,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        n: u8,
        w: u32,
    ) -> Handle {
        b.get_or_upload(
            device,
            queue,
            key(ImageOwner::EntOwn, &format!("{w}/{n}")),
            shape(w),
            |t, layer| {
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: t,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: 0,
                            y: 0,
                            z: layer,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &texels(n, w),
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(w * 4),
                        rows_per_image: Some(w),
                    },
                    wgpu::Extent3d {
                        width: w,
                        height: w,
                        depth_or_array_layers: 1,
                    },
                );
            },
        )
    }

    /// Asserts that the first `n` layers of `w` x `w` `texture` hold
    /// [`texels`]`(0..n, w)`.
    fn assert_layers(
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        texture: &wgpu::Texture,
        w: u32,
        n: u32,
    ) {
        let row = (w * 4).next_multiple_of(256);
        let layer_bytes = u64::from(row * w);
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: layer_bytes * u64::from(n),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&Default::default());
        for layer in 0..n {
            enc.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: layer,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &buf,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: u64::from(layer) * layer_bytes,
                        bytes_per_row: Some(row),
                        rows_per_image: Some(w),
                    },
                },
                wgpu::Extent3d {
                    width: w,
                    height: w,
                    depth_or_array_layers: 1,
                },
            );
        }
        queue.submit([enc.finish()]);
        let slice = buf.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let data = slice.get_mapped_range().unwrap();
        let (row, w) = (row as usize, w as usize);
        for i in 0..n as usize {
            let want = texels(i as u8, w as u32);
            for y in 0..w {
                let at = i * row * w + y * row;
                assert!(
                    data[at..at + w * 4] == want[y * w * 4..(y + 1) * w * 4],
                    "layer {i} row {y}"
                );
            }
        }
    }

    #[test]
    fn grown_bucket_keeps_its_layers() {
        let Some((device, queue)) = test_device() else {
            return;
        };
        let mut b = test_buckets(&device, &queue);
        let handles: Vec<Handle> = (0..5)
            .map(|n| place(&mut b, (&device, &queue), n, 4))
            .collect();
        assert_eq!(handles[4].layer(), 4);
        let texture = &b.arrays[handles[0].bucket() as usize].0;
        assert_eq!(texture.depth_or_array_layers(), 8);
        // the fixed images' three buckets and the grown one
        let usage = Usage {
            buckets: 4,
            layers: 3 + 1 + 1 + 5,
            capacity: 4 + 4 + 4 + 8,
            bytes: 3 * 4 + 2 * 4096 + 5 * 64,
            capacity_bytes: 4 * 4 + 2 * 4 * 4096 + 8 * 64,
        };
        assert_eq!(b.usage(), usage);
        assert_layers((&device, &queue), texture, 4, 5);
    }

    /// A load's fit shrinks a bucket with a MiB or more spare to its
    /// layers in use, their texels kept, once a reset, and leaves the rest;
    /// the next image of a fitted shape doubles its bucket.
    #[test]
    fn fit_shrinks_buckets_with_a_mib_spare_to_their_use() {
        let Some((device, queue)) = test_device() else {
            return;
        };
        let gpu = (&device, &queue);
        let mut b = test_buckets(&device, &queue);
        // 1 MiB a layer: 5 of 8 leaves 3 MiB spare; 4 x 4 leaves 192 bytes
        let big: Vec<Handle> = (0..5).map(|n| place(&mut b, gpu, n, 512)).collect();
        let small = place(&mut b, gpu, 0, 4);
        for n in 1..5 {
            place(&mut b, gpu, n, 4);
        }
        b.clear_dirty();
        let before = fit(&mut b, (&device, &queue)).expect("the load's first fit");
        assert_eq!((before.layers, before.capacity), (15, 28));
        let after = b.usage();
        assert_eq!((after.layers, after.capacity), (15, 25));
        assert!(b.dirty(), "the tables group binds the old arrays");
        let texture = &b.arrays[big[0].bucket() as usize].0;
        assert_eq!(texture.depth_or_array_layers(), 5);
        assert_layers(gpu, texture, 512, 5);
        let layers = |h: Handle| b.arrays[h.bucket() as usize].0.depth_or_array_layers();
        assert_eq!(layers(small), 8);
        assert_eq!(fit(&mut b, (&device, &queue)), None);
        place(&mut b, gpu, 5, 512);
        assert_eq!(
            b.arrays[big[0].bucket() as usize].0.depth_or_array_layers(),
            10
        );
    }

    /// A fitted BC1 bucket with a full mip chain keeps every mip of every
    /// layer: the copy runs in whole blocks down to 1 x 1.
    #[test]
    fn fit_keeps_every_mip_of_a_bc1_bucket() {
        let Some((device, queue)) = test_device() else {
            return;
        };
        const W: u32 = 1024;
        const MIPS: u32 = 11;
        let s = Shape {
            format: wgpu::TextureFormat::Bc1RgbaUnorm,
            width: W,
            height: W,
            mips: MIPS,
        };
        // a mip's side in 4 x 4 blocks of 8 bytes
        let blocks = |mip: u32| (W >> mip).max(1).div_ceil(4);
        let bytes = |n: u32, mip: u32| -> Vec<u8> {
            (0..blocks(mip) * blocks(mip) * 8)
                .map(|i| (n * 31 + mip * 7 + i) as u8)
                .collect()
        };
        let mut b = test_buckets(&device, &queue);
        let mut h = WHITE;
        for n in 0..5u32 {
            h = b.get_or_upload(
                &device,
                &queue,
                key(ImageOwner::EntOwn, &n.to_string()),
                s,
                |t, layer| {
                    for mip in 0..MIPS {
                        queue.write_texture(
                            wgpu::TexelCopyTextureInfo {
                                texture: t,
                                mip_level: mip,
                                origin: wgpu::Origin3d {
                                    x: 0,
                                    y: 0,
                                    z: layer,
                                },
                                aspect: wgpu::TextureAspect::All,
                            },
                            &bytes(n, mip),
                            wgpu::TexelCopyBufferLayout {
                                offset: 0,
                                bytes_per_row: Some(blocks(mip) * 8),
                                rows_per_image: Some(blocks(mip)),
                            },
                            wgpu::Extent3d {
                                width: blocks(mip) * 4,
                                height: blocks(mip) * 4,
                                depth_or_array_layers: 1,
                            },
                        );
                    }
                },
            );
        }
        // 5 of 8 layers of about 683 KiB: 2 MiB spare, over the floor
        fit(&mut b, (&device, &queue)).expect("the load's first fit");
        let texture = &b.arrays[h.bucket() as usize].0;
        assert_eq!(texture.depth_or_array_layers(), 5);
        for mip in 0..MIPS {
            let row = (blocks(mip) * 8).next_multiple_of(256);
            let layer_bytes = u64::from(row * blocks(mip));
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: layer_bytes * 5,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut enc = device.create_command_encoder(&Default::default());
            enc.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: mip,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &buf,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row),
                        rows_per_image: Some(blocks(mip)),
                    },
                },
                wgpu::Extent3d {
                    width: blocks(mip) * 4,
                    height: blocks(mip) * 4,
                    depth_or_array_layers: 5,
                },
            );
            queue.submit([enc.finish()]);
            let slice = buf.slice(..);
            slice.map_async(wgpu::MapMode::Read, |r| r.unwrap());
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            let data = slice.get_mapped_range().unwrap();
            let line = (blocks(mip) * 8) as usize;
            for n in 0..5u32 {
                let want = bytes(n, mip);
                for y in 0..blocks(mip) as usize {
                    let at = n as usize * layer_bytes as usize + y * row as usize;
                    assert!(
                        data[at..at + line] == want[y * line..(y + 1) * line],
                        "layer {n} mip {mip} block row {y}"
                    );
                }
            }
        }
    }

    /// A BC1 bucket with a full mip chain down to 1x1 grows without a
    /// validation error and keeps layer 0's top mip.
    #[test]
    fn grown_bc_bucket_copies_whole_blocks() {
        let Some((device, queue)) = test_device() else {
            return;
        };
        let errors: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
        let sink = errors.clone();
        device.on_uncaptured_error(std::sync::Arc::new(move |e: wgpu::Error| {
            sink.lock().unwrap().push(e.to_string());
        }));
        let mut b = ImageBuckets::new(
            &device,
            &queue,
            [
                fixed(1, F, 4),
                fixed(1, F, 4),
                fixed(1, F, 4),
                fixed(32, F, 4),
                fixed(64, wgpu::TextureFormat::R8Unorm, 1),
            ],
        );
        let s = Shape {
            format: wgpu::TextureFormat::Bc1RgbaUnorm,
            width: 8,
            height: 8,
            mips: 4,
        };
        // 8x8 BC1 mip 0: 2x2 blocks of 8 bytes
        let top: Vec<u8> = (0..32).map(|i| i as u8 * 7 + 1).collect();
        for n in 0..5u8 {
            b.get_or_upload(
                &device,
                &queue,
                key(ImageOwner::EntOwn, &n.to_string()),
                s,
                |t, layer| {
                    for mip in 0..4u32 {
                        let blocks = (8u32 >> mip).max(1).div_ceil(4);
                        let bytes: Vec<u8> = if mip == 0 && n == 0 {
                            top.clone()
                        } else {
                            vec![n; (blocks * blocks * 8) as usize]
                        };
                        queue.write_texture(
                            wgpu::TexelCopyTextureInfo {
                                texture: t,
                                mip_level: mip,
                                origin: wgpu::Origin3d {
                                    x: 0,
                                    y: 0,
                                    z: layer,
                                },
                                aspect: wgpu::TextureAspect::All,
                            },
                            &bytes,
                            wgpu::TexelCopyBufferLayout {
                                offset: 0,
                                bytes_per_row: Some(blocks * 8),
                                rows_per_image: Some(blocks),
                            },
                            wgpu::Extent3d {
                                width: (8u32 >> mip).max(1).next_multiple_of(4),
                                height: (8u32 >> mip).max(1).next_multiple_of(4),
                                depth_or_array_layers: 1,
                            },
                        );
                    }
                },
            );
        }
        let texture = &b.arrays[b.arrays.len() - 1].0;
        assert_eq!(texture.depth_or_array_layers(), 8);
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 256 * 2,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(2),
                },
            },
            wgpu::Extent3d {
                width: 8,
                height: 8,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([enc.finish()]);
        let slice = buf.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let data = slice.get_mapped_range().unwrap();
        assert_eq!(&data[0..16], &top[0..16]);
        assert_eq!(&data[256..272], &top[16..32]);
        assert!(
            errors.lock().unwrap().is_empty(),
            "{:?}",
            errors.lock().unwrap()
        );
    }
}
