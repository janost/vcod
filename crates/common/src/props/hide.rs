//! Which props without collision hide a man all the same: the hedge walls. A round and a body pass
//! them, a bot's sight stops at their drawn triangles ([`super::Placed::unclipped_models`]).

use super::skin_type;
use crate::asset_source::AssetSource;
use crate::assets::{self, Image, ImageData};
use crate::collision::{CONTENTS_SOLID, ModelSurf, ModelTri};
use crate::material::{AlphaFunc, BlendFactor};
use crate::model::Model;
use crate::shader::{self, WarnSet};
use glam::{Quat, Vec2, Vec3};

/// The share of a standing man that opaque texels must cover. With it a hedge wall hides him over 128
/// units and more, the widest bush over 68 (xmodel-v14-format.md 5.3.2.4).
const COVER: f32 = 0.95;
/// The stretch a prop must hide him over: between that bush and the narrowest hedge wall.
const STRETCH: f32 = 100.0;

/// The side views are sampled in cells this wide and high.
const CELL: f32 = 4.0;
/// A standing man in cells: 32 by 72 units.
const MAN: (usize, usize) = (8, 18);
/// His feet stand up to this many cells over the prop's foot.
const FEET: usize = 10;
/// The side views, over half a turn.
const SIDES: usize = 8;
/// The most cells a side view is wide.
const WIDEST: usize = 4096;

/// Where a skin lets the eye through.
pub enum Cut {
    Opaque,
    Clear,
    Texels(Texels),
}

/// The texels of a skin's image that its alpha test draws.
pub struct Texels {
    width: usize,
    height: usize,
    drawn: Vec<bool>,
}

impl Cut {
    /// A pass with this blend and alpha test over `image`, read only where the two let the eye
    /// through; a blend without a test draws from half opaque on.
    pub fn of(
        blend: Option<(BlendFactor, BlendFactor)>,
        test: Option<AlphaFunc>,
        image: impl FnOnce() -> Option<Image>,
    ) -> Cut {
        if matches!(blend, Some((_, BlendFactor::One))) {
            return Cut::Clear;
        }
        if blend.is_none() && test.is_none() {
            return Cut::Opaque;
        }
        let drawn = |a: u8| match test {
            Some(AlphaFunc::Gt0) => a > 0,
            Some(AlphaFunc::Lt128) => a < 128,
            Some(AlphaFunc::Ge128) | None => a >= 128,
        };
        image().map_or(Cut::Opaque, |img| {
            let rgba = match img.data {
                ImageData::Rgba8(px) => px,
                ImageData::Bc { format, mips } => {
                    assets::decode_bc(format, img.width, img.height, &mips[0])
                }
            };
            Cut::Texels(Texels {
                width: img.width as usize,
                height: img.height as usize,
                drawn: rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|p| drawn(p[3]))
                    .collect(),
            })
        })
    }

    /// A CoD1 skin's, off its shader type's first stage; one without a type is opaque.
    pub fn of_skin(fs: &dyn AssetSource, skin: &str) -> Cut {
        let stype = skin_type(skin)
            .and_then(|kind| fs.read_unflagged(&format!("shadertypes/model/{kind}.stype")));
        let text = crate::text::latin1(&stype.unwrap_or_default());
        let blocks = shader::split_blocks(&text);
        let shader = blocks
            .first()
            .map(|(_, body)| shader::parse_shader(skin, body, &mut WarnSet::new()));
        let Some(stage) = shader.as_ref().and_then(|s| s.stages.first()) else {
            return Cut::Opaque;
        };
        Cut::of(stage.blend, stage.alpha_func, || {
            assets::peek_image(fs, &assets::skin_image_path(fs, skin))
        })
    }

    fn draws(&self, uv: Vec2) -> bool {
        match self {
            Cut::Opaque => true,
            Cut::Clear => false,
            Cut::Texels(t) => {
                let at = |v: f32, n: usize| ((v.rem_euclid(1.0) * n as f32) as usize).min(n - 1);
                t.drawn[at(uv.y, t.height) * t.width + at(uv.x, t.width)]
            }
        }
    }
}

/// The triangles `model` draws near, as one solid surface, where it hides a man; none where it does
/// not. One surface, for the tree that only a surface of many triangles gets (`BoxTree::over_tris`).
pub(super) fn hiding_surfs(
    model: &Model,
    cut: &dyn Fn(&str) -> Cut,
) -> (Vec<ModelTri>, Vec<ModelSurf>) {
    if !hides_a_man(model, cut) {
        return (Vec::new(), Vec::new());
    }
    let drawn = model.surfaces().iter().flat_map(|s| {
        let corner = |i: u16| Vec3::from_array(s.verts[usize::from(i)].pos);
        (s.indices.as_chunks::<3>().0.iter()).map(move |t| ModelTri {
            tri: t.map(corner),
            contents: CONTENTS_SOLID,
            surface_flags: 0,
        })
    });
    let tris: Vec<ModelTri> = drawn.collect();
    let (mins, maxs) = bounds(tris.iter().flat_map(|t| t.tri));
    let surf = ModelSurf {
        tris: 0..tris.len(),
        rot: Quat::IDENTITY,
        pos: Vec3::ZERO,
        mins,
        maxs,
    };
    (tris, vec![surf])
}

fn bounds(points: impl Iterator<Item = Vec3>) -> (Vec3, Vec3) {
    points.fold((Vec3::MAX, Vec3::MIN), |(lo, hi), p| (lo.min(p), hi.max(p)))
}

/// Whether the drawn texels of `model` cover [`COVER`] of a standing man over [`STRETCH`] units, seen
/// level from its broadest side.
fn hides_a_man(model: &Model, cut: &dyn Fn(&str) -> Cut) -> bool {
    let Some((surfs, skins)) = model.lod_mesh(0) else {
        return false;
    };
    let points = surfs.iter().flat_map(|s| &s.verts);
    let (lo, hi) = bounds(points.map(|v| Vec3::from_array(v.pos)));
    let size = hi - lo;
    if !(size.truncate().length() >= STRETCH && size.z >= COVER * MAN.1 as f32 * CELL) {
        return false;
    }
    let cuts: Vec<Cut> = skins.iter().map(|s| cut(s)).collect();
    (0..SIDES).any(|side| {
        let along = Vec2::from_angle(side as f32 * std::f32::consts::PI / SIDES as f32);
        let view = side_view(model, &cuts, along, lo.z);
        (0..=FEET).any(|feet| widest(&view, feet) >= STRETCH)
    })
}

/// The cells `model` draws in, seen level across the flat unit `along`: a row for each height over
/// `foot`.
fn side_view(model: &Model, cuts: &[Cut], along: Vec2, foot: f32) -> Vec<Vec<bool>> {
    let flat = |p: [f32; 3]| Vec2::new(Vec2::new(p[0], p[1]).dot(along), p[2] - foot) / CELL;
    let verts = || model.surfaces().iter().flat_map(|s| &s.verts);
    let (left, right) = verts()
        .map(|v| flat(v.pos).x)
        .fold((f32::MAX, f32::MIN), |(l, r), x| (l.min(x), r.max(x)));
    let columns = ((right - left).ceil() as usize + 1).min(WIDEST);
    let mut view = vec![vec![false; columns]; FEET + MAN.1];
    for s in model.surfaces() {
        let Some(cut) = cuts.get(s.material) else {
            continue;
        };
        for t in s.indices.as_chunks::<3>().0 {
            let v = t.map(|i| &s.verts[usize::from(i)]);
            let p = v.map(|v| flat(v.pos) - Vec2::new(left, 0.0));
            let uv = v.map(|v| Vec2::from_array(v.uv));
            let area = (p[1] - p[0]).perp_dot(p[2] - p[0]);
            if area.abs() < 1e-6 {
                continue;
            }
            let (lo, hi) = (p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]));
            let cells =
                |lo: f32, hi: f32, n: usize| lo.max(0.0) as usize..n.min((hi + 1.0) as usize);
            for y in cells(lo.y, hi.y, view.len()) {
                for x in cells(lo.x, hi.x, columns) {
                    let at = Vec2::new(x as f32, y as f32) + 0.5;
                    let w1 = (at - p[0]).perp_dot(p[2] - p[0]) / area;
                    let w2 = (p[1] - p[0]).perp_dot(at - p[0]) / area;
                    let w0 = 1.0 - w1 - w2;
                    if !view[y][x]
                        && w0.min(w1).min(w2) >= 0.0
                        && cut.draws(uv[0] * w0 + uv[1] * w1 + uv[2] * w2)
                    {
                        view[y][x] = true;
                    }
                }
            }
        }
    }
    view
}

/// The longest stretch of `view` that hides a man whose feet stand in row `feet`.
fn widest(view: &[Vec<bool>], feet: usize) -> f32 {
    let rows = &view[feet..feet + MAN.1];
    let drawn: Vec<usize> = (0..view[0].len())
        .map(|x| rows.iter().filter(|r| r[x]).count())
        .collect();
    let (mut run, mut most) = (0, 0);
    for w in drawn.windows(MAN.0) {
        let covered = w.iter().sum::<usize>() as f32 / (MAN.0 * MAN.1) as f32;
        run = if covered >= COVER { run + 1 } else { 0 };
        most = most.max(run);
    }
    if most == 0 {
        return 0.0;
    }
    (most - 1 + MAN.0) as f32 * CELL
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Lod, Surface, Vertex};

    /// Cards facing along y, 40 units apart, each `(left, right, bottom, top, texture shift)`, one
    /// texture width to 16 units.
    fn cards(cards: &[[f32; 5]]) -> Model {
        let mut wall = Model::rig("wall", Vec::new());
        let surfaces = cards
            .iter()
            .zip(0..)
            .map(|(&[left, right, low, high, shift], n)| {
                let corner = |x: f32, z: f32| Vertex {
                    pos: [x, n as f32 * 40.0, z],
                    uv: [x / 16.0 + shift, 0.0],
                    ..bytemuck::Zeroable::zeroed()
                };
                Surface {
                    verts: vec![
                        corner(left, low),
                        corner(right, low),
                        corner(right, high),
                        corner(left, high),
                    ],
                    indices: vec![0, 1, 2, 0, 2, 3],
                    material: 0,
                    tiles: false,
                }
            });
        wall.lods = vec![Lod {
            name: "wall".into(),
            dist: 0.0,
            surfaces: surfaces.collect(),
            materials: vec!["leaves".into()],
        }];
        wall
    }

    #[test]
    fn a_prop_whose_texels_cover_a_man_along_a_wall_hides_him() {
        // Every other 8 units drawn.
        let stripes = |_: &str| {
            let image = Image {
                width: 2,
                height: 1,
                data: ImageData::Rgba8(vec![0, 0, 0, 255, 0, 0, 0, 0]),
            };
            Cut::of(None, Some(AlphaFunc::Ge128), || Some(image))
        };
        let opaque = |_: &str| Cut::Opaque;
        let wall = [0.0, 160.0, 0.0, 100.0, 0.0];
        let shifted = [0.0, 160.0, 0.0, 100.0, 0.5];
        type Skin<'a> = &'a dyn Fn(&str) -> Cut;
        let cases: [(&str, &[[f32; 5]], Skin, bool); 6] = [
            ("a wall", &[wall], &opaque, true),
            ("a bush", &[[0.0, 70.0, 0.0, 100.0, 0.0]], &opaque, false),
            (
                "half a wall's height",
                &[[0.0, 160.0, 0.0, 50.0, 0.0]],
                &opaque,
                false,
            ),
            ("a fence with gaps", &[wall], &stripes, false),
            (
                "two fences, each before the other's gaps",
                &[wall, shifted],
                &stripes,
                true,
            ),
            (
                "a treetop over a post",
                &[[0.0, 160.0, 90.0, 200.0, 0.0], [0.0, 8.0, 0.0, 100.0, 0.0]],
                &opaque,
                false,
            ),
        ];
        for (name, made_of, skin, hides) in cases {
            let model = cards(made_of);
            assert_eq!(hides_a_man(&model, skin), hides, "{name}");
            let tris = if hides { 2 * made_of.len() } else { 0 };
            assert_eq!(hiding_surfs(&model, skin).0.len(), tris, "{name}");
        }
    }
}
