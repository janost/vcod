//! The dvars a CoD2 or CoD4 server mirrors to its clients (flag 0x100): the
//! configstrings `CsLayout::cvar_names` name them and those from
//! `CsLayout::cvar_values` on hold their values.

use vcod_common::net::protocol::CsLayout;

/// Calls `f` with each mirrored dvar's lower-case name and its value, one float (the second then 0)
/// or two. An empty slot, a name past 64 bytes (longer than any dvar the readers know) and any other
/// value, one not finite too, are passed over. Allocates nothing.
pub fn each_float<'a>(
    layout: &CsLayout,
    cs: impl Fn(usize) -> &'a [u8],
    mut f: impl FnMut(&str, [f32; 2]),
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
        let value = std::str::from_utf8(cs(i + layout.cvar_values - first)).unwrap_or("");
        let mut floats = value.split_whitespace().map(|v| v.parse::<f32>().ok());
        let (a, b, rest) = (floats.next(), floats.next(), floats.next());
        if let (Some(Some(a)), Some(b), None) = (a, b.unwrap_or(Some(0.0)), rest)
            && a.is_finite()
            && b.is_finite()
        {
            f(name, [a, b]);
        }
    }
}
