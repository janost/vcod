//! CoD2's delta codec (docs/research/cod2-protocol.md 5.2, 5.3) and the
//! states it builds. A state holds one 32-bit word per netfield, in table
//! order: a float field keeps its `f32` bits, an int field its value
//! (sign-extended for a negative width). That is the C struct's word at the
//! field's offset, so `to_bits`/`from_bits` round-trip what retail stores.

use super::fields::{
    CLIENT_STATE_FIELDS, ENTITY_STATE_FIELDS, HUDELEM_FIELDS, NetField, OBJECTIVE_FIELDS,
    PLAYER_STATE_FIELDS,
};
use vcod_common::net::codec::{FieldCodec, MsgReader};
use vcod_common::net::ps_arrays;

pub const ENTITY_FIELDS: usize = ENTITY_STATE_FIELDS.len();
pub const CLIENT_FIELDS: usize = CLIENT_STATE_FIELDS.len();
pub const PS_FIELDS: usize = PLAYER_STATE_FIELDS.len();
pub const OBJ_FIELDS: usize = OBJECTIVE_FIELDS.len();
pub const HUD_FIELDS: usize = HUDELEM_FIELDS.len();
pub const MAX_HUDELEMS: usize = 31;
pub const MAX_OBJECTIVES: usize = 16;

/// The index of `name` in `table`. Panics on a name the table lacks.
pub fn field_index(table: &[NetField], name: &str) -> usize {
    table
        .iter()
        .position(|f| f.name == name)
        .unwrap_or_else(|| panic!("no netfield {name}"))
}

/// [`field_index`] for a `const` block, where a name the table lacks fails
/// the build; [`field!`](crate::field) wraps it.
pub const fn index_of(table: &[NetField], name: &str) -> usize {
    let mut i = 0;
    while i < table.len() {
        if const_eq(table[i].name, name, 0) {
            return i;
        }
        i += 1;
    }
    panic!("no such netfield")
}

/// `base[k]`'s index in `table` (`k` under 10), as [`index_of`].
pub const fn index_at(table: &[NetField], base: &str, k: usize) -> usize {
    assert!(k < 10);
    let mut i = 0;
    while i < table.len() {
        let a = table[i].name.as_bytes();
        let n = base.len();
        if a.len() == n + 3
            && const_eq(table[i].name, base, 3)
            && a[n] == b'['
            && a[n + 1] == b'0' + k as u8
            && a[n + 2] == b']'
        {
            return i;
        }
        i += 1;
    }
    panic!("no such netfield")
}

/// Whether `a` is `b` followed by `extra` more bytes.
const fn const_eq(a: &str, b: &str, extra: usize) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() + extra {
        return false;
    }
    let mut k = 0;
    while k < b.len() {
        if a[k] != b[k] {
            return false;
        }
        k += 1;
    }
    true
}

/// A netfield's index in a table, resolved at compile time:
/// `field!(TABLE, "name")`, or `field!(TABLE, 3 "origin")` for
/// `origin[0..3]`.
#[macro_export]
macro_rules! field {
    ($table:expr, $name:literal) => {
        const { $crate::net::delta::index_of(&$table, $name) }
    };
    ($table:expr, $n:literal $name:literal) => {
        const {
            let mut ix = [0usize; $n];
            let mut k = 0;
            while k < $n {
                ix[k] = $crate::net::delta::index_at(&$table, $name, k);
                k += 1;
            }
            ix
        }
    };
}

/// [`field!`] in the playerstate's table: `ps!("weapon")`.
#[macro_export]
macro_rules! ps {
    ($($t:tt)*) => { $crate::field!($crate::net::fields::PLAYER_STATE_FIELDS, $($t)*) };
}

/// [`field!`] in the entity state's table.
#[macro_export]
macro_rules! es {
    ($($t:tt)*) => { $crate::field!($crate::net::fields::ENTITY_STATE_FIELDS, $($t)*) };
}

/// [`field!`] in the client state's table.
#[macro_export]
macro_rules! cs {
    ($($t:tt)*) => { $crate::field!($crate::net::fields::CLIENT_STATE_FIELDS, $($t)*) };
}

/// `entityState_s`, 240 bytes: its number and the 59 netfield words.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntityState2 {
    pub number: u32,
    pub f: [u32; ENTITY_FIELDS],
}

impl EntityState2 {
    pub fn null(number: u32) -> Self {
        EntityState2 {
            number,
            f: [0; ENTITY_FIELDS],
        }
    }

    pub fn i32(&self, name: &str) -> i32 {
        self.f[field_index(&ENTITY_STATE_FIELDS, name)] as i32
    }

    pub fn f32(&self, name: &str) -> f32 {
        f32::from_bits(self.f[field_index(&ENTITY_STATE_FIELDS, name)])
    }

    /// Field `ix` (a [`field!`](crate::field) over the entity table) as an
    /// int.
    pub fn i32_at(&self, ix: usize) -> i32 {
        self.f[ix] as i32
    }

    /// Field `ix` as a float.
    pub fn f32_at(&self, ix: usize) -> f32 {
        f32::from_bits(self.f[ix])
    }

    /// Fields `ix` as floats.
    pub fn vec3_at(&self, ix: [usize; 3]) -> [f32; 3] {
        ix.map(|i| self.f32_at(i))
    }

    /// `pos.trBase`.
    pub fn origin(&self) -> [f32; 3] {
        self.vec3_at(crate::field!(ENTITY_STATE_FIELDS, 3 "pos.trBase"))
    }
}

/// `clientState_s`, 92 bytes: its number and the 22 netfield words.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClientState2 {
    pub number: u32,
    pub f: [u32; CLIENT_FIELDS],
}

impl ClientState2 {
    pub fn null(number: u32) -> Self {
        ClientState2 {
            number,
            f: [0; CLIENT_FIELDS],
        }
    }

    /// 0 free, 1 axis, 2 allies, 3 spectator.
    pub fn team(&self) -> i32 {
        self.f[crate::cs!("team")] as i32
    }

    /// `name`, eight words of a 32-byte NUL-padded string.
    pub fn name(&self) -> String {
        let mut b = Vec::new();
        for k in 0..8 {
            let i = field_index(&CLIENT_STATE_FIELDS, &format!("name[{}]", k * 4));
            b.extend_from_slice(&self.f[i].to_le_bytes());
        }
        let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        super::latin1(&b[..end])
    }
}

/// The objective table's six widths.
pub(crate) const OBJECTIVE_BITS: [i32; OBJ_FIELDS] = {
    let mut bits = [0; OBJ_FIELDS];
    let mut i = 0;
    while i < OBJ_FIELDS {
        bits[i] = OBJECTIVE_FIELDS[i].bits;
        i += 1;
    }
    bits
};

/// `objective_t`, 28 bytes: the 3-bit state and the six netfield words.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Objective2 {
    pub state: u32,
    pub f: [u32; OBJ_FIELDS],
}

/// `hudelem_s`, 128 bytes, as its 32 netfield words.
pub type HudElem2 = [u32; HUD_FIELDS];

/// `playerState_s` (0x26a8 bytes): the 105 netfield words and the five array
/// blocks the delta carries. Everything else in the C struct is client-side.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayerState2 {
    pub f: [u32; PS_FIELDS],
    pub stats: [i32; 6],
    pub ammo: [i32; 64],
    pub ammoclip: [i32; 64],
    pub objectives: [Objective2; MAX_OBJECTIVES],
    pub hud_archival: [HudElem2; MAX_HUDELEMS],
    pub hud_current: [HudElem2; MAX_HUDELEMS],
}

impl Default for PlayerState2 {
    fn default() -> Self {
        PlayerState2 {
            f: [0; PS_FIELDS],
            stats: [0; 6],
            ammo: [0; 64],
            ammoclip: [0; 64],
            objectives: [Objective2::default(); MAX_OBJECTIVES],
            hud_archival: [[0; HUD_FIELDS]; MAX_HUDELEMS],
            hud_current: [[0; HUD_FIELDS]; MAX_HUDELEMS],
        }
    }
}

impl PlayerState2 {
    pub fn i32(&self, name: &str) -> i32 {
        self.f[field_index(&PLAYER_STATE_FIELDS, name)] as i32
    }

    pub fn f32(&self, name: &str) -> f32 {
        f32::from_bits(self.f[field_index(&PLAYER_STATE_FIELDS, name)])
    }

    /// Field `ix` (a [`field!`](crate::field) over the playerstate table)
    /// as an int.
    pub fn i32_at(&self, ix: usize) -> i32 {
        self.f[ix] as i32
    }

    /// Field `ix` as a float.
    pub fn f32_at(&self, ix: usize) -> f32 {
        f32::from_bits(self.f[ix])
    }

    /// Fields `ix` as floats.
    pub fn vec3_at(&self, ix: [usize; 3]) -> [f32; 3] {
        ix.map(|i| self.f32_at(i))
    }

    pub fn origin(&self) -> [f32; 3] {
        self.vec3_at(crate::field!(PLAYER_STATE_FIELDS, 3 "origin"))
    }

    pub fn viewangles(&self) -> [f32; 3] {
        self.vec3_at(crate::field!(PLAYER_STATE_FIELDS, 3 "viewangles"))
    }
}

/// CoD2's codec: a negative width sign-extends (5.2).
const CODEC: FieldCodec = FieldCodec::COD2;

/// `MSG_ReadDeltaField` (0x8069960), change bit included.
pub fn read_delta_field(r: &mut MsgReader, field: &NetField, from: u32) -> u32 {
    CODEC.read_delta_field(r, from as i32, field.bits) as u32
}

/// The playerstate's per-field read (0x806aaca): no zero flag on floats or
/// ints, the `-100` arm keeps its own.
fn read_ps_field(r: &mut MsgReader, field: &NetField, from: u32) -> u32 {
    if r.read_bits(1) == 0 {
        return from;
    }
    CODEC.read_ps_value(r, from as i32, field.bits) as u32
}

pub use vcod_common::net::codec::Delta;

/// `MSG_ReadDeltaStruct` (0x8069d4a) on CoD2's codec; an `lc` past the
/// table is an error.
fn read_delta_struct(
    r: &mut MsgReader,
    table: &[NetField],
    from: &[u32],
    to: &mut [u32],
) -> anyhow::Result<Delta> {
    let d = CODEC.read_delta_struct(r, table, from, to);
    if let Delta::Changed { lc } = d {
        anyhow::ensure!(
            usize::from(lc) <= table.len(),
            "delta lc {lc} past {}",
            table.len()
        );
    }
    Ok(d)
}

/// `MSG_ReadDeltaEntity`: entity `number` against `from`.
pub fn read_delta_entity(
    r: &mut MsgReader,
    from: &EntityState2,
    number: u32,
) -> anyhow::Result<(Delta, EntityState2)> {
    let mut to = EntityState2::null(number);
    let d = read_delta_struct(r, &ENTITY_STATE_FIELDS, &from.f, &mut to.f)?;
    Ok((d, to))
}

/// `MSG_ReadDeltaClient`: client state `number` against `from`.
pub fn read_delta_client(
    r: &mut MsgReader,
    from: &ClientState2,
    number: u32,
) -> anyhow::Result<(Delta, ClientState2)> {
    let mut to = ClientState2::null(number);
    let d = read_delta_struct(r, &CLIENT_STATE_FIELDS, &from.f, &mut to.f)?;
    Ok((d, to))
}

/// `MSG_ReadDeltaHudElems` (0x806a0d0): a 5-bit count, then per element a
/// 5-bit last-changed index; elements past the count are zeroed.
fn read_hudelems(r: &mut MsgReader, from: &[HudElem2], to: &mut [HudElem2]) {
    let count = (r.read_bits(5) as usize).min(to.len());
    for e in 0..count {
        let last = r.read_bits(5) as usize;
        for (i, field) in HUDELEM_FIELDS.iter().enumerate() {
            to[e][i] = if i <= last {
                read_delta_field(r, field, from[e][i])
            } else {
                from[e][i]
            };
        }
    }
    for el in &mut to[count..] {
        *el = [0; HUD_FIELDS];
    }
}

/// `MSG_ReadDeltaPlayerstate` (0x806aaca). `from` `None` is the zero state.
pub fn read_delta_playerstate(
    r: &mut MsgReader,
    from: Option<&PlayerState2>,
) -> anyhow::Result<(u8, PlayerState2)> {
    let zero;
    let from = match from {
        Some(p) => p,
        None => {
            zero = PlayerState2::default();
            &zero
        }
    };
    let mut to = from.clone();
    let lc = r.read_byte();
    anyhow::ensure!(usize::from(lc) <= PS_FIELDS, "playerstate lc {lc}");
    for (i, field) in PLAYER_STATE_FIELDS.iter().enumerate().take(lc.into()) {
        to.f[i] = read_ps_field(r, field, from.f[i]);
    }

    // stats[6]: shorts, but stats[3] 6 bits and stats[5] a byte.
    ps_arrays::read_stats(r, &mut to.stats);
    // ammo behind a group gate, ammoclip without one.
    if r.read_bits(1) != 0 {
        ps_arrays::read_short_groups(r, &mut to.ammo);
    }
    ps_arrays::read_short_groups(r, &mut to.ammoclip);
    // objectives: 3 raw bits of state, then the fields behind a gate (0x8069c98).
    if r.read_bits(1) != 0 {
        for (o, base) in to.objectives.iter_mut().zip(&from.objectives) {
            let bits = &OBJECTIVE_BITS;
            o.state = ps_arrays::read_objective(r, CODEC, &base.f, &mut o.f, bits) as u32;
        }
    }
    if r.read_bits(1) != 0 {
        read_hudelems(r, &from.hud_archival, &mut to.hud_archival);
        read_hudelems(r, &from.hud_current, &mut to.hud_current);
    }
    Ok((lc, to))
}
