//! `MetalLadderBlock.skipRendering` on its horizontal sides: a side is skipped beside a block
//! that is air or doesn't block motion. 26.3's `BlockState` has no `blocksMotion`; the side is
//! read through `BlockState.isSolid`, false for air.

/// Every face kept: bits down, up, north, south, west, east.
pub const ALL_FACES: u8 = 0b11_1111;

/// The faces a metal ladder keeps from whether its north, south, west and east neighbours are
/// solid, `None` where the neighbour can't be read (a column not loaded), which keeps the side.
pub fn kept_faces(solid: [Option<bool>; 4]) -> u8 {
    solid
        .iter()
        .enumerate()
        .filter(|(_, s)| **s == Some(false))
        .fold(ALL_FACES, |mask, (i, _)| mask & !(1 << (i + 2)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ladder_skips_its_sides_beside_what_is_not_solid() {
        assert_eq!(kept_faces([Some(true); 4]), ALL_FACES);
        assert_eq!(
            kept_faces([Some(false), Some(true), None, Some(true)]),
            0b11_1011
        );
        assert_eq!(kept_faces([Some(false); 4]), 0b00_0011);
        assert_eq!(kept_faces([None; 4]), ALL_FACES);
    }
}
