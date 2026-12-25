//! Self-pins for the pmove tests: a run's FNV-1a digest. The values are the
//! model's own, not retail's; `cod4_moves_ab` is the retail gate.
//! `PIN_DUMP=<dir>` writes the steps of every pin the run checks to
//! `<dir>/<name>.txt`: a `#` line of field names, then a line of values a
//! step.

use std::fmt::{Display, Write as _};
use std::path::Path;

use glam::Vec3;

const FNV_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01b3;

/// A digest with its step lines. [`Pin::words`] folds each 32-bit word at
/// once, [`Pin::bytes`] each little-endian byte: the two forms the pins
/// were first written in.
#[derive(Default)]
pub(crate) struct Pin {
    pub h: u64,
    bytes: bool,
    /// The field names, the same every step.
    names: Vec<String>,
    lines: Vec<String>,
    field: usize,
}

impl Pin {
    /// FNV-1a over whole words, the basis taken on the first word.
    pub fn words() -> Pin {
        Pin::default()
    }

    /// FNV-1a over bytes.
    pub fn bytes() -> Pin {
        Pin {
            h: FNV_BASIS,
            bytes: true,
            ..Pin::default()
        }
    }

    /// Starts the next step's line.
    pub fn step(&mut self) {
        self.lines.push(String::new());
        self.field = 0;
    }

    fn note(&mut self, name: &str, v: impl Display) {
        if self.lines.is_empty() {
            self.step();
        }
        if self.lines.len() == 1 {
            self.names.push(name.to_owned());
        } else {
            assert_eq!(self.names.get(self.field).map(String::as_str), Some(name));
        }
        self.field += 1;
        let line = self.lines.last_mut().unwrap();
        if !line.is_empty() {
            line.push(' ');
        }
        let _ = write!(line, "{v}");
    }

    fn fold(&mut self, w: u32) {
        if self.bytes {
            for b in w.to_le_bytes() {
                self.h = (self.h ^ u64::from(b)).wrapping_mul(FNV_PRIME);
            }
        } else {
            let h = if self.h == 0 { FNV_BASIS } else { self.h };
            self.h = (h ^ u64::from(w)).wrapping_mul(FNV_PRIME);
        }
    }

    /// A single byte, for the byte form only.
    pub fn byte(&mut self, name: &str, b: u8) {
        assert!(self.bytes, "a byte in a word digest");
        self.h = (self.h ^ u64::from(b)).wrapping_mul(FNV_PRIME);
        self.note(name, b);
    }

    pub fn u32(&mut self, name: &str, w: u32) {
        self.fold(w);
        self.note(name, format_args!("{w:x}"));
    }

    pub fn i32(&mut self, name: &str, w: i32) {
        self.fold(w as u32);
        self.note(name, w);
    }

    pub fn f32(&mut self, name: &str, v: f32) {
        self.fold(v.to_bits());
        self.note(name, v);
    }

    pub fn vec(&mut self, name: &str, v: Vec3) {
        for c in v.to_array() {
            self.fold(c.to_bits());
        }
        self.note(name, format_args!("{},{},{}", v.x, v.y, v.z));
    }

    /// Folds `other` in as `h ^= other.h.rotate_left(rot)`, its lines after
    /// these: the composite pins of a run played in parts.
    pub fn xor(&mut self, other: Pin, rot: u32) {
        self.h ^= other.h.rotate_left(rot);
        if self.names.is_empty() {
            self.names = other.names;
        } else {
            assert_eq!(self.names, other.names);
        }
        self.lines.extend(other.lines);
    }

    /// Asserts the digest is `want`.
    pub fn check(&self, name: &str, want: u64) {
        if let Some(m) = self.miss(name, want) {
            panic!("{m}");
        }
    }

    /// [`Pin::check`]'s message on a miss, for a test that gathers them.
    pub fn miss(&self, name: &str, want: u64) -> Option<String> {
        if let Some(dir) = std::env::var_os("PIN_DUMP") {
            let text = format!("# {}\n{}\n", self.names.join(" "), self.lines.join("\n"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(Path::new(&dir).join(format!("{name}.txt")), text).unwrap();
        }
        (self.h != want).then(|| {
            format!(
                "pin {name}: digest {:#018x}, pinned {want:#018x}; to see what moved, run the \
                 test here and on the last green commit, each with its own PIN_DUMP=<dir>, and \
                 diff the two",
                self.h
            )
        })
    }
}
