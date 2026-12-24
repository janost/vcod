//! The dvars a CoD2 or CoD4 server mirrors to its clients (flag 0x100): the
//! configstrings `CsLayout::cvar_names` name them and those from
//! `CsLayout::cvar_values` on hold their values.

use vcod_common::net::protocol::CsLayout;

/// Calls `f` with each mirrored dvar's lower-case name and its value as a
/// finite float. An empty slot, a name past 64 bytes (longer than any dvar
/// the readers know) and a value that is no finite float are passed over.
/// Allocates nothing: CoD4 reads its rules every frame.
pub fn each_float<'a>(
    layout: &CsLayout,
    cs: impl Fn(usize) -> &'a [u8],
    mut f: impl FnMut(&str, f32),
) {
    let (first, last) = layout.cvar_names;
    let mut buf = [0u8; 64];
    for i in first..=last {
        let name = cs(i);
        let Some(dst) = buf.get_mut(..name.len()).filter(|_| !name.is_empty()) else {
            continue;
        };
        dst.copy_from_slice(name);
        dst.make_ascii_lowercase();
        let Ok(name) = std::str::from_utf8(dst) else {
            continue;
        };
        let value = std::str::from_utf8(cs(i + layout.cvar_values - first)).ok();
        let value = value.and_then(|v| v.trim().parse::<f32>().ok());
        if let Some(v) = value.filter(|v| v.is_finite()) {
            f(name, v);
        }
    }
}
