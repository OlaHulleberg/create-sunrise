//! The blocks of a logistics network as its players see them: with an item tuned to it in hand,
//! the client outlines every link, ticker and requester of the network near the player and the
//! gauge panels on it (`LogisticallyLinkedClientHandler`).

use crate::outline::{Corners, inflated};
use crate::pos::closer_than;
use crate::stock::Network;

/// `tickPanel`'s reach, and what `canInteractWithBlock` adds to the player's own.
const REACH: i32 = 64;
/// The outlines' width.
pub const LINE: f64 = 1.0 / 32.0;

/// The network clients are told a link or requester is on (`keepAlive`): none for a link a
/// signal of 15 turns off.
pub fn listed(network: Option<Network>, power: i32) -> Option<Network> {
    network.filter(|_| power != 15)
}

/// The outlines' colour at client tick `ticks`.
pub fn color(ticks: u64) -> u32 {
    if ticks % 16 < 8 { 0x70_8DAD } else { 0x90_ADCD }
}

/// `Player.canInteractWithBlock(pos, 64)`: from `eye`, for a player who reaches `range` blocks.
pub fn near(eye: [f64; 3], range: f64, pos: [i32; 3]) -> bool {
    let d2: f64 = (0..3)
        .map(|i| {
            let low = f64::from(pos[i]);
            (low - eye[i]).max(eye[i] - (low + 1.0)).max(0.0).powi(2)
        })
        .sum();
    d2 < (range + f64::from(REACH)).powi(2)
}

/// Whether the gauge at `pos` is near enough to the player's block for its panels.
pub fn panel_near(player: [i32; 3], pos: [i32; 3]) -> bool {
    closer_than(player, pos, REACH)
}

/// The outline of one box of a block's shape at `pos`.
pub fn block_box([x0, y0, z0, x1, y1, z1]: [f64; 6], pos: [i32; 3]) -> Corners {
    let at = |v: [f64; 3]| std::array::from_fn(|i| f64::from(pos[i]) + v[i]);
    inflated((at([x0, y0, z0]), at([x1, y1, z1])), -1.0 / 128.0)
}

/// The outline of a gauge panel's box (`FactoryPanelConnectionHandler.getBB`).
pub fn panel_box(bb: Corners) -> Corners {
    inflated(bb, -1.5 / 128.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_a_full_signal_turns_off_is_not_listed() {
        assert_eq!(listed(Some(7), 0), Some(7));
        assert_eq!(listed(Some(7), 14), Some(7));
        assert_eq!(listed(Some(7), 15), None);
        assert_eq!(listed(None, 0), None);
    }

    #[test]
    fn the_colour_changes_every_eight_ticks() {
        assert_eq!([0, 7, 8, 15, 16].map(color), {
            let (a, b) = (0x70_8DAD, 0x90_ADCD);
            [a, a, b, b, a]
        });
    }

    #[test]
    fn links_are_outlined_within_reach_and_64_blocks() {
        let eye = [0.5, 1.5, 0.5];
        assert!(near(eye, 4.5, [0, 1, 0]));
        // The nearest side of the block counts: 68.5 blocks from the eye, then just within.
        assert!(!near(eye, 4.5, [69, 1, 0]));
        assert!(near(eye, 4.5, [68, 1, 0]));
        assert!(near(eye, 4.5, [-68, 1, 0]));
        assert!(!near(eye, 4.5, [-69, 1, 0]));
        assert!(panel_near([0, 0, 0], [63, 0, 0]));
        assert!(!panel_near([0, 0, 0], [64, 0, 0]));
    }

    #[test]
    fn the_boxes_lie_just_inside_the_block() {
        let (min, max) = block_box([0.0, 0.0, 0.0, 1.0, 0.5, 1.0], [10, 0, 0]);
        assert_eq!(min, [10.0 + 1.0 / 128.0, 1.0 / 128.0, 1.0 / 128.0]);
        assert_eq!(
            max,
            [11.0 - 1.0 / 128.0, 0.5 - 1.0 / 128.0, 1.0 - 1.0 / 128.0]
        );
        // A panel's box is flat before.
        let (min, max) = panel_box(([0.0, 0.5, 0.0], [0.5, 0.5, 0.5]));
        assert!(max[1] > min[1]);
    }
}
