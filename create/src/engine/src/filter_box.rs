//! Where Create's filter slots show their item (`FilteringRenderer`, each block's
//! `ValueBoxTransform`) on the blocks whose slots the detectors, actors, crates and the track
//! observer define.

use crate::Block;
use crate::decor::{CRATE_SLOT, horizontal_angle};
use crate::kinetics::{Axis, Dir};
use crate::parts::StateInfo;

/// A slot's pose in its block: where it is, its turns about y, x and then z (degrees), and its
/// scale (`ValueBoxTransform.getScale`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub at: [f32; 3],
    pub turn: [f32; 3],
    pub scale: f32,
}

/// How far contraption controls' item sits below the button's top, along `button_axis`
/// (`ContraptionControlsRenderer`: the filter is drawn .07 in, the button at its place).
pub const CONTROLS_INSET: f32 = -0.07;

/// Whether `block` shows its filter in the slots [`poses`] gives.
pub fn shows(block: Block) -> bool {
    matches!(
        block,
        Block::ContentObserver
            | Block::StockpileSwitch
            | Block::MechanicalRoller
            | Block::ContraptionControls
            | Block::TrackObserver
            | Block::CreativeCrate
    )
}

/// `ContraptionControlsRenderer`'s `buttonMovementAxis` for controls facing `facing`: up and
/// toward their back.
pub fn button_axis(facing: Dir) -> [f32; 3] {
    let (s, c) = horizontal_angle(facing.opposite()).to_radians().sin_cos();
    [-0.325 * s, 1.0, -0.325 * c]
}

/// Every slot of `block` in state `s` that shows its filter.
pub fn poses(block: Block, s: &StateInfo) -> impl Iterator<Item = Pose> {
    let on_top = |at: [f64; 3], y: f32| Pose {
        at: at.map(|v| v as f32),
        turn: [y, 90.0, 0.0],
        scale: 0.5,
    };
    let mut out = [None; 6];
    match (block, s.facing) {
        (Block::CreativeCrate, _) => out[0] = Some(on_top(CRATE_SLOT, 0.0)),
        (Block::TrackObserver, _) => out[0] = Some(on_top([0.5, 15.5 / 16.0, 0.5], 0.0)),
        (Block::MechanicalRoller, Some(f)) => {
            let (at, _) = crate::actors::roller_slot(f, true);
            out[0] = Some(on_top(at, horizontal_angle(f) + 180.0));
        }
        (Block::ContraptionControls, Some(f)) => {
            let (at, _) = crate::actors::controls_slot(f);
            out[0] = Some(Pose {
                at: at.map(|v| v as f32),
                turn: [horizontal_angle(f) + 180.0, 67.5, 0.0],
                scale: 0.508,
            });
        }
        (Block::ContentObserver | Block::StockpileSwitch, Some(f)) => {
            let Some(target) = s.target else {
                return out.into_iter().flatten();
            };
            let at_bottom = block == Block::StockpileSwitch;
            for (side, pose) in Dir::ALL.into_iter().zip(&mut out) {
                if crate::observe::filter_side(target, f, side, at_bottom) {
                    *pose = Some(detector_slot(f, side));
                }
            }
        }
        _ => {}
    }
    out.into_iter().flatten()
}

/// `FilteredDetectorFilterSlot.rotate`: `ValueBoxTransform.Sided`'s turn, and on top turned
/// back from the detector's facing.
fn detector_slot(facing: Dir, side: Dir) -> Pose {
    let x = match side {
        Dir::Up => 90.0,
        Dir::Down => 270.0,
        _ => 0.0,
    };
    let z = if side == Dir::Up && facing.axis() != Axis::Y {
        180.0 - horizontal_angle(facing)
    } else {
        0.0
    };
    Pose {
        at: crate::observe::filter_slot(side).map(|v| v as f32),
        turn: [horizontal_angle(side) + 180.0, x, z],
        scale: 0.5,
    }
}

/// `ValueBoxRenderer.renderItemIntoValueBox`: the scale of an item in a box (`solid`: a block
/// item, `isGui3d`), then how far back it goes, with `customZOffset`'s nudge for thin blocks.
pub fn item_pose(id: &str, solid: bool) -> (f32, f32) {
    let scale = if solid { 1.0 } else { 0.5 } + 1.0 / 64.0;
    let thin = matches!(
        id,
        "create:shaft" | "create:cogwheel" | "create:large_cogwheel" | "minecraft:end_rod"
    ) || id.ends_with("_fence")
        || id.ends_with("_button");
    let back = if solid { 0.0 } else { -0.15 } + if thin { -0.1 } else { 0.0 };
    (scale, back)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::steam::Face;

    fn detector(target: Face, facing: Dir) -> StateInfo {
        StateInfo {
            facing: Some(facing),
            target: Some(target),
            ..StateInfo::default()
        }
    }

    #[test]
    fn six_blocks_show_their_filter_whichever_way_they_face() {
        for b in [
            Block::ContentObserver,
            Block::StockpileSwitch,
            Block::MechanicalRoller,
            Block::ContraptionControls,
            Block::TrackObserver,
            Block::CreativeCrate,
        ] {
            assert!(shows(b));
            for f in [Dir::North, Dir::South, Dir::West, Dir::East] {
                assert!(
                    poses(b, &detector(Face::Wall, f)).count() > 0,
                    "{b:?} {f:?}"
                );
            }
        }
        assert!(!shows(Block::Shaft));
        assert_eq!(poses(Block::Shaft, &StateInfo::default()).count(), 0);
    }

    #[test]
    fn a_wall_detector_shows_its_filter_behind_and_on_top_read_from_behind() {
        let east = detector(Face::Wall, Dir::East);
        let observer: Vec<Pose> = poses(Block::ContentObserver, &east).collect();
        assert_eq!(observer.len(), 2);
        let top = observer.iter().find(|p| p.turn[1] == 90.0).unwrap();
        assert_eq!(top.at, [0.5, 15.5 / 16.0, 0.5]);
        assert_eq!(top.turn, [180.0, 90.0, 450.0]);
        // The threshold switch has one at its bottom too.
        assert_eq!(poses(Block::StockpileSwitch, &east).count(), 3);
    }

    #[test]
    fn the_button_moves_up_and_to_the_back() {
        let [x, y, z] = button_axis(Dir::South);
        assert_eq!(y, 1.0);
        assert!(x.abs() < 1e-6 && (z - 0.325).abs() < 1e-6, "{x} {z}");
    }

    #[test]
    fn flat_items_are_half_a_block_item_and_thin_blocks_sit_deeper() {
        assert_eq!(item_pose("minecraft:stone", true), (65.0 / 64.0, 0.0));
        assert_eq!(item_pose("minecraft:diamond", false), (33.0 / 64.0, -0.15));
        assert_eq!(item_pose("create:shaft", true).1, -0.1);
        assert_eq!(item_pose("minecraft:oak_fence_gate", true).1, 0.0);
        assert_eq!(item_pose("minecraft:oak_fence", true).1, -0.1);
    }
}
