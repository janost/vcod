//! The locational trace: a ray against the per-bone hit boxes of a posed
//! skeleton, which is where a hit's 0..18 location index comes from.
//! `docs/research/cod11-combat.md` section 3.

use crate::fguard::clamp;
use crate::patch::Arith;
use crate::skeleton::{PoseBuffer, Skeleton, axes_stored};
use glam::{Quat, Vec3};

/// The winning bone, in the frame the ray was given in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoneHit {
    /// Along `start..end`; 0 when the ray started inside a box.
    pub fraction: f32,
    pub hit_location: u8,
    /// Skeleton bone index.
    pub bone: usize,
    /// The segment lies inside this bone's box end to end, which retail
    /// reports as all-solid at fraction 0 and returns on at once.
    pub start_solid: bool,
    /// The struck face's outward normal, a signed axis of the bone's frame
    /// turned into the ray's (combat doc 3.1); zero on a start-solid.
    pub normal: Vec3,
}

/// The priority the trace ranks candidates by, one byte per hit location.
/// `bulletPriorityMap` and `riflePriorityMap` (combat doc, 2.3).
pub type PriorityMap = [u8; 19];

/// Where `bestPriority` starts, so `gun` (priority 0) and `none` (1) are
/// never hit under either shipped map.
const MIN_PRIORITY: u8 = 2;

/// Entry fraction of a segment through an AABB and the entered face's
/// outward normal, or `None` when it misses. The bool is set when the
/// segment starts inside.
fn slab(start: Vec3, dir: Vec3, lo: Vec3, hi: Vec3) -> Option<(f32, bool, Vec3)> {
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    let mut inside = true;
    let mut normal = Vec3::ZERO;
    for axis in 0..3 {
        if dir[axis].abs() < 1e-6 {
            if start[axis] < lo[axis] || start[axis] > hi[axis] {
                return None;
            }
            continue;
        }
        let inv = 1.0 / dir[axis];
        let (mut a, mut b) = (
            (lo[axis] - start[axis]) * inv,
            (hi[axis] - start[axis]) * inv,
        );
        if a > b {
            std::mem::swap(&mut a, &mut b);
        }
        if a > t0 {
            t0 = a;
            inside = false;
            normal = Vec3::ZERO;
            normal[axis] = -dir[axis].signum();
        }
        t1 = t1.min(b);
        if t0 > t1 {
            return None;
        }
    }
    Some((t0, inside, normal))
}

/// The bone `start..end` scores, in the skeleton's frame (combat doc 3): a box is clipped to the
/// best fraction, a higher priority wins, an equal one only when nearer. A segment inside a box
/// ends the walk; one that only starts in it scores nothing (1.1d 0x80c4bc5, UO 0x80c7a8a).
pub fn bone_trace(
    skel: &Skeleton,
    pose: &PoseBuffer,
    start: Vec3,
    end: Vec3,
    priority: &PriorityMap,
    limit: f32,
) -> Option<BoneHit> {
    bone_trace_worlds(skel, &pose.bone_worlds(skel), start, end, priority, limit)
}

/// [`bone_trace`] on bones another build composed: `worlds` each bone's
/// place and turn in the skeleton's frame, in its order.
pub fn bone_trace_worlds(
    skel: &Skeleton,
    worlds: &[(Vec3, Quat)],
    start: Vec3,
    end: Vec3,
    priority: &PriorityMap,
    limit: f32,
) -> Option<BoneHit> {
    trace_worlds(skel, worlds, start, end, priority, limit, false)
}

/// 1.7's `DObjTraceline` (`cod4_lnxded` 0x81acb18, cod4-combat.md 5.3): a box of higher priority is
/// clipped to the trace's own `limit` (0x81ad293..0x81ad2a5) and wins wherever along it, an equal
/// one only nearer (0x81ad8a1..0x81ad907): the order of the bones does not matter.
pub fn bone_trace_worlds_cod4(
    skel: &Skeleton,
    worlds: &[(Vec3, Quat)],
    start: Vec3,
    end: Vec3,
    priority: &PriorityMap,
    limit: f32,
) -> Option<BoneHit> {
    trace_worlds(skel, worlds, start, end, priority, limit, true)
}

/// The walk of both rules: `higher_to_limit` clips a higher priority to
/// `limit` (1.7), else every box to the best fraction so far (1.1d, UO).
fn trace_worlds(
    skel: &Skeleton,
    worlds: &[(Vec3, Quat)],
    start: Vec3,
    end: Vec3,
    priority: &PriorityMap,
    limit: f32,
    higher_to_limit: bool,
) -> Option<BoneHit> {
    let mut best: Option<BoneHit> = None;
    let mut best_priority = MIN_PRIORITY;
    for (bi, b) in skel.bones().iter().enumerate() {
        if !b.has_hit_box() {
            continue;
        }
        let prio = priority.get(b.hit_location as usize).copied().unwrap_or(0);
        if prio < best_priority {
            continue;
        }
        // Into the bone's own frame, where the box is an AABB.
        let (bp, br) = worlds[bi];
        let inv = br.inverse();
        let (ls, le) = (inv * (start - bp), inv * (end - bp));
        let Some((t, inside, n)) = slab(ls, le - ls, b.hit_mins, b.hit_maxs) else {
            continue;
        };
        let ends_in = (0..3).all(|a| le[a] >= b.hit_mins[a] && le[a] <= b.hit_maxs[a]);
        if inside && !ends_in {
            continue;
        }
        if inside {
            return Some(BoneHit {
                fraction: 0.0,
                hit_location: b.hit_location,
                bone: bi,
                start_solid: true,
                normal: Vec3::ZERO,
            });
        }
        let bound = match best {
            Some(h) if !(higher_to_limit && prio > best_priority) => h.fraction,
            _ => limit,
        };
        if t > bound || (prio == best_priority && best.is_some() && t >= bound) {
            continue;
        }
        best_priority = prio;
        best = Some(BoneHit {
            fraction: t,
            hit_location: b.hit_location,
            bone: bi,
            start_solid: false,
            normal: br * n,
        });
    }
    best
}

/// Every bone of a pose in the skeleton's frame as one build composes it, for [`bone_trace_in`].
pub enum BoneWorlds {
    /// 1.1d's with `kept`, else 1.5b's and UO's.
    Engine {
        bones: Vec<EngineBone>,
        kept: bool,
    },
    Msvc(Vec<(Vec3, Quat)>),
}

pub struct EngineBone {
    origin: Vec3,
    axes: [Vec3; 3],
    /// A ball around the hit box and [`BALL_MARGIN`].
    ball: Vec3,
    ball_radius: f32,
}

/// Units past any rounding of the slab test, so a segment outside the ball misses the box.
const BALL_MARGIN: f32 = 1.0;

impl BoneWorlds {
    pub fn of(skel: &Skeleton, pose: &PoseBuffer, arith: Arith) -> BoneWorlds {
        // Retail's build off the engine-side records where the pose kept them.
        let (built, kept) = match arith {
            Arith::Stored => (pose.stored_worlds(skel), false),
            Arith::Kept => (pose.kept_worlds(skel), true),
            Arith::Msvc => return BoneWorlds::Msvc(pose.bone_worlds(skel)),
        };
        let worlds: Vec<(Vec3, [Vec3; 3])> = match built {
            Some(w) => w.iter().map(|b| (b.origin, b.axes)).collect(),
            None => pose
                .bone_worlds(skel)
                .iter()
                .map(|&(p, q)| (p, axes_stored(q.to_array())))
                .collect(),
        };
        let bones = (skel.bones().iter().zip(worlds))
            .map(|(b, (origin, axes))| {
                let mid = (b.hit_mins + b.hit_maxs) * 0.5;
                EngineBone {
                    origin,
                    axes,
                    ball: origin + axes[0] * mid.x + axes[1] * mid.y + axes[2] * mid.z,
                    ball_radius: b.hit_maxs.distance(mid) + BALL_MARGIN,
                }
            })
            .collect();
        BoneWorlds::Engine { bones, kept }
    }
}

/// [`bone_trace`] in the build that composed `worlds` (`SV_LocationalTraceModel`; cod11-combat.md
/// 3.1.1 and 3.1.3): 1.1d's (`cod_lnxded` 0x80c4564) stores each moved point and the fraction,
/// 1.5b's and UO's (1.5b 0x80d2000, UO 0x80c7394) every assignment. The Windows cgames' stand in [`bone_trace`].
pub fn bone_trace_in(
    skel: &Skeleton,
    worlds: &BoneWorlds,
    start: Vec3,
    end: Vec3,
    priority: &PriorityMap,
    limit: f32,
) -> Option<BoneHit> {
    match worlds {
        BoneWorlds::Engine { bones, kept } => {
            bone_trace_engine(skel, bones, start, end, priority, limit, *kept)
        }
        BoneWorlds::Msvc(bones) => bone_trace_worlds(skel, bones, start, end, priority, limit),
    }
}

/// A float variable the -O0 build stores.
fn st(x: f64) -> f32 {
    x as f32
}

/// UO 0x80c72ea (1.5b 0x80d1f56): `p` into the frame whose axes are
/// `rows`, at `origin`: each difference stored, each dot product rounded
/// once.
pub fn into_frame_stored(p: Vec3, rows: &[Vec3; 3], origin: Vec3) -> Vec3 {
    let d = (p - origin).as_dvec3();
    let dot = |r: Vec3| st(d.x * f64::from(r.x) + d.y * f64::from(r.y) + d.z * f64::from(r.z));
    Vec3::new(dot(rows[0]), dot(rows[1]), dot(rows[2]))
}

/// 1.1d `cod_lnxded` 0x80c49ac..0x80c4aab (the body's frame 0x8066520
/// alike): `p` into the frame whose axes are `rows`, at `origin`: each
/// difference kept on the stack, each dot product rounded once.
pub fn into_frame_kept(p: Vec3, rows: &[Vec3; 3], origin: Vec3) -> Vec3 {
    let d = p.as_dvec3() - origin.as_dvec3();
    let dot = |r: Vec3| st((d.x * f64::from(r.x) + d.y * f64::from(r.y)) + d.z * f64::from(r.z));
    Vec3::new(dot(rows[0]), dot(rows[1]), dot(rows[2]))
}

/// The engine's slab test: 1.5b's and UO's store for store (UO 0x80c788a..0x80c7a8a), or 1.1d's
/// (`kept`, 0x80c4ad0..0x80c4bce), all on the stack, its exit starting at the stored fraction and
/// the entry rounded once into the result (0x80c4c4f).
fn bone_trace_engine(
    skel: &Skeleton,
    worlds: &[EngineBone],
    start: Vec3,
    end: Vec3,
    priority: &PriorityMap,
    limit: f32,
    kept: bool,
) -> Option<BoneHit> {
    let into = if kept {
        into_frame_kept
    } else {
        into_frame_stored
    };
    // A float the -O0 builds store; 1.1d's stays on the stack.
    let r = |x: f64| if kept { x } else { f64::from(st(x)) };
    let along = end - start;
    let per_length_sq = along.length_squared().recip();
    let mut best: Option<BoneHit> = None;
    let mut fraction = limit;
    let mut best_priority = MIN_PRIORITY;
    'bones: for (bi, b) in skel.bones().iter().enumerate() {
        if !b.has_hit_box() {
            continue;
        }
        let prio = priority.get(b.hit_location as usize).copied().unwrap_or(0);
        if prio < best_priority {
            continue;
        }
        let world = &worlds[bi];
        let t = clamp((world.ball - start).dot(along) * per_length_sq, 0.0, 1.0);
        let off = start + along * t - world.ball;
        if off.length_squared() > world.ball_radius * world.ball_radius {
            continue;
        }
        let (bp, rows) = (world.origin, &world.axes);
        let (ls, le) = (into(start, rows, bp), into(end, rows, bp));
        let (mut enter, mut exit) = (0.0f64, f64::from(fraction));
        let (mut starts_in, mut ends_in) = (true, true);
        let mut face: Option<(usize, f32)> = None;
        for (sign, planes) in [(-1.0f32, b.hit_mins), (1.0, b.hit_maxs)] {
            for axis in 0..3 {
                let d1 = r((f64::from(ls[axis]) - f64::from(planes[axis])) * f64::from(sign));
                let d2 = r((f64::from(le[axis]) - f64::from(planes[axis])) * f64::from(sign));
                if d1 > 0.0 {
                    if d2 > 0.0 {
                        continue 'bones;
                    }
                    starts_in = false;
                    let den = r(d1 - d2);
                    if d1 > enter * den {
                        enter = r(d1 / den);
                        if enter >= exit {
                            continue 'bones;
                        }
                        face = Some((axis, sign));
                    }
                } else if d2 > 0.0 {
                    ends_in = false;
                    let den = r(d1 - d2);
                    if d1 > exit * den {
                        exit = r(d1 / den);
                        if enter >= exit {
                            continue 'bones;
                        }
                    }
                }
            }
        }
        // Flags the trace start-solid, which nothing reads, and scores nothing here (UO 0x80c7a8a,
        // 1.1d 0x80c4bc5).
        if starts_in && !ends_in {
            continue;
        }
        if starts_in {
            return Some(BoneHit {
                fraction: 0.0,
                hit_location: b.hit_location,
                bone: bi,
                start_solid: true,
                normal: Vec3::ZERO,
            });
        }
        if prio == best_priority && best.is_some() && enter >= f64::from(fraction) {
            continue;
        }
        let enter = st(enter);
        best_priority = prio;
        fraction = enter;
        let normal = face.map_or(Vec3::ZERO, |(axis, sign)| rows[axis] * sign);
        best = Some(BoneHit {
            fraction: enter,
            hit_location: b.hit_location,
            bone: bi,
            start_solid: false,
            normal,
        });
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Bone, Model};
    use glam::Quat;

    /// `riflePriorityMap` (combat doc, 2.3).
    const RIFLE: PriorityMap = [1, 9, 9, 9, 8, 7, 6, 6, 6, 6, 5, 5, 4, 4, 4, 4, 3, 3, 0];

    fn bone(name: &str, pos: Vec3, half: Vec3, hit_location: u8) -> Bone {
        Bone {
            name: name.into(),
            parent: -1,
            pos,
            rot: Quat::IDENTITY,
            local_pos: pos,
            local_rot: Quat::IDENTITY,
            hit_mins: -half,
            hit_maxs: half,
            hit_location,
        }
    }

    /// Unparented bones at the positions given, so a ray down +X meets their
    /// boxes in order and only the trace's ranking is under test.
    fn rig(bones: Vec<Bone>) -> (Skeleton, PoseBuffer) {
        let m = Model::rig("t", bones);
        let skel = Skeleton::build(&[&m]);
        let pose = PoseBuffer::new(&skel);
        (skel, pose)
    }

    fn shoot(skel: &Skeleton, pose: &PoseBuffer, from: Vec3) -> Option<BoneHit> {
        bone_trace(skel, pose, from, from + Vec3::X * 100.0, &RIFLE, 1.0)
    }

    #[test]
    fn priority_beats_distance_only_in_bone_order() {
        // an arm (6) in front of the head (9): the head scores when it is
        // listed first, the arm when it is, which clips the head's box
        let arm = bone("arm", Vec3::new(20.0, 0.0, 0.0), Vec3::splat(2.0), 6);
        let head = bone("head", Vec3::new(50.0, 0.0, 0.0), Vec3::splat(2.0), 2);
        let (skel, pose) = rig(vec![head.clone(), arm.clone()]);
        let hit = shoot(&skel, &pose, Vec3::ZERO).unwrap();
        assert_eq!(hit.hit_location, 2);
        assert!((hit.fraction - 0.48).abs() < 1e-3, "{}", hit.fraction);
        assert_eq!(hit.normal, -Vec3::X);
        let (skel, pose) = rig(vec![arm, head]);
        let hit = shoot(&skel, &pose, Vec3::ZERO).unwrap();
        assert_eq!(hit.hit_location, 6);
        assert!((hit.fraction - 0.18).abs() < 1e-3, "{}", hit.fraction);
    }

    /// The stored build's fractions sit within float steps of the kept ones.
    #[test]
    fn the_stored_build_ranks_alike() {
        let arm = bone("arm", Vec3::new(20.0, 0.0, 0.0), Vec3::splat(2.0), 6);
        let head = bone("head", Vec3::new(50.0, 0.0, 0.0), Vec3::splat(2.0), 2);
        for listed in [vec![head.clone(), arm.clone()], vec![arm, head]] {
            let (skel, pose) = rig(listed);
            let to = Vec3::X * 100.0;
            let [kept, stored] = [Arith::Kept, Arith::Stored].map(|arith| {
                let worlds = BoneWorlds::of(&skel, &pose, arith);
                bone_trace_in(&skel, &worlds, Vec3::ZERO, to, &RIFLE, 1.0).unwrap()
            });
            assert_eq!(stored.hit_location, kept.hit_location);
            assert_eq!(stored.normal, kept.normal);
            assert!((stored.fraction - kept.fraction).abs() < 1e-6);
        }
    }

    #[test]
    fn stored_axes_follow_the_quaternion() {
        let q = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let [x, y, z] = axes_stored(q.to_array());
        assert!((x - Vec3::Y).abs().max_element() < 1e-6, "{x}");
        assert!((y + Vec3::X).abs().max_element() < 1e-6, "{y}");
        assert_eq!(z, Vec3::Z);
        assert_eq!(
            axes_stored(Quat::IDENTITY.to_array()),
            [Vec3::X, Vec3::Y, Vec3::Z]
        );
    }

    #[test]
    fn a_box_past_the_limit_never_scores() {
        let (skel, pose) = rig(vec![bone(
            "head",
            Vec3::new(50.0, 0.0, 0.0),
            Vec3::splat(2.0),
            2,
        )]);
        let from = Vec3::ZERO;
        assert!(bone_trace(&skel, &pose, from, from + Vec3::X * 100.0, &RIFLE, 0.4).is_none());
    }

    #[test]
    fn equal_priority_goes_to_the_nearer_hit() {
        // two upper legs, same priority; the near one wins whichever order
        // the bones are listed in
        for order in [[0usize, 1], [1, 0]] {
            let far = bone("far", Vec3::new(60.0, 0.0, 0.0), Vec3::splat(2.0), 12);
            let near = bone("near", Vec3::new(20.0, 0.0, 0.0), Vec3::splat(2.0), 13);
            let mut listed = vec![far, near];
            if order == [1, 0] {
                listed.swap(0, 1);
            }
            let (skel, pose) = rig(listed);
            let hit = shoot(&skel, &pose, Vec3::ZERO).unwrap();
            assert_eq!(hit.hit_location, 13, "order {order:?}");
        }
    }

    #[test]
    fn a_zero_size_box_is_skipped() {
        let (skel, pose) = rig(vec![
            bone("off", Vec3::new(20.0, 0.0, 0.0), Vec3::ZERO, 2),
            bone("torso", Vec3::new(50.0, 0.0, 0.0), Vec3::splat(2.0), 4),
        ]);
        assert_eq!(shoot(&skel, &pose, Vec3::ZERO).unwrap().hit_location, 4);
    }

    #[test]
    fn gun_and_none_bones_are_never_hit() {
        let (skel, pose) = rig(vec![
            bone(
                "tag_weapon_right",
                Vec3::new(20.0, 0.0, 0.0),
                Vec3::splat(2.0),
                18,
            ),
            bone("tag_origin", Vec3::new(30.0, 0.0, 0.0), Vec3::splat(2.0), 0),
        ]);
        assert!(shoot(&skel, &pose, Vec3::ZERO).is_none());
    }

    #[test]
    fn a_segment_leaving_a_box_it_starts_in_goes_on() {
        let (skel, pose) = rig(vec![
            bone("torso", Vec3::new(0.0, 0.0, 0.0), Vec3::splat(5.0), 4),
            bone("head", Vec3::new(50.0, 0.0, 0.0), Vec3::splat(2.0), 2),
        ]);
        for arith in [Arith::Kept, Arith::Stored] {
            let to = Vec3::X * 100.0;
            let worlds = BoneWorlds::of(&skel, &pose, arith);
            let hit = bone_trace_in(&skel, &worlds, Vec3::ZERO, to, &RIFLE, 1.0).unwrap();
            assert!(!hit.start_solid);
            assert_eq!(hit.hit_location, 2);
            assert!((hit.fraction - 0.48).abs() < 1e-3, "{}", hit.fraction);
        }
    }

    #[test]
    fn a_segment_inside_a_box_is_all_solid() {
        let (skel, pose) = rig(vec![
            bone("torso", Vec3::new(0.0, 0.0, 0.0), Vec3::splat(5.0), 4),
            bone("head", Vec3::new(3.0, 0.0, 0.0), Vec3::splat(2.0), 2),
        ]);
        for arith in [Arith::Kept, Arith::Stored] {
            let to = Vec3::X * 2.0;
            let worlds = BoneWorlds::of(&skel, &pose, arith);
            let hit = bone_trace_in(&skel, &worlds, Vec3::ZERO, to, &RIFLE, 1.0).unwrap();
            assert!(hit.start_solid);
            assert_eq!((hit.fraction, hit.hit_location), (0.0, 4));
        }
    }

    #[test]
    fn a_ray_through_the_column_that_meets_no_box_misses() {
        let (skel, pose) = rig(vec![bone(
            "torso",
            Vec3::new(50.0, 0.0, 0.0),
            Vec3::splat(2.0),
            4,
        )]);
        assert!(shoot(&skel, &pose, Vec3::new(0.0, 0.0, 10.0)).is_none());
    }

    #[test]
    fn the_box_follows_the_posed_bone() {
        let head = Bone {
            parent: 0,
            local_pos: Vec3::new(50.0, 0.0, 0.0),
            ..bone("head", Vec3::new(50.0, 0.0, 0.0), Vec3::splat(2.0), 2)
        };
        let (skel, mut pose) = rig(vec![bone("root", Vec3::ZERO, Vec3::ZERO, 0), head]);
        assert_eq!(shoot(&skel, &pose, Vec3::ZERO).unwrap().hit_location, 2);

        // a quarter turn on the root swings the head box onto +Y
        let quarter = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        pose.set_local(0, Vec3::ZERO, quarter);
        assert!(shoot(&skel, &pose, Vec3::ZERO).is_none());
        let hit = bone_trace(&skel, &pose, Vec3::ZERO, Vec3::Y * 100.0, &RIFLE, 1.0).unwrap();
        assert_eq!(hit.hit_location, 2);
        // the face met is the box's -X side, turned onto -Y with the bone
        assert!((hit.normal + Vec3::Y).length() < 1e-5, "{}", hit.normal);
    }
}
