//! The tables group (`@group(1)`): the image buckets, the world's probe
//! cubes, four plain textures and the storage tables of records the lit
//! passes index. `tables.wgsl` declares the bindings and the record
//! structs; each record here is its `#[repr(C)]` mirror.
//!
//! A frame calls [`Tables::prepare`] before it encodes, so the group is
//! current, then [`Tables::flush`] after it encodes and before the submit.

use std::num::NonZeroU32;

use bytemuck::{Pod, Zeroable};

use super::cod2::{MaterialUniform, SunUniform, lightmap_weights, specularity_map};
use super::dynamic::{InstanceRaw, Written};
use super::gpu_caps::{MAX_BUCKETS, MAX_PROBES};
use super::image_buckets::{FixedImage, ImageBuckets, Shape, Usage};
use super::stage::StageParams;

/// `prelude.wgsl`: the directives every shader that reads the group opens with.
const PRELUDE: &str = include_str!("../prelude.wgsl");
/// `tables.wgsl`: the group's declarations.
const TABLES: &str = include_str!("../tables.wgsl");

/// A shader that reads the tables: the prelude, the declarations, then
/// `parts` (the shader's own source and its libraries), in that order.
pub fn table_shader(parts: &[&str]) -> String {
    [PRELUDE, TABLES]
        .into_iter()
        .chain(parts.iter().copied())
        .collect()
}

/// A material: its uniform and the handles of its colour, normal, specular
/// and detail maps.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct MaterialRecord {
    pub uniform: MaterialUniform,
    pub images: [u32; 4],
}

/// What lights a surface: its four lightmap page handles, the probe's
/// index in `probes` and the light's in `lights`. The model volume path is
/// the pipeline's (`fs_cod4_model`), not the record's.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct LightingRecord {
    pub pages: [u32; 4],
    pub probe: u32,
    pub light: u32,
    pub _pad: [u32; 2],
}

/// A lit draw's source: indices into `materials`, `lighting` and `transforms`.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct WorldRecord {
    pub material: u32,
    pub lighting: u32,
    pub transform: u32,
    pub _pad: u32,
}

/// An entity stage: its params and the handles of its group 3 maps 1-3.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct StageRecord {
    pub params: StageParams,
    pub maps: [u32; 3],
    pub _pad: u32,
}

/// One drawn instance of a stage: indices into `instances` and `stages`,
/// and the resolved image handle.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct EntRecord {
    pub instance: u32,
    pub stage: u32,
    pub image: u32,
    pub _pad: u32,
}

// tables.wgsl's structs have these spans (`wgsl_records_match_rust_sizes`).
const _: () = assert!(size_of::<MaterialRecord>() == 80);
const _: () = assert!(size_of::<LightingRecord>() == 32);
const _: () = assert!(size_of::<WorldRecord>() == 16);
const _: () = assert!(size_of::<StageRecord>() == 352);
const _: () = assert!(size_of::<EntRecord>() == 16);

/// A growable GPU array of records: the rows live on the CPU, and
/// [`Self::flush`] writes the span that changed since the last flush.
pub struct Table<T: Pod> {
    rows: Vec<T>,
    written: Written<T>,
    buffer: wgpu::Buffer,
    /// Rows the buffer holds.
    capacity: u32,
    label: &'static str,
    usage: wgpu::BufferUsages,
    /// A [`Self::reserve`] replaced the buffer since [`Self::take_replaced`].
    replaced: bool,
    /// [`Self::push_reserved`] calls refused since the last [`Self::truncate`].
    refused: u32,
}

impl<T: Pod> Table<T> {
    /// A table of `capacity` rows (at least one: a binding needs bytes),
    /// its buffer `STORAGE | COPY_DST | extra`.
    pub fn new(
        device: &wgpu::Device,
        label: &'static str,
        capacity: u32,
        extra: wgpu::BufferUsages,
    ) -> Self {
        let usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | extra;
        let capacity = capacity.max(1);
        Table {
            rows: Vec::new(),
            written: Written::default(),
            buffer: make_buffer::<T>(device, label, capacity, usage),
            capacity,
            label,
            usage,
            replaced: false,
            refused: 0,
        }
    }

    /// Appends a row and returns its index. A push past the reserved rows
    /// is for [`Self::reserve`] to cover before [`Self::flush`].
    pub fn push(&mut self, v: T) -> u32 {
        self.rows.push(v);
        self.rows.len() as u32 - 1
    }

    pub fn set(&mut self, i: u32, v: T) {
        self.rows[i as usize] = v;
    }

    pub fn get(&self, i: u32) -> &T {
        &self.rows[i as usize]
    }

    /// Appends `rows` when they fit the reserved capacity and returns the
    /// first one's index; past it appends nothing and counts the refusal.
    pub fn push_reserved(&mut self, rows: impl ExactSizeIterator<Item = T>) -> Option<u32> {
        let first = self.len();
        if u64::from(first) + rows.len() as u64 > u64::from(self.capacity) {
            self.refused += 1;
            return None;
        }
        self.rows.extend(rows);
        Some(first)
    }

    /// Drops the rows from `len` on and the refused count. The buffer
    /// keeps its bytes.
    pub fn truncate(&mut self, len: u32) {
        self.rows.truncate(len as usize);
        self.refused = 0;
    }

    /// [`Self::push_reserved`] calls refused since the last [`Self::truncate`]:
    /// for the entity records, the draws skipped past their reserve.
    pub fn refused(&self) -> u32 {
        self.refused
    }

    pub fn len(&self) -> u32 {
        self.rows.len() as u32
    }

    #[cfg(test)]
    pub fn rows(&self) -> &[T] {
        &self.rows
    }

    pub fn buffer(&self) -> &wgpu::Buffer {
        &self.buffer
    }

    /// Grows the buffer to hold `n` rows. The new buffer is empty, so the
    /// next flush writes every row. Returns whether it replaced the buffer,
    /// which makes the group that binds it stale.
    pub fn reserve(&mut self, device: &wgpu::Device, n: u32) -> bool {
        if n <= self.capacity {
            return false;
        }
        self.capacity = n.max(self.capacity.saturating_mul(2));
        self.buffer = make_buffer::<T>(device, self.label, self.capacity, self.usage);
        self.written = Written::default();
        self.replaced = true;
        true
    }

    /// [`Self::reserve`] for the rows pushed.
    pub fn reserve_rows(&mut self, device: &wgpu::Device) {
        self.reserve(device, self.len());
    }

    /// Whether [`Self::reserve`] replaced the buffer since the last call.
    fn take_replaced(&mut self) -> bool {
        std::mem::take(&mut self.replaced)
    }

    /// Writes the rows that changed since the last flush and returns the
    /// bytes written. Never grows: rows past the capacity are not written.
    pub fn flush(&mut self, queue: &wgpu::Queue) -> usize {
        debug_assert!(
            self.rows.len() <= self.capacity as usize,
            "{}: {} rows past a capacity of {}",
            self.label,
            self.rows.len(),
            self.capacity
        );
        let n = self.rows.len().min(self.capacity as usize);
        self.written.write(queue, &self.buffer, &self.rows[..n])
    }
}

fn make_buffer<T>(
    device: &wgpu::Device,
    label: &str,
    rows: u32,
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: u64::from(rows) * size_of::<T>() as u64,
        usage,
        mapped_at_creation: false,
    })
}

/// The four plain texture bindings of the group.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Plain {
    EntProbes,
    GridWeights,
    ModelVolume,
    EntVolume,
}

/// A 1x1 black texture seen as `dim`: a cube, a one-cube array or a volume.
fn black(device: &wgpu::Device, label: &str, dim: wgpu::TextureViewDimension) -> wgpu::TextureView {
    use wgpu::TextureViewDimension as D;
    let (dimension, layers, binding_dim) = match dim {
        D::Cube | D::CubeArray => (wgpu::TextureDimension::D2, 6, Some(dim)),
        D::D3 => (wgpu::TextureDimension::D3, 1, None),
        _ => unreachable!("black {dim:?}"),
    };
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: layers,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: binding_dim,
        })
        .create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(dim),
            ..Default::default()
        })
}

/// The black defaults a reset puts back.
struct Blacks {
    cube: wgpu::TextureView,
    cube_array: wgpu::TextureView,
    volume: wgpu::TextureView,
}

/// The tables group and what it binds.
pub struct Tables {
    pub layout: wgpu::BindGroupLayout,
    pub group: wgpu::BindGroup,
    pub images: ImageBuckets,
    /// The world's probe cubes; index 0 is the black cube. Grows through
    /// [`Self::push_probe`].
    pub probes: Vec<wgpu::TextureView>,
    pub materials: Table<MaterialRecord>,
    pub lights: Table<SunUniform>,
    pub lighting: Table<LightingRecord>,
    pub world_records: Table<WorldRecord>,
    /// Row 0 is the identity.
    pub transforms: Table<[f32; 16]>,
    /// One row per entity stage slot (`entity_material::EntStageDraw::slot`).
    pub stages: Table<StageRecord>,
    /// The frame's entity records, pushed while the frame encodes, which
    /// borrows the renderer shared.
    pub ent_records: std::cell::RefCell<Table<EntRecord>>,
    /// The frame's entity instances.
    pub instances: Table<InstanceRaw>,
    pub ent_probes: wgpu::TextureView,
    pub grid_weights: wgpu::TextureView,
    pub model_volume: wgpu::TextureView,
    pub ent_volume: wgpu::TextureView,
    black: Blacks,
    /// Probes the group was built with.
    bound_probes: usize,
    /// A plain view or a reset changed what the group should bind.
    stale: bool,
}

impl Tables {
    /// The group with empty tables, the fixed images, one black probe and
    /// black plain textures.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        use wgpu::TextureViewDimension as D;
        let rgba = |texel: u8| FixedImage {
            shape: Shape {
                format: wgpu::TextureFormat::Rgba8Unorm,
                width: 1,
                height: 1,
                mips: 1,
            },
            texels: vec![texel; 4],
        };
        let images = ImageBuckets::new(
            device,
            queue,
            [
                rgba(255),
                rgba(0),
                // .wy 0.5: the identity normal map
                rgba(128),
                FixedImage {
                    shape: Shape {
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        width: 32,
                        height: 32,
                        mips: 1,
                    },
                    texels: lightmap_weights(),
                },
                FixedImage {
                    shape: Shape {
                        format: wgpu::TextureFormat::R8Unorm,
                        width: 32,
                        height: 256,
                        mips: 1,
                    },
                    texels: specularity_map(),
                },
            ],
        );
        let black = Blacks {
            cube: black(device, "black probe", D::Cube),
            cube_array: black(device, "black cube array", D::CubeArray),
            volume: black(device, "black volume", D::D3),
        };
        let none = wgpu::BufferUsages::empty();
        let mut transforms = Table::new(device, "transforms table", 64, none);
        transforms.push(glam::Mat4::IDENTITY.to_cols_array());
        let layout = make_layout(device);
        let probes = vec![black.cube.clone()];
        let mut t = Tables {
            materials: Table::new(device, "materials table", 256, none),
            lights: Table::new(device, "lights table", 64, none),
            lighting: Table::new(device, "lighting table", 256, none),
            world_records: Table::new(device, "world records table", 1024, none),
            transforms,
            stages: Table::new(device, "stages table", 256, none),
            ent_records: Table::new(device, "ent records table", 1024, none).into(),
            instances: Table::new(device, "instances table", 256, none),
            ent_probes: black.cube_array.clone(),
            grid_weights: black.cube_array.clone(),
            model_volume: black.volume.clone(),
            ent_volume: black.volume.clone(),
            group: placeholder_group(device),
            layout,
            images,
            probes,
            black,
            bound_probes: 0,
            stale: true,
        };
        t.rebuild(device);
        t
    }

    /// Adds `view` to the probe array and returns its index; the black
    /// cube's, 0, when the array is full.
    pub fn push_probe(&mut self, view: wgpu::TextureView) -> u32 {
        if self.probes.len() >= MAX_PROBES as usize {
            return 0;
        }
        self.probes.push(view);
        self.probes.len() as u32 - 1
    }

    /// Binds `view` in place of a plain texture.
    pub fn set_plain(&mut self, which: Plain, view: wgpu::TextureView) {
        *match which {
            Plain::EntProbes => &mut self.ent_probes,
            Plain::GridWeights => &mut self.grid_weights,
            Plain::ModelVolume => &mut self.model_volume,
            Plain::EntVolume => &mut self.ent_volume,
        } = view;
        self.stale = true;
    }

    /// Rebuilds the group when a reserve replaced a buffer, the images or
    /// the probes changed, or a plain view did. Call once a frame, before
    /// any encoding.
    pub fn prepare(&mut self, device: &wgpu::Device) {
        // every table is asked: each clears its own flag
        let replaced = [
            self.materials.take_replaced(),
            self.lights.take_replaced(),
            self.lighting.take_replaced(),
            self.world_records.take_replaced(),
            self.transforms.take_replaced(),
            self.stages.take_replaced(),
            self.ent_records.get_mut().take_replaced(),
            self.instances.take_replaced(),
        ]
        .contains(&true);
        if replaced || self.stale || self.images.dirty() || self.probes.len() != self.bound_probes {
            self.rebuild(device);
        }
    }

    fn rebuild(&mut self, device: &wgpu::Device) {
        let buckets = self.images.views();
        let probes: Vec<&wgpu::TextureView> = self.probes.iter().collect();
        let ent_records = self.ent_records.borrow();
        fn buf(binding: u32, b: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry {
                binding,
                resource: b.as_entire_binding(),
            }
        }
        fn view(binding: u32, v: &wgpu::TextureView) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry {
                binding,
                resource: wgpu::BindingResource::TextureView(v),
            }
        }
        self.group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tables group"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureViewArray(&buckets),
                },
                buf(1, self.materials.buffer()),
                buf(2, self.lights.buffer()),
                buf(3, self.lighting.buffer()),
                buf(4, self.world_records.buffer()),
                buf(5, self.transforms.buffer()),
                buf(6, self.stages.buffer()),
                buf(7, ent_records.buffer()),
                buf(8, self.instances.buffer()),
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::TextureViewArray(&probes),
                },
                view(10, &self.ent_probes),
                view(11, &self.grid_weights),
                view(12, &self.model_volume),
                view(13, &self.ent_volume),
            ],
        });
        self.bound_probes = probes.len();
        self.stale = false;
        self.images.clear_dirty();
    }

    /// Shrinks the image buckets to their use (`ImageBuckets::fit_plan`),
    /// a batch at a time: after each batch but the last the group lets go
    /// of the old arrays and the GPU finishes, so they are freed before the
    /// next batch allocates. What the buckets held before; `None` once a
    /// load.
    pub fn fit_images(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Usage> {
        let (before, batches) = self.images.fit_plan()?;
        for (i, batch) in batches.iter().enumerate() {
            self.images.fit_batch(device, queue, batch);
            if i + 1 < batches.len() {
                self.rebuild(device);
                let _ = device.poll(wgpu::PollType::wait_indefinitely());
            }
        }
        Some(before)
    }

    /// Grows the world's tables to the rows a map load pushed, before the
    /// frame's [`Self::prepare`].
    pub fn reserve_world(&mut self, device: &wgpu::Device) {
        self.materials.reserve_rows(device);
        self.lights.reserve_rows(device);
        self.lighting.reserve_rows(device);
        self.world_records.reserve_rows(device);
        self.transforms.reserve_rows(device);
    }

    /// Writes every table's changed rows. Call after encoding, before the
    /// submit: the queue applies the writes ahead of the submit's commands.
    /// Reports the entity draws skipped past the records' reserve to the
    /// profiler.
    pub fn flush(&mut self, queue: &wgpu::Queue) {
        crate::frame_prof::count(
            crate::frame_prof::Count::SkippedDraws,
            self.ent_records.get_mut().refused() as usize,
        );
        self.materials.flush(queue);
        self.lights.flush(queue);
        self.lighting.flush(queue);
        self.world_records.flush(queue);
        self.transforms.flush(queue);
        self.stages.flush(queue);
        self.ent_records.get_mut().flush(queue);
        self.instances.flush(queue);
    }

    /// A map unload: empties the world's and the entities' tables, the
    /// world's probes and volume, and drops every image but the fixed
    /// ones. The entities' plain textures stay: the entity materials own
    /// them, and a load rebinds the probes (`EntityMaterials::set_probes`).
    pub fn reset(&mut self) {
        self.materials.truncate(0);
        self.lights.truncate(0);
        self.lighting.truncate(0);
        self.world_records.truncate(0);
        self.transforms.truncate(1);
        self.probes.truncate(1);
        self.model_volume = self.black.volume.clone();
        self.stages.truncate(0);
        self.ent_records.get_mut().truncate(0);
        self.instances.truncate(0);
        self.images.reset();
        self.stale = true;
    }
}

/// A group of nothing, in the group's place until the first rebuild.
fn placeholder_group(device: &wgpu::Device) -> wgpu::BindGroup {
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("tables placeholder layout"),
        entries: &[],
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("tables placeholder group"),
        layout: &layout,
        entries: &[],
    })
}

fn make_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    use wgpu::TextureViewDimension as D;
    let stages = wgpu::ShaderStages::VERTEX_FRAGMENT;
    let texture = |binding, view_dimension, count: Option<u32>| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: stages,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension,
            multisampled: false,
        },
        count: count.and_then(NonZeroU32::new),
    };
    let storage = |binding| {
        super::gpu_util::buffer(
            binding,
            stages,
            wgpu::BufferBindingType::Storage { read_only: true },
            false,
            None,
        )
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("tables layout"),
        entries: &[
            // both arrays are partially bound: the views are the buckets and
            // probes loaded so far
            texture(0, D::D2Array, Some(MAX_BUCKETS)),
            storage(1),
            storage(2),
            storage(3),
            storage(4),
            storage(5),
            storage(6),
            storage(7),
            storage(8),
            texture(9, D::Cube, Some(MAX_PROBES)),
            texture(10, D::CubeArray, None),
            texture(11, D::CubeArray, None),
            texture(12, D::D3, None),
            texture(13, D::D3, None),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::headless::test_device;
    use wgpu::naga;

    /// The span of tables.wgsl's struct `name`.
    fn span(module: &naga::Module, name: &str) -> u32 {
        module
            .types
            .iter()
            .find_map(|(_, ty)| match (&ty.name, &ty.inner) {
                (Some(n), naga::TypeInner::Struct { span, .. }) if n == name => Some(*span),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no struct {name}"))
    }

    #[test]
    fn wgsl_records_match_rust_sizes() {
        let src = [PRELUDE, TABLES].concat();
        let module = naga::front::wgsl::parse_str(&src).unwrap();
        for (name, size) in [
            ("MaterialRecord", size_of::<MaterialRecord>()),
            ("LightingRecord", size_of::<LightingRecord>()),
            ("WorldRecord", size_of::<WorldRecord>()),
            ("StageRecord", size_of::<StageRecord>()),
            ("EntRecord", size_of::<EntRecord>()),
            ("Sun", size_of::<SunUniform>()),
            ("InstanceRaw", size_of::<InstanceRaw>()),
        ] {
            assert_eq!(span(&module, name) as usize, size, "{name}");
        }
        assert_eq!(size_of::<MaterialRecord>(), 80);
        assert_eq!(size_of::<StageRecord>(), 352);
        assert_eq!(size_of::<SunUniform>(), 624);
    }

    /// The fixed handles tables.wgsl names are `image_buckets`' own.
    #[test]
    fn wgsl_fixed_handles_match_rust() {
        use super::super::image_buckets::{LIGHTMAP_WEIGHTS, SPECULARITY};
        let src = [PRELUDE, TABLES].concat();
        let module = naga::front::wgsl::parse_str(&src).unwrap();
        let value = |name: &str| {
            let (_, c) = (module.constants.iter())
                .find(|(_, c)| c.name.as_deref() == Some(name))
                .unwrap_or_else(|| panic!("no const {name}"));
            match module.global_expressions[c.init] {
                naga::Expression::Literal(naga::Literal::U32(v)) => v,
                ref e => panic!("{name}: {e:?}"),
            }
        };
        assert_eq!(value("IMG_LIGHTMAP_WEIGHTS"), LIGHTMAP_WEIGHTS.0);
        assert_eq!(value("IMG_SPECULARITY"), SPECULARITY.0);
    }

    /// `img` samples under a branch on a stored value, which WGSL's
    /// derivative uniformity analysis rejects unless the prelude turns it
    /// off. Naga 31 does not check derivative uniformity in a fragment
    /// stage yet, so this guards the prelude against a naga that does.
    #[test]
    fn table_shader_validates_a_divergent_img_call() {
        let source = table_shader(&[r#"
@group(0) @binding(0) var samp: sampler;
struct In { @builtin(position) pos: vec4<f32>, @location(0) @interpolate(flat) rec: u32 };
@fragment fn fs(i: In) -> @location(0) vec4<f32> {
    var c = vec4<f32>(0.0);
    if materials[i.rec].images.x != 0u {
        c = img(lighting[i.rec].pages.x, samp, vec2<f32>(0.5));
    }
    return c;
}
"#]);
        let module = naga::front::wgsl::parse_str(&source).unwrap();
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    }

    fn read<T: Pod>(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        from: &wgpu::Buffer,
        n: usize,
    ) -> Vec<T> {
        let size = (n * size_of::<T>()) as u64;
        let out = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(from, 0, &out, 0, size);
        queue.submit([enc.finish()]);
        out.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let mapped = out.get_mapped_range(..).unwrap();
        bytemuck::cast_slice(&mapped).to_vec()
    }

    fn world(n: u32) -> WorldRecord {
        WorldRecord {
            material: n,
            lighting: n + 10,
            transform: n + 20,
            _pad: 0,
        }
    }

    #[test]
    fn table_reserve_keeps_rows_and_reports_growth() {
        let Some((device, queue)) = test_device() else {
            return;
        };
        let mut t = Table::<WorldRecord>::new(&device, "test", 2, wgpu::BufferUsages::COPY_SRC);
        let rows = [world(1), world(2), world(3)];
        for r in rows {
            t.push(r);
        }
        assert!(t.reserve(&device, 3));
        assert!(!t.reserve(&device, 3), "a fit does not replace the buffer");
        t.flush(&queue);
        assert_eq!(read::<WorldRecord>(&device, &queue, t.buffer(), 3), rows);
        // a later set writes only its row, over the earlier ones
        t.set(1, world(9));
        t.flush(&queue);
        assert_eq!(
            read::<WorldRecord>(&device, &queue, t.buffer(), 3),
            [world(1), world(9), world(3)]
        );
    }

    /// An entity draw whose records do not fit the reserve is counted, and
    /// the frame's truncate clears the count.
    #[test]
    fn records_past_the_reserve_count_as_skipped() {
        use crate::renderer::dynamic::RecordSink;
        let Some((device, _queue)) = test_device() else {
            return;
        };
        let mut t = Table::<EntRecord>::new(&device, "test", 3, wgpu::BufferUsages::empty());
        let recs = |n: usize| std::iter::repeat_n(EntRecord::zeroed(), n);
        assert_eq!(t.push_records(recs(2)), Some(0));
        assert_eq!(t.push_records(recs(2)), None, "two rows past the third");
        assert_eq!(t.push_records(recs(1)), Some(2));
        assert_eq!(t.push_records(recs(1)), None);
        assert_eq!((t.len(), t.refused()), (3, 2));
        t.truncate(0);
        assert_eq!(t.refused(), 0);
    }

    /// The group builds with partially bound arrays, `prepare` rebuilds it
    /// after a grow, and a shader of `table_shader` matches the layout and
    /// draws without a validation error.
    #[test]
    fn tables_group_binds_and_draws() {
        let Some((device, queue)) = test_device() else {
            return;
        };
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut t = Tables::new(&device, &queue);
        t.world_records.push(world(0));
        t.ent_records.get_mut().push(EntRecord::zeroed());
        t.instances.push(InstanceRaw::zeroed());
        t.lighting.push(LightingRecord::zeroed());
        t.materials.push(MaterialRecord::zeroed());
        t.stages.push(StageRecord::zeroed());
        t.lights.push(SunUniform::zeroed());
        assert!(t.world_records.reserve(&device, 5000));
        let probe = t.push_probe(black(&device, "probe", wgpu::TextureViewDimension::Cube));
        assert_eq!(probe, 1);
        t.prepare(&device);
        assert!(!t.stale && t.bound_probes == 2);

        let source = table_shader(&[r#"
@group(0) @binding(0) var samp: sampler;
struct Out { @builtin(position) pos: vec4<f32>, @location(0) @interpolate(flat) rec: u32 };
@vertex fn vs(@builtin(vertex_index) v: u32, @builtin(instance_index) i: u32) -> Out {
    let w = world_records[i];
    let e = ent_records[i];
    let m = materials[w.material].uniform.flags.x + stages[e.stage].params.flags;
    let x = transforms[w.transform] * instances[e.instance].transform
        * vec4<f32>(f32(v & 1u), f32(v >> 1u), 0.0, 1.0);
    return Out(x * f32(m + 1u), i);
}
@fragment fn fs(o: Out) -> @location(0) vec4<f32> {
    let l = lighting[o.rec];
    var c = img(l.pages.x, samp, vec2<f32>(0.5)) * f32(img_levels(l.pages.x));
    c += textureSample(probes[l.probe], samp, vec3<f32>(1.0, 0.0, 0.0));
    c += textureSample(ent_probes, samp, vec3<f32>(1.0, 0.0, 0.0), 0);
    c += textureSample(grid_weights, samp, vec3<f32>(1.0, 0.0, 0.0), 0);
    c += textureSample(model_volume, samp, vec3<f32>(0.5));
    c += textureSample(ent_volume, samp, vec3<f32>(0.5));
    return c + lights[l.light].dir;
}
"#]);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tables test"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let g0 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[super::super::gpu_util::filtering_sampler(0)],
        });
        let sampler = device.create_sampler(&Default::default());
        let g0_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &g0,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Sampler(&sampler),
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&g0), Some(&t.layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::TextureFormat::Rgba8Unorm.into())],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let target = device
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
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&Default::default());
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations::default(),
                })],
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &g0_bg, &[]);
            pass.set_bind_group(1, &t.group, &[]);
            pass.draw(0..4, 0..1);
        }
        t.flush(&queue);
        queue.submit([enc.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let error = pollster::block_on(scope.pop());
        assert!(error.is_none(), "{error:?}");
    }

    #[test]
    fn resets_leave_the_identity_and_the_black_probe() {
        let Some((device, queue)) = test_device() else {
            return;
        };
        let mut t = Tables::new(&device, &queue);
        t.transforms.push([2.0; 16]);
        t.world_records.push(world(1));
        t.stages.push(StageRecord::zeroed());
        t.push_probe(black(&device, "probe", wgpu::TextureViewDimension::Cube));
        t.reset();
        assert_eq!(
            (
                t.transforms.len(),
                t.world_records.len(),
                t.stages.len(),
                t.probes.len()
            ),
            (1, 0, 0, 1)
        );
        t.prepare(&device);
        assert_eq!(t.bound_probes, 1);
    }
}
