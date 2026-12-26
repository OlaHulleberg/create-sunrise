//! Create's placement helpers (Catnip's `IPlacementHelper`) that set another block beside, above
//! or in line with the one clicked, as one table: the ghost and the click both read it. Shafts,
//! cogs, sails, girders, ladders, cloths, display boards and copycats have rules of their own.

use crate::Block;
use crate::kinetics::{Axis, Dir};
use crate::parts::StateInfo;
use crate::place::{clockwise, ordered_by_distance, pole_helper};
use crate::steam;

type Pos = [i32; 3];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Goes {
    /// `PoleHelper`: past the blocks in line with the one clicked.
    Line,
    /// `orderedByDistanceExceptAxis` of its facing: the free side nearest the click.
    Beside,
    /// On top of a speed controller.
    Above,
    /// Two ahead of a steam engine.
    EngineShaft,
}

/// One block's helper.
#[derive(Debug)]
pub struct Helper {
    /// The block clicked (`getStatePredicate`).
    pub on: Block,
    /// The block of the item held (`getItemPredicate`), which the ghost shows.
    pub item: Block,
    /// What the server puts down.
    pub places: Block,
    goes: Goes,
    /// The properties taken from the block clicked.
    pub copies: &'static [&'static str],
    /// The click is taken even where nothing fits.
    pub keeps_click: bool,
}

const fn alike(block: Block, goes: Goes, copies: &'static [&'static str]) -> Helper {
    Helper {
        on: block,
        item: block,
        places: block,
        goes,
        copies,
        keeps_click: false,
    }
}

pub static HELPERS: [Helper; 8] = [
    alike(Block::PistonExtensionPole, Goes::Line, &["facing"]),
    alike(Block::GantryShaft, Goes::Line, &["facing", "powered"]),
    Helper {
        keeps_click: true,
        ..alike(Block::MechanicalRoller, Goes::Line, &["facing"])
    },
    Helper {
        keeps_click: true,
        ..alike(Block::MechanicalDrill, Goes::Beside, &["facing"])
    },
    alike(
        Block::MechanicalSaw,
        Goes::Beside,
        &["facing", "axis_along_first", "flipped"],
    ),
    alike(
        Block::Deployer,
        Goes::Beside,
        &["facing", "axis_along_first"],
    ),
    Helper {
        on: Block::RotationSpeedController,
        item: Block::LargeCogwheel,
        places: Block::LargeCogwheel,
        goes: Goes::Above,
        copies: &[],
        keeps_click: false,
    },
    Helper {
        on: Block::SteamEngine,
        item: Block::Shaft,
        places: Block::PoweredShaft,
        goes: Goes::EngineShaft,
        copies: &[],
        keeps_click: false,
    },
];

/// The helper of `item`'s block on the block `on`.
pub fn helper(on: Block, item: Block) -> Option<&'static Helper> {
    HELPERS.iter().find(|h| h.on == on && h.item == item)
}

/// A click on a block with a helper.
#[derive(Clone, Copy, Debug)]
pub struct Clicked<'a> {
    pub pos: Pos,
    pub info: &'a StateInfo,
    /// The point clicked, from the block's centre.
    pub hit: [f64; 3],
    /// How far a line is followed.
    pub range: usize,
    /// `Direction.orderedByNearest` of the player.
    pub nearest: [Dir; 6],
}

fn step(p: Pos, d: Dir, n: i32) -> Pos {
    let o = d.offset();
    std::array::from_fn(|i| p[i] + o[i] * n)
}

/// `axisFunction` of the blocks set in a line.
fn line_axis(block: Block, info: &StateInfo) -> Option<Axis> {
    let facing = info.facing?;
    Some(if block == Block::MechanicalRoller {
        clockwise(facing).axis()
    } else {
        facing.axis()
    })
}

impl Helper {
    /// `getOffset`: where the block goes, and the axis it takes there if it has one. `alike(p)` is
    /// the state of a block of the kind clicked at `p`, `free(p)` whether `p` can be replaced and
    /// `cog_fits(p, axis)` `isValidCogwheelPosition` of a large cog. None: `PlacementOffset.fail`.
    pub fn offset(
        &self,
        c: Clicked<'_>,
        alike: impl Fn(Pos) -> Option<StateInfo>,
        free: impl Fn(Pos) -> bool,
        cog_fits: impl Fn(Pos, Axis) -> bool,
    ) -> Option<(Pos, Option<Axis>)> {
        match self.goes {
            Goes::Line => {
                let axis = line_axis(self.on, c.info)?;
                let pole = |p| alike(p).and_then(|i| line_axis(self.on, &i)) == Some(axis);
                pole_helper(c.pos, axis, c.hit, c.range, pole, free).map(|at| (at, None))
            }
            Goes::Beside => {
                let across = c.info.facing?.axis();
                ordered_by_distance(c.hit, |d| d.axis() != across)
                    .into_iter()
                    .map(|d| step(c.pos, d, 1))
                    .find(|p| free(*p))
                    .map(|at| (at, None))
            }
            Goes::Above => {
                let at = step(c.pos, Dir::Up, 1);
                let axis = if c.info.axis? == Axis::X {
                    Axis::Z
                } else {
                    Axis::X
                };
                (free(at) && cog_fits(at, axis)).then_some((at, Some(axis)))
            }
            Goes::EngineShaft => {
                let ahead = steam::connected_direction(c.info.face?, c.info.facing?);
                let at = steam::shaft_pos(c.pos, ahead);
                let axis = c
                    .nearest
                    .into_iter()
                    .map(Dir::axis)
                    .find(|a| steam::is_shaft_valid(ahead, *a))?;
                free(at).then_some((at, Some(axis)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::place::PLACEMENT_ASSIST_RANGE;
    use std::collections::HashMap;

    const AT: Pos = [0, 0, 0];

    struct Scene {
        alike: HashMap<Pos, StateInfo>,
        solid: Vec<Pos>,
        range: usize,
        cog_fits: bool,
    }

    impl Default for Scene {
        fn default() -> Self {
            Scene {
                alike: HashMap::new(),
                solid: Vec::new(),
                range: PLACEMENT_ASSIST_RANGE,
                cog_fits: true,
            }
        }
    }

    impl Scene {
        fn offset(
            &self,
            block: Block,
            info: StateInfo,
            hit: [f64; 3],
        ) -> Option<(Pos, Option<Axis>)> {
            let helper = HELPERS.iter().find(|h| h.on == block).unwrap();
            let clicked = Clicked {
                pos: AT,
                info: &info,
                hit,
                range: self.range,
                nearest: [
                    Dir::North,
                    Dir::East,
                    Dir::Up,
                    Dir::Down,
                    Dir::West,
                    Dir::South,
                ],
            };
            helper.offset(
                clicked,
                |p| self.alike.get(&p).copied(),
                |p| !self.solid.contains(&p) && !self.alike.contains_key(&p),
                |_, _| self.cog_fits,
            )
        }

        fn row(info: StateInfo, cells: impl IntoIterator<Item = Pos>) -> Self {
            Scene {
                alike: cells.into_iter().map(|p| (p, info)).collect(),
                ..Scene::default()
            }
        }
    }

    fn facing(d: Dir) -> StateInfo {
        StateInfo {
            facing: Some(d),
            ..StateInfo::default()
        }
    }

    const EAST_SIDE: [f64; 3] = [0.45, 0.0, 0.1];

    #[test]
    fn poles_and_gantry_shafts_go_past_the_end_of_their_line() {
        for block in [Block::PistonExtensionPole, Block::GantryShaft] {
            let info = facing(Dir::West);
            let row = Scene::row(info, (1..4).map(|x| [x, 0, 0]));
            assert_eq!(row.offset(block, info, EAST_SIDE), Some(([4, 0, 0], None)));
            let west = [-0.45, 0.0, 0.1];
            assert_eq!(row.offset(block, info, west), Some(([-1, 0, 0], None)));
            // One across the line ends it, and no other side is tried.
            let mut crossed = Scene::row(info, [[1, 0, 0]]);
            crossed.alike.insert([2, 0, 0], facing(Dir::Up));
            crossed.solid.push([-1, 0, 0]);
            assert_eq!(crossed.offset(block, info, EAST_SIDE), None);
        }
    }

    #[test]
    fn a_line_is_followed_as_far_as_the_range() {
        let info = facing(Dir::East);
        let mut row = Scene::row(info, (1..=12).map(|x| [x, 0, 0]));
        row.solid.push([-1, 0, 0]);
        let block = Block::PistonExtensionPole;
        assert_eq!(row.offset(block, info, EAST_SIDE), None);
        row.range += 4;
        assert_eq!(row.offset(block, info, EAST_SIDE), Some(([13, 0, 0], None)));
    }

    #[test]
    fn a_roller_goes_beside_the_way_it_faces() {
        let info = facing(Dir::South);
        let row = Scene::row(info, [[1, 0, 0]]);
        let block = Block::MechanicalRoller;
        assert_eq!(row.offset(block, info, EAST_SIDE), Some(([2, 0, 0], None)));
        assert_eq!(
            row.offset(block, info, [0.0, 0.0, 0.5]),
            Some(([-1, 0, 0], None))
        );
    }

    #[test]
    fn drills_saws_and_deployers_go_on_the_nearest_free_side() {
        for block in [
            Block::MechanicalDrill,
            Block::MechanicalSaw,
            Block::Deployer,
        ] {
            let mut scene = Scene::default();
            let info = facing(Dir::South);
            let hit = [0.45, 0.3, 0.25];
            for want in [[1, 0, 0], [0, 1, 0], [0, -1, 0], [-1, 0, 0]] {
                assert_eq!(scene.offset(block, info, hit), Some((want, None)));
                scene.solid.push(want);
            }
            assert_eq!(scene.offset(block, info, hit), None);
        }
    }

    #[test]
    fn a_large_cog_goes_on_a_speed_controller() {
        let on = |axis| StateInfo {
            axis: Some(axis),
            ..StateInfo::default()
        };
        let block = Block::RotationSpeedController;
        let mut scene = Scene::default();
        for (axis, cog) in [(Axis::X, Axis::Z), (Axis::Z, Axis::X)] {
            assert_eq!(
                scene.offset(block, on(axis), EAST_SIDE),
                Some(([0, 1, 0], Some(cog)))
            );
        }
        scene.cog_fits = false;
        assert_eq!(scene.offset(block, on(Axis::X), EAST_SIDE), None);
        scene.cog_fits = true;
        scene.solid.push([0, 1, 0]);
        assert_eq!(scene.offset(block, on(Axis::X), EAST_SIDE), None);
    }

    #[test]
    fn a_shaft_goes_two_ahead_of_a_steam_engine_across_it() {
        let engine = |face, facing| StateInfo {
            face: Some(face),
            facing: Some(facing),
            ..StateInfo::default()
        };
        let block = Block::SteamEngine;
        let mut scene = Scene::default();
        for (face, facing, at, axis) in [
            (steam::Face::Wall, Dir::South, [0, 0, 2], Axis::X),
            (steam::Face::Wall, Dir::East, [2, 0, 0], Axis::Z),
            (steam::Face::Floor, Dir::South, [0, 2, 0], Axis::Z),
            (steam::Face::Ceiling, Dir::South, [0, -2, 0], Axis::Z),
        ] {
            assert_eq!(
                scene.offset(block, engine(face, facing), EAST_SIDE),
                Some((at, Some(axis)))
            );
        }
        scene.solid.push([0, 0, 2]);
        let blocked = engine(steam::Face::Wall, Dir::South);
        assert_eq!(scene.offset(block, blocked, EAST_SIDE), None);
    }
}
