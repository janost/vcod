//! `materials/techniques/<name>.tech` (docs/research/cod2-materials.md 5),
//! as far as vcod reads it: each pass's statemap. The vertex routes and the
//! shader arguments are skipped; the renderer has its own shaders.

use super::lex::Lexer;
use super::short;
use anyhow::{Result, bail};

/// At most four passes a technique (the `== 4` exit in the loader).
pub const MAX_PASSES: usize = 4;

#[derive(Clone, Debug, PartialEq)]
pub struct Technique {
    /// `materials/statemaps/<name>.sm` of each pass.
    pub state_maps: Vec<String>,
}

impl Technique {
    /// `tech := pass{1,4}`.
    pub fn parse(src: &str) -> Result<Self> {
        let mut lx = Lexer::new(src)?;
        let mut state_maps = Vec::new();
        while !lx.at_end() {
            if state_maps.len() == MAX_PASSES {
                bail!("more than {MAX_PASSES} passes");
            }
            lx.expect("{")?;
            lx.expect("stateMap")?;
            state_maps.push(short(lx.quoted()?)?);
            lx.expect(";")?;
            let mut depth = 1;
            while depth > 0 {
                if lx.eat("{") {
                    depth += 1;
                } else if lx.eat("}") {
                    depth -= 1;
                } else {
                    lx.next()?;
                }
            }
        }
        if state_maps.is_empty() {
            bail!("technique has no pass");
        }
        Ok(Self { state_maps })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const TWO: &str = r#"
{
	stateMap "fogged";
	vertex.texcoord[2] = code.tangent;
	vertexShader 2.0 "a_efog.hlsl" { }
	pixelShader 2.0 "a.hlsl"
	{
		colorMapSampler = material.colorMap;
		bias = float4(1, -0.5, 2.25, 0);
	}
}
{
	stateMap "multiply_fog";
	vertexShader 1.1 "b.hlsl" { }
	pixelShader 1.1 "b.hlsl" { }
}
"#;

    #[test]
    fn a_technique_gives_each_pass_s_statemap() {
        let t = Technique::parse(TWO).unwrap();
        assert_eq!(t.state_maps, ["fogged", "multiply_fog"]);
        assert!(Technique::parse(&TWO.repeat(2)).is_ok());
        let pass = "{ stateMap \"x\"; }";
        assert!(Technique::parse(&pass.repeat(5)).is_err());
        let named = |len| Technique::parse(&format!("{{ stateMap \"{}\"; }}", "x".repeat(len)));
        assert!(named(63).is_ok() && named(64).is_err(), "a long name");
        for bad in ["", "{ vertexShader 1.1 \"a\" { } }", "{ stateMap \"x\"; {"] {
            assert!(Technique::parse(bad).is_err(), "{bad}");
        }
    }
}
