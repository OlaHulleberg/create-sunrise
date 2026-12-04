//! `MetalLadderBlock.skipRendering` on its horizontal sides: a side is skipped beside a block
//! that is air or doesn't block motion.

/// Every face kept: bits down, up, north, south, west, east.
pub const ALL_FACES: u8 = 0b11_1111;

/// The solid blocks 1.21.1's `blocksMotion` leaves out.
pub const NOT_BLOCKING_MOTION: [&str; 2] = ["minecraft:cobweb", "minecraft:bamboo_sapling"];

/// `BlockStateBase.blocksMotion` of 1.21.1: solid (`isSolid`, false for air) and not one of
/// [`NOT_BLOCKING_MOTION`] (`excepted`). 26.3's `BlockState` has no `blocksMotion`.
pub fn blocks_motion(solid: bool, excepted: bool) -> bool {
    solid && !excepted
}

/// The faces a metal ladder keeps from whether its north, south, west and east neighbours block
/// motion, `None` where the neighbour can't be read (a column not loaded), which keeps the side.
pub fn kept_faces(blocks: [Option<bool>; 4]) -> u8 {
    blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| **b == Some(false))
        .fold(ALL_FACES, |mask, (i, _)| mask & !(1 << (i + 2)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ladder_skips_its_sides_beside_what_does_not_block_motion() {
        assert_eq!(kept_faces([Some(true); 4]), ALL_FACES);
        assert_eq!(
            kept_faces([Some(false), Some(true), None, Some(true)]),
            0b11_1011
        );
        assert_eq!(kept_faces([Some(false); 4]), 0b00_0011);
        assert_eq!(kept_faces([None; 4]), ALL_FACES);
    }

    #[test]
    fn a_solid_block_left_out_does_not_block_motion() {
        assert!(blocks_motion(true, false));
        assert!(!blocks_motion(false, false));
        assert!(!blocks_motion(true, true));
    }
}
