//! 0x597800, the polygon cut every world 0 and 1 collider shares (box,
//! brush and cylinder geoms; cod4-gsc.md 3.6.4, 3.6.5, 3.6.7).

use super::Out;
use crate::collision::BrushFaces;
use crate::ode::math::{V3, cross, dot, sub, w};

/// A plane `n . x = d`.
pub type Plane = (V3, f32);

/// The plane's meet with the segment from `b` to `a`: `(a - b) t + b`,
/// `t = (d - n . b) / n . (a - b)` stored; none when `n . (a - b)` stored
/// is 0.
fn meet(a: V3, b: V3, (n, d): Plane) -> Option<V3> {
    let s = dot(sub(a, b), n);
    if s == 0.0 {
        return None;
    }
    let t = ((w(d) - w(dot(b, n))) / w(s)) as f32;
    Some(std::array::from_fn(|k| {
        ((w(a[k]) - w(b[k])) * w(t) + w(b[k])) as f32
    }))
}

/// 0x597800: the polygon cut to `n . p <= d` in place (a NaN is out: the `fcompp` at 0x597854 sets
/// C0 unordered) and its count, 0 when none is in. One vertex out becomes its two meets, a longer
/// run its ends' meets (0x597440). A meet whose edge lies along the plane leaves its vertex.
pub fn clip(p: &mut Vec<V3>, plane: Plane) -> usize {
    let len = p.len();
    if len == 0 {
        return 0;
    }
    let (n, d) = plane;
    let inside = |v: V3| w(d) >= w(dot(v, n));
    let last_in = inside(p[len - 1]);
    let (mut prev, mut prev_in) = (len - 1, last_in);
    let (mut any, mut exit, mut entry) = (false, None, None);
    for i in 0..len {
        let cur_in = if i == len - 1 { last_in } else { inside(p[i]) };
        if prev_in {
            any = true;
            if !cur_in {
                exit = Some((prev, i));
            }
        } else if cur_in {
            entry = Some((prev, i));
        }
        (prev, prev_in) = (i, cur_in);
    }
    if !any {
        return 0;
    }
    let Some((a, o)) = exit else { return len };
    let Some((c, e)) = entry else { return len };
    if o == c {
        // 0x597af6: room for a second vertex after the one out
        p.insert(o + 1, p[o]);
        let n2 = len + 1;
        let s = (c + 1) % n2;
        let after = (s + 1) % n2;
        let a = if a > o { a + 1 } else { a };
        let out = p[o];
        p[s] = meet(out, p[after], plane).unwrap_or(out);
        if let Some(v) = meet(out, p[a], plane) {
            p[o] = v;
        }
        return n2;
    }
    if let Some(v) = meet(p[o], p[a], plane) {
        p[o] = v;
    }
    if let Some(v) = meet(p[c], p[e], plane) {
        p[c] = v;
    }
    // 0x597440: the vertices strictly between the run's ends go
    if (o + 1) % len != c {
        if o < c {
            p.drain(o + 1..c);
        } else {
            p.truncate(o + 1);
            p.drain(..c);
        }
    }
    p.len()
}

/// 0x5974b0: whether `p` turns against `n`, read off the first edge crossed with the first later
/// one whose cross is over 0.1 squared (0x6df494); a NaN dot reads with `n`. `None`: no such pair.
pub fn turns_against(p: &[V3], n: V3) -> Option<bool> {
    if p.len() < 3 {
        return None;
    }
    let e0 = sub(p[1], p[0]);
    (1..p.len() - 1)
        .map(|i| cross(e0, sub(p[i + 1], p[i])))
        .find(|&c| dot(c, c) > 0.01)
        .map(|c| dot(c, n) < 0.0)
}

/// 0x5975e0: the plane through `prev` holding the edge to `cur` and `n`, unnormalized: `n x e`
/// when the winding turns against `n`, else `e x n`; none when the edge or the normal is under
/// 0.1 squared (the double at 0x70b040).
pub fn edge_plane(prev: V3, cur: V3, n: V3, against: bool) -> Option<Plane> {
    const MIN: f64 = 0.100_000_001_490_116_12;
    let e = sub(cur, prev);
    if w(dot(e, e)) < MIN {
        return None;
    }
    let m = if against { cross(n, e) } else { cross(e, n) };
    if w(dot(m, m)) < MIN {
        return None;
    }
    Some((m, dot(prev, m)))
}

/// 0x597e70: `p` cut by each edge plane of `clipper` along `n`, from its last corner round; empty
/// when the winding's sense cannot be read or a cut leaves fewer than three corners.
pub fn clip_by(mut p: Vec<V3>, clipper: &[V3], n: V3) -> Vec<V3> {
    let Some(against) = turns_against(clipper, n) else {
        return Vec::new();
    };
    let mut prev = clipper[clipper.len() - 1];
    for &cur in clipper {
        if let Some(plane) = edge_plane(prev, cur, n, against)
            && clip(&mut p, plane) < 3
        {
            return Vec::new();
        }
        prev = cur;
    }
    p
}

/// 0x5989f0: each point of the incident polygon cut to the reference winding `r` (0x597e70)
/// strictly behind the reference plane is a contact of that depth (`d - n . p`), along `normal`,
/// while `out` has room.
pub fn contacts(
    out: &mut Out,
    incident: Vec<V3>,
    r: &[V3],
    (n, d): Plane,
    normal: V3,
    surface: u32,
) {
    for p in clip_by(incident, r, n) {
        let depth = (w(d) - w(dot(n, p))) as f32;
        if depth > 0.0 && !out.push(p, normal, depth, surface) {
            return;
        }
    }
}

/// 0x598d60: of the faces with a winding (`wound`, by face), the one whose normal is most against
/// `n`, its dot under -0.1 (the double at 0x70b490).
pub fn facing(n: V3, f: &BrushFaces, wound: impl Iterator<Item = bool>) -> Option<usize> {
    const MAX_DOT: f64 = -0.100_000_001_490_116_12;
    let (mut best, mut at) = (2.0f32, None);
    for (k, (&(pn, _), wound)) in f.planes.iter().zip(wound).enumerate() {
        let s = dot(pn, n);
        if wound && s < best && w(s) < MAX_DOT {
            (best, at) = (s, Some(k));
        }
    }
    at
}

#[cfg(test)]
mod tests {
    use super::{clip, turns_against};

    #[test]
    fn a_clip_past_one_corner_puts_a_corner_in() {
        let mut p = vec![
            [0.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [2.0, 2.0, 0.0],
            [0.0, 2.0, 0.0],
        ];
        assert_eq!(clip(&mut p, ([1.0, 1.0, 0.0], 3.0)), 5);
        assert_eq!(
            p,
            [
                [0.0, 0.0, 0.0],
                [2.0, 0.0, 0.0],
                [2.0, 1.0, 0.0],
                [1.0, 2.0, 0.0],
                [0.0, 2.0, 0.0]
            ]
        );
    }

    #[test]
    fn a_clip_past_two_corners_moves_them_onto_the_plane() {
        let mut p = vec![
            [0.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [2.0, 2.0, 0.0],
            [0.0, 2.0, 0.0],
        ];
        assert_eq!(clip(&mut p, ([1.0, 0.0, 0.0], 1.0)), 4);
        assert_eq!(
            p,
            [
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [1.0, 2.0, 0.0],
                [0.0, 2.0, 0.0]
            ]
        );
    }

    /// NaN as the binary's compares read it: a corner is out (0x597854), a winding turns with
    /// its normal (cod4-gsc.md 3.6.7).
    #[test]
    fn a_nan_corner_is_out() {
        let mut p = vec![[f32::NAN, 0.0, 0.0]; 3];
        assert_eq!(clip(&mut p, ([1.0, 0.0, 0.0], 1.0)), 0);
        let tri = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0]];
        let sense = turns_against(&tri, [f32::NAN; 3]);
        assert_eq!(sense, Some(false), "a NaN dot");
    }
}
