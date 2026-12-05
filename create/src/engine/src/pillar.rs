//! `ConnectedPillarBlock`: a pillar's sides join a neighbouring pillar's only when the two
//! columns of the same pillar along their axis start and end level with each other
//! (`updateColumn`), which the glue publishes as the column's connection group.

use crate::Block;
use crate::kinetics::Axis;

/// The palettes' connected pillars (`PaletteBlockPattern.PILLAR`).
pub const PILLARS: [Block; 14] = [
    Block::AndesitePillar,
    Block::AsurinePillar,
    Block::CalcitePillar,
    Block::CrimsitePillar,
    Block::DeepslatePillar,
    Block::DioritePillar,
    Block::DripstonePillar,
    Block::GranitePillar,
    Block::LimestonePillar,
    Block::OchrumPillar,
    Block::ScorchiaPillar,
    Block::ScoriaPillar,
    Block::TuffPillar,
    Block::VeridiumPillar,
];

/// `updateColumn`'s scan, at most 1000 blocks each way.
const REACH: i32 = 1000;

pub fn is_pillar(b: Block) -> bool {
    PILLARS.contains(&b)
}

fn step(pos: [i32; 3], axis: Axis, by: i32) -> [i32; 3] {
    let mut p = pos;
    let a = axis as usize;
    p[a] = p[a].saturating_add(by);
    p
}

/// The column through the pillar at `pos` along `axis`: its first and last position on the
/// axis. `same` says whether a position holds the same pillar on the same axis (`canConnect`),
/// or None where the level isn't loaded, which ends the scan as `isLoaded` does.
pub fn column(pos: [i32; 3], axis: Axis, same: impl Fn([i32; 3]) -> Option<bool>) -> (i32, i32) {
    let a = axis as usize;
    let mut ends = [pos[a]; 2];
    for (k, dir) in [-1, 1].into_iter().enumerate() {
        for i in 1..REACH {
            let p = step(pos, axis, dir * i);
            if same(p) != Some(true) {
                break;
            }
            ends[k] = p[a];
        }
    }
    (ends[0], ends[1])
}

/// The connection group of every pillar of a column: two side by side join exactly when their
/// columns are of the same pillar and axis and start and end at the same place.
pub fn group(block: Block, axis: Axis, column: (i32, i32)) -> u64 {
    let start = u64::from(column.0 as u32);
    // A column is at most 2 * 1000 - 1 long.
    let length = u64::from(column.1.wrapping_sub(column.0) as u32 & 0xFFFF);
    let kind = PILLARS.iter().position(|b| *b == block).unwrap_or(0) as u64;
    (kind << 60) | ((axis as u64) << 58) | (length << 32) | start
}

/// The positions of a column.
pub fn positions(pos: [i32; 3], axis: Axis, column: (i32, i32)) -> impl Iterator<Item = [i32; 3]> {
    let a = axis as usize;
    (column.0..=column.1).map(move |v| {
        let mut p = pos;
        p[a] = v;
        p
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_column_runs_to_its_ends_and_stops_where_unloaded() {
        let same = |p: [i32; 3]| match p[1] {
            ..=-1 => None,
            0..=4 => Some(true),
            _ => Some(false),
        };
        assert_eq!(column([3, 2, 7], Axis::Y, same), (0, 4));
        assert_eq!(column([3, 0, 7], Axis::Y, |_| Some(false)), (0, 0));
        let cols: Vec<_> = positions([3, 2, 7], Axis::Y, (0, 4)).collect();
        assert_eq!(cols.first(), Some(&[3, 0, 7]));
        assert_eq!(cols.len(), 5);
    }

    #[test]
    fn only_columns_level_with_each_other_share_a_group() {
        let g = |b, axis, c| group(b, axis, c);
        assert_eq!(
            g(Block::TuffPillar, Axis::Y, (0, 4)),
            g(Block::TuffPillar, Axis::Y, (0, 4))
        );
        assert_ne!(
            g(Block::TuffPillar, Axis::Y, (0, 4)),
            g(Block::TuffPillar, Axis::Y, (0, 5))
        );
        assert_ne!(
            g(Block::TuffPillar, Axis::Y, (-1, 4)),
            g(Block::TuffPillar, Axis::Y, (0, 4))
        );
        assert_ne!(
            g(Block::TuffPillar, Axis::Y, (0, 4)),
            g(Block::TuffPillar, Axis::X, (0, 4))
        );
        assert_ne!(
            g(Block::TuffPillar, Axis::Y, (0, 4)),
            g(Block::OchrumPillar, Axis::Y, (0, 4))
        );
        assert_ne!(
            g(Block::TuffPillar, Axis::Z, (-64, 319)),
            g(Block::TuffPillar, Axis::Z, (-64, 320))
        );
    }
}
