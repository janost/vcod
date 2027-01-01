//! The tags effects ride on CoD2's and CoD4's models and bodies.

use crate::fx::sim::{TagBolt, TagPose};
use glam::{Mat4, Quat, Vec3};
use std::ops::Deref;
use vcod_common::skeleton::Skeleton;

/// A model tag's fx bolt slot is this plus the bone's index; the weapons' slots stay below it
/// (`cod4_fx::slot`, `play::cod2_fx::ViewTag::slot`).
const TAG_SLOT_BASE: i32 = 16;

/// Where a model or a body stands and its bones' poses in its own space. `model` finds its
/// skeleton.
pub(crate) struct Placed<M, W = Vec<(Vec3, Quat)>> {
    pub model: M,
    pub transform: Mat4,
    pub worlds: W,
}

impl<M, W: Deref<Target = [(Vec3, Quat)]>> Placed<M, W> {
    /// The tag of entity `number`, which stands here on the bones of `skeleton`.
    pub fn bolt(&self, number: u32, skeleton: &Skeleton, tag: &str) -> Option<(TagBolt, TagPose)> {
        let bolt = TagBolt {
            entity: number,
            slot: TAG_SLOT_BASE + bone_named(skeleton, tag)? as i32,
        };
        Some((bolt, self.pose(bolt)?))
    }

    /// Where the tag of a [`Self::bolt`] is.
    pub fn pose(&self, b: TagBolt) -> Option<TagPose> {
        let bone = usize::try_from(b.slot - TAG_SLOT_BASE).ok()?;
        Some(tag_pose(self.transform, *self.worlds.get(bone)?))
    }
}

/// Case-blind, as the engine's script strings are.
pub(crate) fn bone_named(skeleton: &Skeleton, tag: &str) -> Option<usize> {
    let mut bones = skeleton.bones().iter();
    bones.position(|b| b.name.eq_ignore_ascii_case(tag))
}

/// `[forward, left, up]`, as [`TagPose::axis`].
pub(crate) fn axis_of(q: Quat) -> [Vec3; 3] {
    [q * Vec3::X, q * Vec3::Y, q * Vec3::Z]
}

/// `(at, rot)` is in `model`'s space.
pub(crate) fn tag_pose(model: Mat4, (at, rot): (Vec3, Quat)) -> TagPose {
    let (_, turn, _) = model.to_scale_rotation_translation();
    TagPose {
        origin: model.transform_point3(at),
        axis: axis_of(turn * rot),
    }
}
