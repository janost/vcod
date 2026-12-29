//! The Microsoft C runtime's `qsort`, which the Windows clients draw their hudelems by: 1.1 cgame
//! 0x3004b350, 1.5 0x3004d690, UO 0x3005ba40, `CoD2MP_s.exe` 0x57ac90, `iw3mp.exe` 0x671320. It
//! keeps no order of equals, but the one it leaves them in is always the same.

/// Below this many elements it sorts by selection (1.1 0x3004b2e0).
const CUTOFF: usize = 8;

/// `items` ascending by `key`, equals where retail's runtime puts them. A NaN is equal to all, as
/// in the hudelems' comparator (1.1 cgame 0x3001f8e0).
pub fn qsort<T>(items: &mut [T], key: impl Fn(&T) -> f32) {
    let after = |v: &[T], a: usize, b: usize| key(&v[a]) > key(&v[b]);
    let same = |v: &[T], a: usize, b: usize| !after(v, a, b) && !after(v, b, a);
    let mut runs = Vec::new();
    if let Some(last) = items.len().checked_sub(1) {
        runs.push((0, last));
    }
    while let Some((lo, hi)) = runs.pop() {
        if hi - lo < CUTOFF {
            for end in (lo + 1..=hi).rev() {
                let max =
                    (lo + 1..=end).fold(lo, |max, i| if after(items, i, max) { i } else { max });
                items.swap(max, end);
            }
            continue;
        }
        let mut mid = lo + (hi - lo).div_ceil(2);
        for (a, b) in [(lo, mid), (lo, hi), (mid, hi)] {
            if after(items, a, b) {
                items.swap(a, b);
            }
        }
        let (mut left, mut right) = (lo, hi);
        loop {
            left += 1;
            while left < mid && !after(items, left, mid) {
                left += 1;
            }
            if left == mid {
                left += 1;
            }
            while left > mid && left <= hi && !after(items, left, mid) {
                left += 1;
            }
            right -= 1;
            while right > mid && after(items, right, mid) {
                right -= 1;
            }
            if right < left {
                break;
            }
            items.swap(left, right);
            if mid == right {
                mid = left;
            }
        }
        // Back over the equals of the middle one, which stand where they belong.
        while right > mid && same(items, right, mid) {
            right -= 1;
        }
        if right == mid {
            right -= 1;
        }
        while right < mid && right > lo && same(items, right, mid) {
            right -= 1;
        }
        runs.extend([(lo, right), (left, hi)].into_iter().filter(|r| r.0 < r.1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What each of the five leaves of the keys' indices, run under `tools/re/x87emu.py`.
    #[test]
    fn equals_land_where_the_runtime_puts_them() {
        let order = |keys: &[i32]| {
            let mut at: Vec<usize> = (0..keys.len()).collect();
            qsort(&mut at, |&i| keys[i] as f32);
            at
        };
        assert_eq!(order(&[]), []);
        assert_eq!(order(&[0; 8]), [1, 2, 3, 4, 5, 6, 7, 0]);
        assert_eq!(order(&[0; 9]), [0, 1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(order(&[3, 0, 2, 1, 2]), [1, 3, 2, 4, 0]);
        assert_eq!(
            order(&[3, 1, 2, 0, 2, 1, 3, 0, 1, 1, 2, 2, 0, 3, 1, 0, 2, 2, 1, 3]),
            [
                12, 15, 3, 7, 5, 14, 1, 9, 8, 18, 4, 11, 17, 16, 10, 2, 6, 0, 13, 19
            ]
        );
        let full = [
            1, 2, 2, 3, 3, 0, 3, 1, 3, 3, 1, 2, 2, 0, 3, 0, 1, 3, 2, 3, 0, 3, 0, 2, 3, 1, 1, 1, 0,
            1, 1, 3, 2, 2, 3, 2, 0, 3, 1, 1, 3, 0, 3, 2, 1, 3, 3, 2, 3, 2, 0, 2, 3, 0, 1, 1, 1, 0,
            2, 0, 0, 0,
        ];
        assert_eq!(
            order(&full),
            [
                61, 60, 59, 57, 22, 5, 20, 36, 15, 53, 41, 50, 13, 28, 10, 54, 16, 39, 38, 7, 55,
                0, 56, 30, 29, 25, 26, 27, 44, 1, 23, 58, 32, 33, 51, 35, 11, 49, 18, 47, 12, 43,
                2, 14, 40, 45, 46, 17, 48, 37, 19, 34, 52, 9, 8, 6, 4, 3, 21, 42, 24, 31
            ]
        );
    }
}
