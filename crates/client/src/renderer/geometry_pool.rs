//! Every entity and view model LOD's vertices and `u16` indices in one
//! vertex and one index buffer, so the entity draws bind their geometry
//! once a pass section. Each surface keeps its own base vertex, offset
//! into the pool, so `u16` indices hold past 65536 vertices.

use super::VmVert;

const VERT_SIZE: u64 = size_of::<VmVert>() as u64;
const INDEX_SIZE: u64 = size_of::<u16>() as u64;

/// A fresh pool's vertices: 4 MiB of them.
pub(super) const START_VERTS: u32 = (4 << 20) / VERT_SIZE as u32;
/// A fresh pool's indices: 1 MiB of them.
pub(super) const START_INDICES: u32 = (1 << 20) / INDEX_SIZE as u32;

/// The pool's two buffers, their capacities and the rows used, in
/// vertices and indices. An alloc's indices start on a 4-byte boundary.
pub struct GeometryPool {
    vertex: wgpu::Buffer,
    index: wgpu::Buffer,
    vcap: u32,
    icap: u32,
    vlen: u32,
    ilen: u32,
}

/// Where one alloc's rows start: its surfaces' base vertex and first
/// index are these plus their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoolRange {
    pub base_vertex: i32,
    pub first_index: u32,
}

fn buffer(device: &wgpu::Device, index: bool, size: u64) -> wgpu::Buffer {
    let (label, usage) = match index {
        false => ("entity vertex pool", wgpu::BufferUsages::VERTEX),
        true => ("entity index pool", wgpu::BufferUsages::INDEX),
    };
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: usage | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

/// `buf` (holding `len` of `cap` rows of `size` bytes) grown to hold `need`
/// rows: to twice its size or `need`, whichever is larger, within the
/// device's buffer limit. The old rows move by a GPU copy on its own
/// submit, ahead of any `write_buffer` into the new buffer.
fn grow(
    (device, queue): (&wgpu::Device, &wgpu::Queue),
    (buf, cap): (&mut wgpu::Buffer, &mut u32),
    (len, need, size, index): (u32, u32, u64, bool),
) {
    if need <= *cap {
        return;
    }
    let max = (device.limits().max_buffer_size / size).min(u64::from(u32::MAX)) as u32;
    // index rows go in pairs: a buffer's size is whole words
    let new_cap = need.max(cap.saturating_mul(2).min(max)).next_multiple_of(2);
    let new = buffer(device, index, u64::from(new_cap) * size);
    if len > 0 {
        let mut enc = device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(buf, 0, &new, 0, u64::from(len) * size);
        queue.submit([enc.finish()]);
    }
    *buf = new;
    *cap = new_cap;
}

impl GeometryPool {
    /// A pool with room for `verts` vertices and `indices` indices.
    pub fn new(device: &wgpu::Device, verts: u32, indices: u32) -> Self {
        let vcap = verts.max(1);
        let icap = indices.max(2).next_multiple_of(2);
        GeometryPool {
            vertex: buffer(device, false, u64::from(vcap) * VERT_SIZE),
            index: buffer(device, true, u64::from(icap) * INDEX_SIZE),
            vcap,
            icap,
            vlen: 0,
            ilen: 0,
        }
    }

    /// Grows the buffers ahead of a batch of allocs of `verts` vertices
    /// and `indices` indices in all, so the batch copies the old rows at
    /// most once.
    pub fn reserve(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        verts: u32,
        indices: u32,
    ) {
        let gpu = (device, queue);
        let need = self.vlen + verts;
        grow(
            gpu,
            (&mut self.vertex, &mut self.vcap),
            (self.vlen, need, VERT_SIZE, false),
        );
        let need = self.ilen + indices.next_multiple_of(2);
        grow(
            gpu,
            (&mut self.index, &mut self.icap),
            (self.ilen, need, INDEX_SIZE, true),
        );
    }

    /// Writes `verts` and `indices` after the rows in use, growing the
    /// buffers first when they are full. The indices are `verts`' own,
    /// from 0; the range's base vertex offsets them.
    pub fn alloc(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        verts: &[VmVert],
        indices: &[u16],
    ) -> PoolRange {
        let padded = indices.len().next_multiple_of(2) as u32;
        self.reserve(device, queue, verts.len() as u32, padded);
        let at = PoolRange {
            base_vertex: self.vlen as i32,
            first_index: self.ilen,
        };
        if !verts.is_empty() {
            let offset = u64::from(self.vlen) * VERT_SIZE;
            queue.write_buffer(&self.vertex, offset, bytemuck::cast_slice(verts));
        }
        if !indices.is_empty() {
            let offset = u64::from(self.ilen) * INDEX_SIZE;
            // `write_buffer` takes whole words
            match indices.len() % 2 {
                0 => queue.write_buffer(&self.index, offset, bytemuck::cast_slice(indices)),
                _ => {
                    let mut words = indices.to_vec();
                    words.push(0);
                    queue.write_buffer(&self.index, offset, bytemuck::cast_slice(&words));
                }
            }
        }
        self.vlen += verts.len() as u32;
        self.ilen += padded;
        at
    }

    /// A map unload: the next alloc starts from the buffers' start. The
    /// buffers keep their size.
    pub fn reset(&mut self) {
        self.vlen = 0;
        self.ilen = 0;
    }

    pub fn vertex(&self) -> &wgpu::Buffer {
        &self.vertex
    }

    pub fn index(&self) -> &wgpu::Buffer {
        &self.index
    }

    /// The pool's buffers, for the entity runs of [`super::RunEncoder`].
    pub fn geometry(&self) -> super::GeometryBufs<'_> {
        super::GeometryBufs {
            world: None,
            pool: Some(super::GeomBuf {
                vertices: &self.vertex,
                indices: &self.index,
                format: wgpu::IndexFormat::Uint16,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::headless::{Need, test_device};

    fn vert(n: u32) -> VmVert {
        let f = n as f32;
        VmVert {
            pos: [f, f + 0.5, -f],
            normal: [0.0, 0.0, 1.0],
            uv: [f, 1.0],
            bone_indices: [(n % 7) as u8, 0, 0, 0],
            bone_weights: [1.0, 0.0, 0.0, 0.0],
            color: [n as u8; 4],
            tangent: [0.0; 3],
            binormal: [0.0; 3],
        }
    }

    /// `n` bytes of `from` from `at`.
    fn read(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        from: &wgpu::Buffer,
        at: u64,
        n: u64,
    ) -> Vec<u8> {
        let size = n.next_multiple_of(4);
        let out = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(from, at, &out, 0, size);
        queue.submit([enc.finish()]);
        out.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let mapped = out.get_mapped_range(..).unwrap();
        mapped[..n as usize].to_vec()
    }

    fn read_verts(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        p: &GeometryPool,
        r: PoolRange,
        n: usize,
    ) -> Vec<u8> {
        let at = r.base_vertex as u64 * VERT_SIZE;
        read(device, queue, p.vertex(), at, n as u64 * VERT_SIZE)
    }

    fn read_indices(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        p: &GeometryPool,
        r: PoolRange,
        n: usize,
    ) -> Vec<u16> {
        let at = u64::from(r.first_index) * INDEX_SIZE;
        let bytes = read(device, queue, p.index(), at, n as u64 * INDEX_SIZE);
        bytemuck::pod_collect_to_vec(&bytes)
    }

    #[test]
    fn alloc_keeps_old_rows_across_growth() {
        let Some((device, queue)) = test_device(Need::Any) else {
            return;
        };
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut p = GeometryPool::new(&device, 8, 8);
        let (va, ia): (Vec<_>, Vec<u16>) = ((0..6).map(vert).collect(), vec![0, 1, 2, 3, 4, 5]);
        let (vb, ib): (Vec<_>, Vec<u16>) = ((10..16).map(vert).collect(), vec![5, 4, 3, 2, 1, 0]);
        let a = p.alloc(&device, &queue, &va, &ia);
        let b = p.alloc(&device, &queue, &vb, &ib);
        assert!(p.vcap > 8 && p.icap > 8, "the second alloc grows the pool");
        assert_eq!(
            a,
            PoolRange {
                base_vertex: 0,
                first_index: 0
            }
        );
        assert_eq!(b.base_vertex, 6);
        let bytes = |v: &[VmVert]| bytemuck::cast_slice::<_, u8>(v).to_vec();
        assert_eq!(read_verts(&device, &queue, &p, a, 6), bytes(&va));
        assert_eq!(read_verts(&device, &queue, &p, b, 6), bytes(&vb));
        assert_eq!(read_indices(&device, &queue, &p, a, 6), ia);
        assert_eq!(read_indices(&device, &queue, &p, b, 6), ib);
        assert!(pollster::block_on(scope.pop()).is_none());
    }

    #[test]
    fn u16_indices_hold_past_65536_vertices() {
        let Some((device, queue)) = test_device(Need::Any) else {
            return;
        };
        let mut p = GeometryPool::new(&device, 8, 8);
        let many: Vec<_> = (0..70000).map(vert).collect();
        p.alloc(&device, &queue, &many, &[]);
        let few: Vec<_> = (0..10).map(vert).collect();
        let r = p.alloc(&device, &queue, &few, &[0, 1, 2]);
        assert_eq!(r.base_vertex, 70000);
        assert_eq!(read_indices(&device, &queue, &p, r, 3), [0, 1, 2]);
        let bytes = bytemuck::cast_slice::<_, u8>(&few).to_vec();
        assert_eq!(read_verts(&device, &queue, &p, r, 10), bytes);
    }

    #[test]
    fn reset_starts_from_zero() {
        let Some((device, queue)) = test_device(Need::Any) else {
            return;
        };
        let mut p = GeometryPool::new(&device, 8, 8);
        let v: Vec<_> = (0..5).map(vert).collect();
        p.alloc(&device, &queue, &v, &[0, 1, 2]);
        p.reset();
        let r = p.alloc(&device, &queue, &v, &[0, 1, 2]);
        assert_eq!(
            r,
            PoolRange {
                base_vertex: 0,
                first_index: 0
            }
        );
    }
}
