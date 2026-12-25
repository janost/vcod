//! A trigger's brushes as clip planes and the box test against them, apart
//! from `trigger.rs`: a nav graph keeps off the triggers that hurt, so this
//! file is among the sources its kept copies are keyed on
//! (`nav_sources.rs`).

use glam::Vec3;

/// One submodel brush as clip planes, model-local: the entity's current origin is applied at test
/// time. Point p is inside iff n·p <= d for every plane.
#[derive(Clone)]
pub struct BrushHull {
    pub planes: Vec<(Vec3, f32)>,
}

/// Every lump-27 submodel's brushes as clip planes, by model number; model 0's list is empty (its
/// triggers use the world copy). `CollisionWorld` drops trigger brushes, so they are decoded off
/// the lump here.
pub fn model_brush_hulls(bsp: &vcod_common::mapworld::MapWorld) -> Vec<Vec<BrushHull>> {
    bsp.models
        .iter()
        .enumerate()
        .map(|(mi, model)| {
            if mi == 0 {
                return Vec::new();
            }
            let range =
                model.first_brush as usize..(model.first_brush + model.num_brushes) as usize;
            bsp.brushes[range]
                .iter()
                .map(|b| {
                    let mut planes = Vec::new();
                    vcod_common::collision::brush_side_planes(bsp, b, Vec3::ZERO, &mut planes);
                    BrushHull { planes }
                })
                .collect()
        })
        .collect()
}

/// Whether an absolute box touches any of a model's brushes, the model sitting at `origin`: Q3's
/// separating-plane test.
pub(crate) fn box_contacts_hulls(
    centre: Vec3,
    half: Vec3,
    origin: Vec3,
    hulls: &[BrushHull],
) -> bool {
    let c = centre - origin;
    hulls.iter().any(|b| {
        b.planes.iter().all(|&(n, d)| {
            let r = n.x.abs() * half.x + n.y.abs() * half.y + n.z.abs() * half.z;
            n.dot(c) - r <= d
        })
    })
}
