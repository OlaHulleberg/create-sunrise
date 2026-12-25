//! `StickerBlock`'s effect on who walks over one facing up, as on a slime block.

/// `StickerBlock.stepOn`: the motion of who walks on it, unless they rise or fall.
pub fn step([x, y, z]: [f64; 3]) -> Option<[f64; 3]> {
    let rising = y.abs();
    let kept = 0.4 + rising * 0.2;
    (rising < 0.1).then_some([x * kept, y, z * kept])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walking_is_slowed_and_jumping_is_not() {
        assert_eq!(step([1.0, 0.0, -2.0]), Some([0.4, 0.0, -0.8]));
        assert_eq!(
            step([1.0, -0.05, 0.0]),
            Some([0.41000000000000003, -0.05, 0.0])
        );
        assert_eq!(step([1.0, 0.1, 1.0]), None);
        assert_eq!(step([1.0, -0.4, 1.0]), None);
    }
}
