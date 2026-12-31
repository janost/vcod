//! CoD2's material chain, raw format layer (docs/research/cod2-materials.md):
//! the binary material file ([`MaterialFile`]), its technique set
//! ([`TechniqueSet`], `.techset`), the techniques ([`Technique`], `.tech`),
//! their statemaps ([`StateMap`], `.sm`) and which technique type a pass runs
//! ([`TechniqueType::with_fog`]). The dx7 fallback is not read.

pub(crate) mod file;
mod lex;
pub(crate) mod statemap;
pub(crate) mod tech;
pub(crate) mod techset;

pub use file::{
    ConstantDef, HEADER_LEN, MaterialFile, SamplerState, StateBits, TextureDef, TextureImage,
    WaterDef, semantic,
};
pub use statemap::{GROUP_NAMES, StateMap, StateRule};
pub use tech::Technique;
pub use techset::TechniqueSet;

use anyhow::{Result, ensure};

/// Retail prints an image's, a set's, a technique's and a statemap's name into a 64-byte path
/// (docs/research/cod2-materials.md 1).
const MAX_NAME: usize = 63;

/// `name`, which records may share and each copies, held to [`MAX_NAME`].
fn short(name: &str) -> Result<String> {
    let len = name.chars().count();
    ensure!(len <= MAX_NAME, "a name of {len} bytes, over {MAX_NAME}");
    Ok(name.to_string())
}

/// `MaterialTechniqueType`, in `Material_TechniqueTypeForName`'s table
/// order; the label is the `.techset` spelling (4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum TechniqueType {
    DepthPrepass,
    Sky,
    BuildFloatZ,
    UnlitNoFog,
    UnlitLinearFog,
    UnlitExpFog,
    LightmapNoFog,
    LightmapLinearFog,
    LightmapExpFog,
    LightprobeNoFog,
    LightprobeLinearFog,
    LightprobeExpFog,
    LightprobeSmodelNoFog,
    LightprobeSmodelLinearFog,
    LightprobeSmodelExpFog,
    LightprobeSmodelCachedNoFog,
    LightprobeSmodelCachedLinearFog,
    LightprobeSmodelCachedExpFog,
    PointlightNoFog,
    PointlightLinearFog,
    PointlightExpFog,
    EmissiveNoFog,
    EmissiveLinearFog,
    EmissiveExpFog,
    EmissiveFeatheredNoFog,
    EmissiveFeatheredLinearFog,
    EmissiveFeatheredExpFog,
    FakelightNormal,
    FakelightView,
    SolidWireframe,
    ShadedWireframe,
    ShadowcookieCaster,
    ShadowcookieReceiver,
    DebugBumpmap,
}

/// How many technique types there are: a set's slots.
pub const TECHNIQUE_TYPE_COUNT: usize = 34;

/// The `.techset` labels, indexed by [`TechniqueType`].
pub const TECHNIQUE_TYPE_LABELS: [&str; TECHNIQUE_TYPE_COUNT] = [
    "depth prepass",
    "sky",
    "build floatz",
    "unlit no fog",
    "unlit linear fog",
    "unlit exp fog",
    "lightmap no fog",
    "lightmap linear fog",
    "lightmap exp fog",
    "lightprobe no fog",
    "lightprobe linear fog",
    "lightprobe exp fog",
    "lightprobe smodel no fog",
    "lightprobe smodel linear fog",
    "lightprobe smodel exp fog",
    "lightprobe smodel cached no fog",
    "lightprobe smodel cached linear fog",
    "lightprobe smodel cached exp fog",
    "pointlight no fog",
    "pointlight linear fog",
    "pointlight exp fog",
    "emissive no fog",
    "emissive linear fog",
    "emissive exp fog",
    "emissive feathered no fog",
    "emissive feathered linear fog",
    "emissive feathered exp fog",
    "fakelight normal",
    "fakelight view",
    "solid wireframe",
    "shaded wireframe",
    "shadowcookie caster",
    "shadowcookie receiver",
    "debug bumpmap",
];

/// `RB_FogOffset`: 0 with `r_fog` off, else the scene's fog mode (4.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fog {
    Off = 0,
    Linear = 1,
    Exp = 2,
}

impl TechniqueType {
    pub const ALL: [TechniqueType; TECHNIQUE_TYPE_COUNT] = [
        Self::DepthPrepass,
        Self::Sky,
        Self::BuildFloatZ,
        Self::UnlitNoFog,
        Self::UnlitLinearFog,
        Self::UnlitExpFog,
        Self::LightmapNoFog,
        Self::LightmapLinearFog,
        Self::LightmapExpFog,
        Self::LightprobeNoFog,
        Self::LightprobeLinearFog,
        Self::LightprobeExpFog,
        Self::LightprobeSmodelNoFog,
        Self::LightprobeSmodelLinearFog,
        Self::LightprobeSmodelExpFog,
        Self::LightprobeSmodelCachedNoFog,
        Self::LightprobeSmodelCachedLinearFog,
        Self::LightprobeSmodelCachedExpFog,
        Self::PointlightNoFog,
        Self::PointlightLinearFog,
        Self::PointlightExpFog,
        Self::EmissiveNoFog,
        Self::EmissiveLinearFog,
        Self::EmissiveExpFog,
        Self::EmissiveFeatheredNoFog,
        Self::EmissiveFeatheredLinearFog,
        Self::EmissiveFeatheredExpFog,
        Self::FakelightNormal,
        Self::FakelightView,
        Self::SolidWireframe,
        Self::ShadedWireframe,
        Self::ShadowcookieCaster,
        Self::ShadowcookieReceiver,
        Self::DebugBumpmap,
    ];

    pub fn from_index(i: usize) -> Option<Self> {
        Self::ALL.get(i).copied()
    }

    pub fn from_label(label: &str) -> Option<Self> {
        let i = TECHNIQUE_TYPE_LABELS.iter().position(|&l| l == label)?;
        Self::from_index(i)
    }

    pub fn label(self) -> &'static str {
        TECHNIQUE_TYPE_LABELS[self as usize]
    }

    /// The type a fogged pass runs: types 3 to 26 (unlit through emissive
    /// feathered) take `RB_FogOffset()`, the rest are unchanged. `self` is
    /// the pass's no-fog base.
    pub fn with_fog(self, fog: Fog) -> Self {
        let i = self as usize;
        if (3..=26).contains(&i) {
            Self::from_index(i + fog as usize).unwrap_or(self)
        } else {
            self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_round_trip_in_table_order() {
        for (i, t) in TechniqueType::ALL.iter().enumerate() {
            assert_eq!(*t as usize, i);
            assert_eq!(TechniqueType::from_label(t.label()), Some(*t));
        }
        assert_eq!(
            TechniqueType::from_label("lightprobe smodel cached exp fog"),
            Some(TechniqueType::LightprobeSmodelCachedExpFog)
        );
        assert_eq!(TechniqueType::from_label("Sky"), None);
    }

    #[test]
    fn pass_type_selection() {
        use TechniqueType as T;
        assert_eq!(T::UnlitNoFog.with_fog(Fog::Off), T::UnlitNoFog);
        assert_eq!(T::UnlitNoFog.with_fog(Fog::Linear), T::UnlitLinearFog);
        assert_eq!(T::PointlightNoFog.with_fog(Fog::Exp), T::PointlightExpFog);
        assert_eq!(
            T::EmissiveFeatheredNoFog.with_fog(Fog::Exp),
            T::EmissiveFeatheredExpFog
        );
        assert_eq!(T::Sky.with_fog(Fog::Exp), T::Sky);
        assert_eq!(T::DepthPrepass.with_fog(Fog::Exp), T::DepthPrepass);
        assert_eq!(T::DebugBumpmap.with_fog(Fog::Exp), T::DebugBumpmap);
    }
}
