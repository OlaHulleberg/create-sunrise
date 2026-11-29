//! Block-position arithmetic that never overflows: positions and offsets come from saved data,
//! packets and the edges of the world, so their sums and distances may leave `i32`.

/// `a + b` per axis, none where an axis overflows.
pub fn checked_add(a: [i32; 3], b: [i32; 3]) -> Option<[i32; 3]> {
    Some([
        a[0].checked_add(b[0])?,
        a[1].checked_add(b[1])?,
        a[2].checked_add(b[2])?,
    ])
}

/// `a - b` per axis, none where an axis overflows.
pub fn checked_sub(a: [i32; 3], b: [i32; 3]) -> Option<[i32; 3]> {
    Some([
        a[0].checked_sub(b[0])?,
        a[1].checked_sub(b[1])?,
        a[2].checked_sub(b[2])?,
    ])
}

/// `a + b` per axis, held at the ends of `i32`.
pub fn saturating_add(a: [i32; 3], b: [i32; 3]) -> [i32; 3] {
    std::array::from_fn(|i| a[i].saturating_add(b[i]))
}

/// `a - b` per axis, held at the ends of `i32`.
pub fn saturating_sub(a: [i32; 3], b: [i32; 3]) -> [i32; 3] {
    std::array::from_fn(|i| a[i].saturating_sub(b[i]))
}

/// `BlockPos.closerThan(pos, range)`: `a` is closer to `b` than `range` (never for a range of
/// 0 or less). Each axis distance is taken in `i64` and checked against the range before
/// squaring, so neither the subtraction nor the squares overflow.
pub fn closer_than(a: [i32; 3], b: [i32; 3], range: i32) -> bool {
    if range <= 0 {
        return false;
    }
    let range = i64::from(range);
    let d = [0, 1, 2].map(|i| (i64::from(a[i]) - i64::from(b[i])).abs());
    d.iter().all(|c| *c < range) && d.iter().map(|c| c * c).sum::<i64>() < range * range
}

/// The squared distance between `a` and `b`, never negative. Each axis difference and its
/// square are taken in `i128`, so neither overflows for any `i32` positions.
pub fn dist_sq(a: [i32; 3], b: [i32; 3]) -> i128 {
    (0..3)
        .map(|i| (i128::from(a[i]) - i128::from(b[i])).pow(2))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAX: i32 = i32::MAX;
    const MIN: i32 = i32::MIN;

    #[test]
    fn checked_add_is_per_axis_and_none_on_any_overflow() {
        assert_eq!(checked_add([1, -2, 3], [4, 5, -6]), Some([5, 3, -3]));
        assert_eq!(checked_add([MAX, MIN, 0], [0, 0, 0]), Some([MAX, MIN, 0]));
        assert_eq!(
            checked_add([MAX - 1, MIN + 1, 0], [1, -1, 0]),
            Some([MAX, MIN, 0])
        );
        assert_eq!(checked_add([MAX, 0, 0], [1, 0, 0]), None);
        assert_eq!(checked_add([0, MIN, 0], [0, -1, 0]), None);
        assert_eq!(checked_add([0, 0, MAX], [0, 0, MAX]), None);
        assert_eq!(checked_add([MIN, MIN, MIN], [MIN, MIN, MIN]), None);
    }

    #[test]
    fn checked_sub_is_per_axis_and_none_on_any_overflow() {
        assert_eq!(checked_sub([1, -2, 3], [4, 5, -6]), Some([-3, -7, 9]));
        assert_eq!(checked_sub([MAX, MIN, 0], [0, 0, 0]), Some([MAX, MIN, 0]));
        assert_eq!(
            checked_sub([MIN + 1, MAX - 1, 0], [1, -1, 0]),
            Some([MIN, MAX, 0])
        );
        assert_eq!(checked_sub([MIN, 0, 0], [1, 0, 0]), None);
        assert_eq!(checked_sub([0, MAX, 0], [0, -1, 0]), None);
        assert_eq!(checked_sub([0, 0, -1], [0, 0, MAX]), Some([0, 0, MIN]));
        assert_eq!(checked_sub([0, 0, -2], [0, 0, MAX]), None);
        assert_eq!(checked_sub([MAX, MAX, MAX], [MIN, MIN, MIN]), None);
    }

    #[test]
    fn saturating_add_holds_each_axis_at_the_ends() {
        assert_eq!(saturating_add([1, -2, 3], [4, 5, -6]), [5, 3, -3]);
        assert_eq!(saturating_add([MAX, MIN, 1], [1, -1, 2]), [MAX, MIN, 3]);
        assert_eq!(
            saturating_add([MAX, MAX, MIN], [MAX, 1, MIN]),
            [MAX, MAX, MIN]
        );
        assert_eq!(saturating_add([MAX, MIN, 0], [MIN, MAX, 0]), [-1, -1, 0]);
    }

    #[test]
    fn saturating_sub_holds_each_axis_at_the_ends() {
        assert_eq!(saturating_sub([1, -2, 3], [4, 5, -6]), [-3, -7, 9]);
        assert_eq!(saturating_sub([MIN, MAX, 1], [1, -1, 2]), [MIN, MAX, -1]);
        assert_eq!(
            saturating_sub([MAX, MAX, MAX], [MIN, MIN, MIN]),
            [MAX, MAX, MAX]
        );
        assert_eq!(
            saturating_sub([MIN, MIN, MIN], [MAX, MAX, MAX]),
            [MIN, MIN, MIN]
        );
        assert_eq!(saturating_sub([MAX, MIN, 0], [MAX, MIN, 0]), [0, 0, 0]);
    }

    #[test]
    fn closer_than_is_strict_on_each_axis_and_on_the_squared_sum() {
        // 4 on one axis is closer than 5; 5 is not.
        assert!(closer_than([0, 0, 0], [4, 0, 0], 5));
        assert!(!closer_than([0, 0, 0], [5, 0, 0], 5));
        assert!(!closer_than([0, 0, 0], [0, -5, 0], 5));
        // 4² + 3² = 25 is not closer than 5; 3² + 3² + 2² = 22 is.
        assert!(!closer_than([0, 0, 0], [4, 3, 0], 5));
        assert!(closer_than([0, 0, 0], [3, 3, 2], 5));
        // The same point is closer than any positive range, including 1.
        assert!(closer_than([7, 7, 7], [7, 7, 7], 1));
        assert!(!closer_than([0, 0, 0], [1, 0, 0], 1));
    }

    #[test]
    fn closer_than_is_never_true_for_a_range_of_zero_or_less() {
        assert!(!closer_than([0, 0, 0], [0, 0, 0], 0));
        assert!(!closer_than([0, 0, 0], [0, 0, 0], -1));
        assert!(!closer_than([0, 0, 0], [0, 0, 0], MIN));
        assert!(!closer_than([0, 0, 0], [1, 0, 0], -5));
    }

    #[test]
    fn closer_than_does_not_overflow_or_wrap_at_the_edges_of_the_world() {
        assert!(!closer_than([MAX, MAX, MAX], [MIN, MIN, MIN], 5));
        assert!(!closer_than([MAX, 0, 0], [MIN, 0, 0], 5));
        assert!(!closer_than([MIN, 0, 0], [MAX, 0, 0], 5));
        assert!(closer_than([MIN, 0, 0], [MIN + 3, 0, 0], 5));
        assert!(closer_than([MAX, MAX, MAX], [MAX - 2, MAX - 2, MAX - 2], 5));
        assert!(!closer_than([MAX, 0, 0], [MAX - 5, 0, 0], 5));
        // A huge range squares in i64: one axis fits, two together pass the squared range.
        assert!(!closer_than([MAX, 0, 0], [MIN, 0, 0], MAX));
        assert!(!closer_than([MAX, 0, 0], [0, 0, 0], MAX));
        assert!(closer_than([MAX - 1, 0, 0], [0, 0, 0], MAX));
        assert!(!closer_than([MAX - 1, MAX - 1, 0], [0, 0, 0], MAX));
    }

    #[test]
    fn dist_sq_is_exact_and_never_negative_at_the_edges_of_the_world() {
        assert_eq!(dist_sq([1, 2, 3], [4, 6, 3]), 25);
        assert_eq!(dist_sq([MAX, 0, 0], [MIN, 0, 0]), 0xFFFF_FFFF_i128.pow(2));
        assert_eq!(
            dist_sq([MIN, MIN, MIN], [MAX, MAX, MAX]),
            3 * 0xFFFF_FFFF_i128.pow(2)
        );
        assert_eq!(dist_sq([MAX, MIN, 0], [MAX, MIN, 0]), 0);
    }
}
