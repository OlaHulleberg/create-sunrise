//! Where Create's filter slots show their item (`FilteringRenderer`, each block's
//! `ValueBoxTransform`) on the blocks whose slots the detectors, actors, crates and the track
//! observer define.

use crate::Block;
use crate::decor::{CRATE_SLOT, horizontal_angle};
use crate::funnel::BeltShape;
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
    let sided = matches!(block, Block::ContentObserver | Block::StockpileSwitch);
    let shown = match (shows(block), sided) {
        (false, _) => &[][..],
        (true, true) => &Dir::ALL[..],
        (true, false) => &[Dir::Up][..],
    };
    shown
        .iter()
        .filter_map(move |side| on_side(block, s, *side))
}

/// The slot of `block` in state `s` a player looking at its `side` sees
/// (`ValueBoxTransform.shouldRender`, `transform`); None where it has none. The basin's, saw's
/// and deployer's are the glue's.
pub fn on_side(block: Block, s: &StateInfo, side: Dir) -> Option<Pose> {
    let pose = |at: [f64; 3], y: f32, x: f32| Pose {
        at: at.map(|v| v as f32),
        turn: [y, x, 0.0],
        scale: 0.5,
    };
    match block {
        Block::CreativeCrate => Some(pose(CRATE_SLOT, 0.0, 90.0)),
        Block::TrackObserver => Some(pose([0.5, 15.5 / 16.0, 0.5], 0.0, 90.0)),
        Block::MechanicalRoller => {
            let f = s.facing?;
            let (at, _) = crate::actors::roller_slot(f, true);
            Some(pose(at, horizontal_angle(f) + 180.0, 90.0))
        }
        Block::ContraptionControls => {
            let f = s.facing?;
            let (at, _) = crate::actors::controls_slot(f);
            Some(Pose {
                scale: 0.508,
                ..pose(at, horizontal_angle(f) + 180.0, 67.5)
            })
        }
        Block::ContentObserver | Block::StockpileSwitch => {
            let (f, target) = (s.facing?, s.target?);
            crate::observe::filter_side(target, f, side, block == Block::StockpileSwitch)
                .then(|| detector_slot(f, side))
        }
        Block::BrassFunnel | Block::BrassBeltFunnel => {
            let f = s.facing?;
            let at = crate::funnel::filter_slot(f, s.belt_funnel, side)?;
            if s.belt_funnel == Some(BeltShape::Extended) {
                return Some(pose(at, horizontal_angle(f), 90.0));
            }
            let tilted = f.axis() != Axis::Y && s.belt_funnel != Some(BeltShape::Retracted);
            let tilt = if tilted { -22.5 } else { 0.0 };
            Some(pose(at, horizontal_angle(side) + 180.0, tilt))
        }
        Block::SmartChute => {
            let at = crate::chute::filter_slot(side)?;
            Some(pose(at, horizontal_angle(side) + 180.0, 0.0))
        }
        Block::BrassTunnel => {
            let at = crate::tunnel::filter_slot(s.axis?, s.tunnel?, side)?;
            Some(pose(at, horizontal_angle(side) + 180.0, 0.0))
        }
        Block::SmartFluidPipe => {
            let (at, y, x) = crate::fluids::smart_pipe_filter_slot(s.face?, s.facing?);
            Some(Pose {
                scale: crate::fluids::SMART_PIPE_SLOT_SCALE,
                ..pose(at, y, x)
            })
        }
        Block::ItemHatch => {
            let f = s.facing?;
            let at = crate::board::sided_offset([0.5, 5.15 / 16.0, 9.5 / 16.0], f);
            Some(Pose {
                scale: 0.5 * 0.965,
                ..pose(at, horizontal_angle(f), -45.0)
            })
        }
        _ => None,
    }
}

/// `FilteringBehaviour.getLabel` of `block`'s slot: its key under `create.` and its English.
pub fn label(block: Block) -> (&'static str, &'static str) {
    match block {
        Block::Basin | Block::MechanicalSaw => ("logistics.recipe_filter", "Recipe Filter"),
        Block::SmartFluidPipe => ("logistics.fluid_filter", "Fluid Filter"),
        Block::ContraptionControls => ("contraptions.contoller.target", "Targeted Component"),
        Block::MechanicalRoller => (
            "contraptions.mechanical_roller.pave_material",
            "Paving Material",
        ),
        Block::CreativeCrate => ("logistics.creative_crate.supply", "Infinite Supply"),
        Block::TrackObserver => ("logistics.train_observer.cargo_filter", "Cargo Filter"),
        _ => ("logistics.filter", "Filter"),
    }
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

    /// Each slot is where a click on it is taken.
    #[test]
    fn a_slot_looked_at_is_where_its_click_lands() {
        use crate::steam::Face as F;
        for f in [Dir::North, Dir::South, Dir::West, Dir::East] {
            let s = detector(F::Wall, f);
            let at = |b, s: &StateInfo, side| {
                let p = on_side(b, s, side).unwrap();
                (p.at.map(f64::from), p.turn)
            };
            let (hatch, turn) = at(Block::ItemHatch, &s, Dir::Up);
            let hit = [hatch[0], hatch[1] - 0.125, hatch[2]];
            assert!(crate::decor::hatch_filter_hit(f, hit));
            assert_eq!(turn, [horizontal_angle(f), -45.0, 0.0]);
            for face in [F::Floor, F::Wall, F::Ceiling] {
                let pipe = StateInfo {
                    face: Some(face),
                    ..s
                };
                let (slot, _) = at(Block::SmartFluidPipe, &pipe, Dir::Up);
                assert!(crate::fluids::smart_pipe_filter_hit(face, f, slot));
            }
            // A funnel's own side only, tipped back; reaching over a belt it lies on top.
            assert_eq!(at(Block::BrassFunnel, &s, f).1[1], -22.5);
            assert!(on_side(Block::BrassFunnel, &s, f.opposite()).is_none());
            let over = StateInfo {
                belt_funnel: Some(BeltShape::Extended),
                ..s
            };
            let (_, turn) = at(Block::BrassBeltFunnel, &over, Dir::Up);
            assert_eq!(turn, [horizontal_angle(f), 90.0, 0.0]);
        }
        assert!(on_side(Block::Shaft, &detector(F::Wall, Dir::East), Dir::Up).is_none());
        assert_eq!(label(Block::SmartFluidPipe).1, "Fluid Filter");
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
