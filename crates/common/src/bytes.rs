//! Little-endian reads off a file's bytes: [`Reader`] checks each one, the `*_at` functions read a
//! record whose size the caller has checked.

use anyhow::{Result, ensure};
use glam::Vec3;

/// A cursor whose every read fails, never panics, past the end.
pub struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    pub fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        ensure!(
            n <= self.remaining(),
            "short read of {n} at {}/{}",
            self.pos,
            self.data.len()
        );
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    pub fn take<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.bytes(N)?.try_into().expect("N bytes"))
    }

    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.take::<1>()?[0])
    }

    pub fn i8(&mut self) -> Result<i8> {
        Ok(i8::from_le_bytes(self.take()?))
    }

    pub fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take()?))
    }

    pub fn i16(&mut self) -> Result<i16> {
        Ok(i16::from_le_bytes(self.take()?))
    }

    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take()?))
    }

    pub fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.take()?))
    }

    pub fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.take()?))
    }

    pub fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_le_bytes(self.take()?))
    }

    pub fn f32s<const N: usize>(&mut self) -> Result<[f32; N]> {
        let mut out = [0.0; N];
        for v in &mut out {
            *v = self.f32()?;
        }
        Ok(out)
    }

    pub fn vec3(&mut self) -> Result<Vec3> {
        Ok(Vec3::from_array(self.f32s()?))
    }

    /// The bytes up to the next NUL, which is read too; the caller picks the encoding.
    pub fn cstr(&mut self) -> Result<&'a [u8]> {
        let rest = &self.data[self.pos..];
        let len = rest.iter().position(|&b| b == 0);
        let Some(len) = len else {
            anyhow::bail!("unterminated string at {}", self.pos);
        };
        self.pos += len + 1;
        Ok(&rest[..len])
    }

    /// `n` when that many items of at least `item_size` bytes can still follow: ask before a count
    /// from the file sizes an allocation.
    pub fn count(&self, n: usize, item_size: usize, what: &str) -> Result<usize> {
        ensure!(
            n.checked_mul(item_size)
                .is_some_and(|b| b <= self.remaining()),
            "{n} {what} run past the end"
        );
        Ok(n)
    }

    pub fn end(&self, what: &str) -> Result<()> {
        ensure!(
            self.remaining() == 0,
            "{what}: {} trailing bytes",
            self.remaining()
        );
        Ok(())
    }
}

pub fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

pub fn i16_at(b: &[u8], o: usize) -> i16 {
    u16_at(b, o) as i16
}

pub fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

pub fn i32_at(b: &[u8], o: usize) -> i32 {
    u32_at(b, o) as i32
}

pub fn f32_at(b: &[u8], o: usize) -> f32 {
    f32::from_bits(u32_at(b, o))
}

pub fn vec3_at(b: &[u8], o: usize) -> [f32; 3] {
    [f32_at(b, o), f32_at(b, o + 4), f32_at(b, o + 8)]
}

#[cfg(test)]
mod tests {
    use super::Reader;

    #[test]
    fn a_count_the_bytes_left_cannot_hold_is_refused() {
        let mut r = Reader::new(&[0; 8]);
        r.u16().unwrap();
        assert_eq!(r.count(3, 2, "keys").unwrap(), 3);
        assert!(r.count(4, 2, "keys").is_err());
        assert!(
            r.count(usize::MAX, 2, "keys").is_err(),
            "a product that wraps"
        );
        assert!(r.u32().is_ok() && r.u32().is_err() && r.end("file").is_err());
    }
}
