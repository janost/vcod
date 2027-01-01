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

macro_rules! technique_types {
    ($($name:ident = $label:literal,)+) => {
        /// `MaterialTechniqueType`, in `Material_TechniqueTypeForName`'s table
        /// order; the label is the `.techset` spelling (4).
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(u8)]
        pub enum TechniqueType {
            $($name,)+
        }

        /// How many technique types there are: a set's slots.
        pub const TECHNIQUE_TYPE_COUNT: usize = [$($label),+].len();

        impl TechniqueType {
            pub const ALL: [TechniqueType; TECHNIQUE_TYPE_COUNT] = [$(Self::$name),+];

            pub fn from_label(label: &str) -> Option<Self> {
                match label {
                    $($label => Some(Self::$name),)+
                    _ => None,
                }
            }

            pub fn label(self) -> &'static str {
                match self {
                    $(Self::$name => $label,)+
                }
            }
        }
    };
}

technique_types! {
    DepthPrepass = "depth prepass",
    Sky = "sky",
    BuildFloatZ = "build floatz",
    UnlitNoFog = "unlit no fog",
    UnlitLinearFog = "unlit linear fog",
    UnlitExpFog = "unlit exp fog",
    LightmapNoFog = "lightmap no fog",
    LightmapLinearFog = "lightmap linear fog",
    LightmapExpFog = "lightmap exp fog",
    LightprobeNoFog = "lightprobe no fog",
    LightprobeLinearFog = "lightprobe linear fog",
    LightprobeExpFog = "lightprobe exp fog",
    LightprobeSmodelNoFog = "lightprobe smodel no fog",
    LightprobeSmodelLinearFog = "lightprobe smodel linear fog",
    LightprobeSmodelExpFog = "lightprobe smodel exp fog",
    LightprobeSmodelCachedNoFog = "lightprobe smodel cached no fog",
    LightprobeSmodelCachedLinearFog = "lightprobe smodel cached linear fog",
    LightprobeSmodelCachedExpFog = "lightprobe smodel cached exp fog",
    PointlightNoFog = "pointlight no fog",
    PointlightLinearFog = "pointlight linear fog",
    PointlightExpFog = "pointlight exp fog",
    EmissiveNoFog = "emissive no fog",
    EmissiveLinearFog = "emissive linear fog",
    EmissiveExpFog = "emissive exp fog",
    EmissiveFeatheredNoFog = "emissive feathered no fog",
    EmissiveFeatheredLinearFog = "emissive feathered linear fog",
    EmissiveFeatheredExpFog = "emissive feathered exp fog",
    FakelightNormal = "fakelight normal",
    FakelightView = "fakelight view",
    SolidWireframe = "solid wireframe",
    ShadedWireframe = "shaded wireframe",
    ShadowcookieCaster = "shadowcookie caster",
    ShadowcookieReceiver = "shadowcookie receiver",
    DebugBumpmap = "debug bumpmap",
}

/// `RB_FogOffset`: 0 with `r_fog` off, else the scene's fog mode (4.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fog {
    Off = 0,
    Linear = 1,
    Exp = 2,
}

impl TechniqueType {
    pub fn from_index(i: usize) -> Option<Self> {
        Self::ALL.get(i).copied()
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
