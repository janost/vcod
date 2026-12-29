//! A material's `GfxStateBits` (`loadBits[2]`) decoded into the blend,
//! alpha test, cull and depth state a pass draws with. Layout and evidence:
//! `docs/research/cod4-world.md` section 8.

use std::sync::Once;
use vcod_common::material::{AlphaFunc, BlendFactor, DepthFunc};

/// `GFXS_BLEND_*`: a factor's value is its `D3DBLEND` (`s_blendTable`
/// maps 0..10 onto themselves).
fn factor(v: u32) -> Option<BlendFactor> {
    use BlendFactor::*;
    Some(match v {
        1 => Zero,
        2 => One,
        3 => SrcColor,
        4 => OneMinusSrcColor,
        5 => SrcAlpha,
        6 => OneMinusSrcAlpha,
        7 => DstAlpha,
        8 => OneMinusDstAlpha,
        9 => DstColor,
        10 => OneMinusDstColor,
        _ => return None,
    })
}

/// One pass's render state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GfxState {
    /// Colour source and destination factors; `None` with the blend op 0.
    pub blend: Option<(BlendFactor, BlendFactor)>,
    /// `GFXS0_ATEST_*`: against the reference 0 or 128.
    pub alpha_func: Option<AlphaFunc>,
    /// `GFXS0_CULL_*` other than back: front culling draws both sides too.
    pub two_sided: bool,
    pub depth_write: bool,
    /// `GFXS1_DEPTHTEST_*` (less draws as less-or-equal); `None` disabled.
    pub depth_func: Option<DepthFunc>,
    /// `GFXS1_POLYGON_OFFSET_*`: 0 none, 1 and 2 the decal offsets, 3 the
    /// shadow map's.
    pub polygon_offset: u8,
}

impl GfxState {
    /// Decodes `loadBits`. A blend factor outside 1..=10 reads as `One`.
    pub fn decode([w0, w1]: [u32; 2]) -> Self {
        let factor = |v: u32| factor(v).unwrap_or(BlendFactor::One);
        // `GFXS_BLENDOP_*`, a `D3DBLENDOP`; every stock state is 0 or 1 (add).
        let op = (w0 >> 8) & 7;
        if (2..=5).contains(&op) {
            static OTHER_OP: Once = Once::new();
            OTHER_OP.call_once(|| log::warn!("blend op {op} draws as add"));
        }
        let alpha_func = match w0 & 0x3800 {
            0x1000 => Some(AlphaFunc::Gt0),
            0x2000 => Some(AlphaFunc::Lt128),
            0x3000 => Some(AlphaFunc::Ge128),
            _ => None,
        };
        // `s_depthTestTable`: `D3DCMP_ALWAYS`, `LESS`, `EQUAL`, `LESSEQUAL`
        let depth_func = (w1 & 2 == 0).then_some(match w1 & 0xC {
            0 => DepthFunc::Always,
            8 => DepthFunc::Equal,
            _ => DepthFunc::LessEqual,
        });
        GfxState {
            blend: (1..=5)
                .contains(&op)
                .then(|| (factor(w0 & 0xF), factor((w0 >> 4) & 0xF))),
            alpha_func,
            // `s_cullTable`: back is `D3DCULL_CCW`
            two_sided: w0 & 0xC000 != 0x8000,
            depth_write: w1 & 1 != 0,
            depth_func,
            polygon_offset: ((w1 >> 4) & 3) as u8,
        }
    }
}

/// `MaterialTechniqueType` slots a world or model material's state is read
/// from, in the order tried: `TECHNIQUE_LIT` (7), `TECHNIQUE_UNLIT` (4),
/// `TECHNIQUE_EMISSIVE` (5).
pub const DRAW_TECHNIQUES: [usize; 3] = [7, 4, 5];

/// `TECHNIQUE_BUILD_SHADOWMAP_COLOR`: the sun shadow map's caster pass
/// (`shadowmap_build_sm3.hlsl`, cod4-world.md 3.6).
pub const BUILD_SHADOWMAP_COLOR: usize = 3;

/// The state a material casts into the sun's shadow map with: its
/// [`BUILD_SHADOWMAP_COLOR`] entry, `None` when it has none (it casts no
/// shadow).
pub fn caster_state(entries: &[u8], bits: &[[u32; 2]]) -> Option<GfxState> {
    let e = *entries.get(BUILD_SHADOWMAP_COLOR)? as usize;
    bits.get(e).copied().map(GfxState::decode)
}

/// The state entry a material draws its lit view with: the first of
/// [`DRAW_TECHNIQUES`] whose `stateBitsEntry` names an entry.
pub fn draw_state(entries: &[u8], bits: &[[u32; 2]]) -> Option<GfxState> {
    DRAW_TECHNIQUES.iter().find_map(|&t| {
        let e = *entries.get(t)? as usize;
        bits.get(e).copied().map(GfxState::decode)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_the_stock_world_states() {
        let r0 = GfxState::decode([0x1812_8812, 0xD]);
        assert_eq!(r0.blend, None);
        assert_eq!(
            (r0.two_sided, r0.depth_write, r0.alpha_func),
            (false, true, None)
        );
        assert_eq!(r0.depth_func, Some(DepthFunc::LessEqual));
        let t0 = GfxState::decode([0x1812_B012, 0xD]);
        assert_eq!(t0.alpha_func, Some(AlphaFunc::Ge128));
        let b0 = GfxState::decode([0x1928_9162, 0xC]);
        assert_eq!(
            b0.blend,
            Some((BlendFactor::One, BlendFactor::OneMinusSrcAlpha))
        );
        assert!(!b0.depth_write);
        let mul = GfxState::decode([0x1928_8931, 0xC]);
        assert_eq!(mul.blend, Some((BlendFactor::Zero, BlendFactor::SrcColor)));
        let add = GfxState::decode([0x1812_492A, 0xC]);
        assert_eq!(
            add.blend,
            Some((BlendFactor::OneMinusDstColor, BlendFactor::One))
        );
        assert!(add.two_sided);
        assert_eq!(GfxState::decode([0x1812_8812, 0x1D]).polygon_offset, 1);
    }

    #[test]
    fn picks_the_lit_technique_first() {
        let mut entries = [255u8; 34];
        entries[4] = 0;
        entries[7] = 1;
        let bits = [[0x1812_8812, 0xD], [0x1928_9162, 0xC]];
        assert!(draw_state(&entries, &bits).unwrap().blend.is_some());
        entries[7] = 255;
        assert!(draw_state(&entries, &bits).unwrap().blend.is_none());
    }
}
