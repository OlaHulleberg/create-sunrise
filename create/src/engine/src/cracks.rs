//! Create's `MultiPosDestructionHandler.getExtraPositions`: the other parts of a multiblock a
//! crack on one of its parts is drawn on too, at the same stage (`LevelRendererMixin`).

use crate::Block;
use crate::belt;
use crate::kinetics::Dir;
use crate::parts::StateInfo;
use crate::waterwheel;

/// `BeltBlock.RenderProperties.getExtraPositions`: `BeltBlock.getBeltChain` from the belt's
/// controller, which `BeltBlock.initBelt` finds by walking back along the chain.
pub fn belt_chain(
    pos: [i32; 3],
    segment_at: &impl Fn([i32; 3]) -> Option<belt::Segment>,
) -> Vec<[i32; 3]> {
    belt::controller_of(pos, segment_at).map_or_else(Vec::new, |c| belt::chain(c, segment_at))
}

/// `WaterWheelStructuralBlock.RenderProperties.getExtraPositions`: the wheel the frame cell at
/// `pos` facing `facing` holds (`stillValid`, then `getMaster`); `None` when the cell holds none.
pub fn frame_wheel(
    pos: [i32; 3],
    facing: Dir,
    info_at: &impl Fn([i32; 3]) -> Option<(Block, StateInfo)>,
) -> Option<[i32; 3]> {
    waterwheel::frame_holds(pos, facing, false, info_at)
        .then(|| waterwheel::master(pos, facing, info_at))
        .flatten()
        .map(|(at, _, _)| at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::belt::{Part, Segment, Slope};
    use crate::kinetics::Axis;
    use std::collections::HashMap;

    /// A belt chain of `len` segments from (0, 0, 0) east, as a level's belt blocks read.
    fn chain(len: i32) -> impl Fn([i32; 3]) -> Option<Segment> {
        move |p| {
            if p[1] != 0 || p[2] != 0 || !(0..len).contains(&p[0]) {
                return None;
            }
            let part = match p[0] {
                0 => Part::Start,
                n if n == len - 1 => Part::End,
                _ => Part::Middle,
            };
            Some(Segment {
                facing: Dir::East,
                slope: Slope::Horizontal,
                part,
            })
        }
    }

    fn row(from: i32, to: i32) -> Vec<[i32; 3]> {
        (from..=to).map(|x| [x, 0, 0]).collect()
    }

    fn frame(facing: Dir) -> (Block, StateInfo) {
        (
            Block::WaterWheelStructure,
            StateInfo {
                facing: Some(facing),
                ..StateInfo::default()
            },
        )
    }

    fn large(axis: Axis) -> (Block, StateInfo) {
        (
            Block::LargeWaterWheel,
            StateInfo {
                axis: Some(axis),
                ..StateInfo::default()
            },
        )
    }

    #[test]
    fn a_belt_cracks_its_whole_chain_far_beyond_eight_blocks() {
        let belts = chain(20);
        assert_eq!(belt_chain([3, 0, 0], &belts), row(0, 19));
        assert_eq!(belt_chain([19, 0, 0], &belts), row(0, 19));
        assert!(belt_chain([50, 0, 0], &belts).is_empty());
    }

    #[test]
    fn the_longest_belt_fits_the_extra_positions_a_crack_keeps() {
        let longest = crate::belt_connector::MAX_LENGTH;
        let parts = belt_chain([0, 0, 0], &chain(longest));
        assert_eq!(parts.len(), longest as usize);
        // `break_progress_positions` keeps 64 extras besides the mined part.
        assert!(parts.len() <= 65);
    }

    #[test]
    fn a_frame_cell_cracks_the_wheel_it_holds() {
        // The wheel turns on Z at (1, 1, 0); a side cell beside it and a corner cell hang on it.
        let cells: HashMap<[i32; 3], (Block, StateInfo)> = [
            ([0, 0, 0], frame(Dir::East)),
            ([1, 0, 0], frame(Dir::Up)),
            ([1, 1, 0], large(Axis::Z)),
        ]
        .into_iter()
        .collect();
        let at = |p: [i32; 3]| cells.get(&p).copied();
        assert_eq!(frame_wheel([1, 0, 0], Dir::Up, &at), Some([1, 1, 0]));
        assert_eq!(frame_wheel([0, 0, 0], Dir::East, &at), Some([1, 1, 0]));
        // A wheel turning along the cell's facing is not held, nor is air or a third cell.
        let wrong: HashMap<_, _> = [([0, 0, 0], frame(Dir::East)), ([1, 0, 0], large(Axis::X))]
            .into_iter()
            .collect();
        assert_eq!(
            frame_wheel([0, 0, 0], Dir::East, &|p| wrong.get(&p).copied()),
            None
        );
        let too_far: HashMap<_, _> = [
            ([0, 0, 0], frame(Dir::East)),
            ([1, 0, 0], frame(Dir::East)),
            ([2, 0, 0], frame(Dir::East)),
            ([3, 0, 0], large(Axis::Z)),
        ]
        .into_iter()
        .collect();
        assert_eq!(
            frame_wheel([0, 0, 0], Dir::East, &|p| too_far.get(&p).copied()),
            None
        );
        assert_eq!(frame_wheel([5, 0, 0], Dir::East, &at), None);
    }
}
