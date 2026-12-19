//! Create's mechanical piston (`MechanicalPistonBlockEntity`, `LinearActuatorBlockEntity`,
//! `PistonContraption`): its poles behind it set how far it reaches; turning, it takes its head,
//! poles and the structure in front off the world and slides them `speed / 512` blocks a tick,
//! then puts them back where they stop.

use crate::contraption::{Found, Reach, Refused, search, search_loaded};
use crate::kinetics::{Axis, Dir};
use std::collections::HashSet;

/// `maxAllowedPistonPoles` (`kinetics.maxPistonPoles`).
pub const MAX_POLES: i32 = 64;

/// A block as the piston's pole search reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PoleCell {
    /// A piston extension pole along an axis.
    Pole(Axis),
    /// An addon encased piston extension pole (`create::api::blocks::register_encased_pole`):
    /// `empty == false` holds a pole along `axis`; `empty == true` is an open sleeve that can
    /// receive a returning pole along `axis`.
    EncasedPole {
        axis: Axis,
        empty: bool,
    },
    /// A piston head facing a direction.
    Head(Dir),
    Other,
}

impl PoleCell {
    /// Whether this cell carries a piston extension pole behind a piston along `axis`: either a
    /// stock pole or an occupied, aligned encased pole.
    pub fn is_pole(self, axis: Axis) -> bool {
        matches!(
            self,
            Self::Pole(a) | Self::EncasedPole { axis: a, empty: false } if a == axis
        )
    }

    /// Whether this cell is an empty encased sleeve aligned with `axis`.
    pub fn is_empty_sleeve(self, axis: Axis) -> bool {
        matches!(self, Self::EncasedPole { axis: a, empty: true } if a == axis)
    }
}

/// What a piston takes when it starts: its head and poles (`poles`, offsets from the anchor),
/// how far it can go and where it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Collected {
    /// `anchor`: the block in front of the head, from which the structure is searched.
    pub anchor: [i32; 3],
    /// The poles and head, offset from the anchor, and whether each is the head.
    pub poles: Vec<([i32; 3], bool)>,
    /// `extensionLength`, `initialExtensionProgress`.
    pub range: i32,
    pub progress: i32,
}

fn add(a: [i32; 3], d: Dir, n: i32) -> [i32; 3] {
    let o = d.offset();
    [a[0] + o[0] * n, a[1] + o[1] * n, a[2] + o[2] * n]
}

/// `PistonContraption.collectExtensions` for the piston at `pos` facing `facing`, `extended` when
/// its state is `EXTENDED`. `Err(NoPistonPoles)` without poles (`noPistonPoles`) and
/// `Err(TooManyPistonPoles)` with too many.
pub fn collect(
    pos: [i32; 3],
    facing: Dir,
    extended: bool,
    cell: impl Fn([i32; 3]) -> PoleCell,
) -> Result<Collected, Refused> {
    let mut poles: Vec<([i32; 3], bool)> = Vec::new();
    let mut front = 0;
    if extended {
        let mut at = pos;
        loop {
            let next = add(at, facing, 1);
            match cell(next) {
                // An occupied encased pole aligned with the piston's axis joins the line in
                // front too, so an extended piston whose pole was cased retracts whole.
                PoleCell::Pole(a)
                | PoleCell::EncasedPole {
                    axis: a,
                    empty: false,
                } if a == facing.axis() => {
                    at = next;
                    poles.push((at, false));
                    front += 1;
                }
                PoleCell::Head(f) if f == facing => {
                    poles.push((next, true));
                    front += 1;
                    break;
                }
                _ => break,
            }
            if front > MAX_POLES {
                return Err(Refused::TooManyPistonPoles);
            }
        }
    }
    // The head sits in the piston while retracted; a pole there when extended.
    poles.push((pos, front == 0));
    let mut back = 0;
    let mut end = pos;
    while cell(add(end, facing.opposite(), 1)).is_pole(facing.axis()) {
        end = add(end, facing.opposite(), 1);
        poles.push((end, false));
        back += 1;
        if front + back > MAX_POLES {
            return Err(Refused::TooManyPistonPoles);
        }
    }
    let range = front + back;
    if range == 0 {
        return Err(Refused::NoPistonPoles);
    }
    let anchor = add(pos, facing, front + 1);
    let poles = poles
        .into_iter()
        .map(|(p, head)| {
            let rel = add(p, facing, -front);
            (
                [rel[0] - anchor[0], rel[1] - anchor[1], rel[2] - anchor[2]],
                head,
            )
        })
        .collect();
    Ok(Collected {
        anchor,
        poles,
        range,
        progress: front,
    })
}

/// `TranslatingContraption.createColliders`: the blocks of a structure (offsets) with no block
/// of it next to them going `dir`, the ones that meet the world first.
pub fn colliders(blocks: &[([i32; 3], u32)], dir: Dir) -> Vec<[i32; 3]> {
    let set: HashSet<[i32; 3]> = blocks.iter().map(|(p, _)| *p).collect();
    blocks
        .iter()
        .map(|(p, _)| *p)
        .filter(|p| !set.contains(&add(*p, dir, 1)))
        .collect()
}

/// `ContraptionCollider.collideBlocks` for a piston's structure (offsets from `anchor` at
/// offset 0, along `facing`) moved to offset `to` going `dir`: the world cells its leading
/// blocks enter (`BlockPos.containing(position)`, a block further on going a positive way),
/// each with its block's offset.
pub fn entered_cells(
    anchor: [i32; 3],
    facing: Dir,
    to: f32,
    dir: Dir,
    colliders: &[[i32; 3]],
) -> Vec<([i32; 3], [i32; 3])> {
    let f = facing.offset();
    let mut grid = [0, 1, 2].map(|i| (anchor[i] as f32 + f[i] as f32 * to).floor() as i32);
    if dir.positive() {
        grid = add(grid, dir, 1);
    }
    colliders
        .iter()
        .map(|l| ([grid[0] + l[0], grid[1] + l[1], grid[2] + l[2]], *l))
        .collect()
}

/// `ContraptionCollider.isCollidingWithWorld` as a piston's `assemble`, a gantry carriage's
/// `tryAssemble` and a pulley ask it before a structure starts: the world cells its leading
/// blocks (offsets from `anchor`) would enter one block on going `dir`, each with its block's
/// offset. A structure that would collide there doesn't start.
pub fn start_cells(
    anchor: [i32; 3],
    dir: Dir,
    blocks: &[([i32; 3], u32)],
) -> Vec<([i32; 3], [i32; 3])> {
    let ahead = add(anchor, dir, 1);
    colliders(blocks, dir)
        .into_iter()
        .map(|l| ([ahead[0] + l[0], ahead[1] + l[1], ahead[2] + l[2]], l))
        .collect()
}

/// `LinearActuatorBlockEntity.getGridOffset`.
pub fn grid_offset(offset: f32, range: i32) -> f32 {
    ((offset + 0.5) as i32).clamp(0, range) as f32
}

/// `LinearActuatorBlockEntity.onSpeedChanged`'s `Math.round(offset * 16) / 16`: an integer
/// division, so it drops to the whole block below, from less than a 32nd short of the next.
pub fn whole_offset(offset: f32) -> f32 {
    ((f64::from(offset * 16.0) + 0.5).floor() as i32 / 16) as f32
}

/// `Contraption.searchMovedStructure` from `start` with a forced direction: blocks stuck to each
/// other (slime, honey) and the block ahead in `forced` move together; an unmovable block ahead
/// refuses the move. Offsets from `start`, and states.
pub fn gather(
    start: [i32; 3],
    forced: Dir,
    exclude: &[[i32; 3]],
    at: impl Fn([i32; 3]) -> Option<Found>,
) -> Result<Vec<([i32; 3], u32)>, Refused> {
    search(
        [start],
        start,
        Some(forced),
        true,
        |p| exclude.contains(&p),
        at,
    )
    .map(|(blocks, _)| blocks)
}

/// `kinetics.maxChassisRange`: how far ahead an extending piston pushes a line of blocks.
pub const MAX_CHASSIS_RANGE: i32 = 16;

/// What a right click on a mechanical piston does (`MechanicalPistonBlock.useItemOn`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    /// The click passes on (`PASS_TO_DEFAULT_BLOCK_INTERACTION`).
    Pass,
    /// An empty hand: the piston assembles at its next turn (`assembleNextTick = true`), if
    /// it turns by then (`LinearActuatorBlockEntity.tick`).
    Assemble,
    /// A slime ball on the front of a retracted piston: it becomes sticky, and the ball is
    /// used outside creative.
    MakeSticky,
}

/// `MechanicalPistonBlock.useItemOn`, not sneaking and with the build permission. `held` is
/// what the clicking hand holds, and `on_front` whether the click landed on the face the
/// piston extends toward.
pub fn click(
    may_build: bool,
    sneaking: bool,
    held: Option<&str>,
    retracted: bool,
    on_front: bool,
    sticky: bool,
) -> Click {
    if !may_build || sneaking {
        return Click::Pass;
    }
    match held {
        None => Click::Assemble,
        Some("minecraft:slime_ball") if retracted && on_front && !sticky => Click::MakeSticky,
        _ => Click::Pass,
    }
}

/// `PistonContraption.assemble` (`searchMovedStructure` from the anchor in front of the head,
/// forced along `facing` while it extends, none while it retracts) with its
/// `addToInitialFrontier`: extending, the line of blocks ahead (up to `maxChassisDistance`)
/// until what needn't move (air), a brittle block or a face that pushes nothing; retracting, a
/// sticky piston's block in front of its head alone, and a plain piston's nothing. Offsets from
/// `start`.
pub fn gather_piston(
    start: [i32; 3],
    facing: Dir,
    retracting: bool,
    sticky: bool,
    exclude: &[[i32; 3]],
    at: impl Fn([i32; 3]) -> Option<Found>,
) -> Result<Vec<([i32; 3], u32)>, Refused> {
    gather_piston_loaded(
        start,
        facing,
        retracting,
        sticky,
        exclude,
        |_| Reach::Loaded,
        at,
    )
}

/// [`gather_piston`] with `chunk` saying whether a cell's chunk is loaded, as
/// `PistonContraption.addToInitialFrontier` asks before it reads a block.
pub fn gather_piston_loaded(
    start: [i32; 3],
    facing: Dir,
    retracting: bool,
    sticky: bool,
    exclude: &[[i32; 3]],
    chunk: impl Fn([i32; 3]) -> Reach,
    at: impl Fn([i32; 3]) -> Option<Found>,
) -> Result<Vec<([i32; 3], u32)>, Refused> {
    let mut frontier = Vec::new();
    if retracting && !sticky {
        return Ok(Vec::new());
    }
    for offset in 0..=MAX_CHASSIS_RANGE {
        if offset == 1 && retracting {
            break;
        }
        let p = add(start, facing, offset);
        match chunk(p) {
            Reach::Loaded => {}
            Reach::Outside if retracting => break,
            _ => return Err(Refused::Unloaded(p)),
        }
        let Some(f) = at(p) else {
            break;
        };
        if !f.necessary || f.unsupportive == 0x3F {
            break;
        }
        if !f.movable {
            if retracting {
                break;
            }
            return Err(Refused::Unmovable(p));
        }
        // A piston pulls nothing it only pushes.
        if retracting && f.push_only {
            break;
        }
        frontier.push(p);
        if crate::contraption::not_supportive(&f, facing) {
            break;
        }
    }
    search_loaded(
        frontier,
        start,
        (!retracting).then_some(facing),
        true,
        |p| exclude.contains(&p),
        chunk,
        at,
    )
    .map(|(blocks, _)| blocks)
}

/// `MechanicalPistonBlockEntity.getMovementSpeed` on the server: blocks a tick, positive out,
/// held between the ends.
pub fn movement(speed: f32, facing: Dir, offset: f32, range: i32) -> f32 {
    let m = (speed / 512.0).clamp(-0.49, 0.49);
    let step = if facing.positive() { 1.0 } else { -1.0 };
    let modifier = step * if facing.axis() == Axis::Z { -1.0 } else { 1.0 };
    (m * -modifier).clamp(-offset, range as f32 - offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_hand_assembles_and_a_slime_ball_makes_a_retracted_piston_sticky() {
        assert_eq!(
            click(true, false, None, false, false, false),
            Click::Assemble
        );
        assert_eq!(
            click(true, false, Some("minecraft:slime_ball"), true, true, false),
            Click::MakeSticky
        );
        // A sticky piston, one moving or extended, and a click off its front: the click passes.
        assert_eq!(
            click(true, false, Some("minecraft:slime_ball"), true, true, true),
            Click::Pass
        );
        assert_eq!(
            click(
                true,
                false,
                Some("minecraft:slime_ball"),
                false,
                true,
                false
            ),
            Click::Pass
        );
        assert_eq!(
            click(
                true,
                false,
                Some("minecraft:slime_ball"),
                true,
                false,
                false
            ),
            Click::Pass
        );
        // Anything else, and a player who may not build or sneaks, passes.
        assert_eq!(
            click(true, false, Some("minecraft:stone"), true, true, false),
            Click::Pass
        );
        assert_eq!(click(false, false, None, false, false, false), Click::Pass);
        assert_eq!(click(true, true, None, false, false, false), Click::Pass);
    }

    #[test]
    fn a_moving_structure_meets_the_cells_its_leading_blocks_enter() {
        // Two blocks in a row along x and one above the first; moving east the second and
        // the one above lead, moving west the first and the one above.
        let blocks = vec![([0, 0, 0], 1), ([1, 0, 0], 1), ([0, 1, 0], 1)];
        let mut east = colliders(&blocks, Dir::East);
        east.sort();
        assert_eq!(east, vec![[0, 1, 0], [1, 0, 0]]);
        let mut west = colliders(&blocks, Dir::West);
        west.sort();
        assert_eq!(west, vec![[0, 0, 0], [0, 1, 0]]);
        // Anchor at x 10, 0.3 out east: going east it enters the cells a block further on.
        let cells = entered_cells([10, 0, 0], Dir::East, 0.3, Dir::East, &[[1, 0, 0]]);
        assert_eq!(cells, vec![([12, 0, 0], [1, 0, 0])]);
        // Going back west from 0.3 it is entering the cells at its floor.
        let cells = entered_cells([10, 0, 0], Dir::East, 0.3, Dir::West, &[[0, 0, 0]]);
        assert_eq!(cells, vec![([10, 0, 0], [0, 0, 0])]);
        // Before it starts, either way, its leading blocks are asked a block on.
        let mut ahead = start_cells([10, 0, 0], Dir::West, &blocks);
        ahead.sort();
        assert_eq!(ahead, vec![([9, 0, 0], [0, 0, 0]), ([9, 1, 0], [0, 1, 0])]);
        assert_eq!(
            start_cells([10, 0, 0], Dir::Up, &[([0, 0, 0], 1)]),
            vec![([10, 1, 0], [0, 0, 0])]
        );
        assert_eq!(grid_offset(2.4, 4), 2.0);
        assert_eq!(grid_offset(3.6, 3), 3.0);
    }

    #[test]
    fn a_retracted_piston_takes_its_poles_behind_it() {
        // A piston at x 0 facing east, three poles behind it (x -1..-3).
        let cell = |p: [i32; 3]| {
            if (-3..=-1).contains(&p[0]) && p[1] == 0 && p[2] == 0 {
                PoleCell::Pole(Axis::X)
            } else {
                PoleCell::Other
            }
        };
        let c = collect([0, 0, 0], Dir::East, false, cell).unwrap();
        assert_eq!((c.anchor, c.range, c.progress), ([1, 0, 0], 3, 0));
        assert_eq!(c.poles[0], ([-1, 0, 0], true), "the head, in the piston");
        assert_eq!(c.poles.last(), Some(&([-4, 0, 0], false)));
        assert_eq!(
            collect([0, 0, 0], Dir::East, false, |_| PoleCell::Other),
            Err(Refused::NoPistonPoles)
        );
    }

    #[test]
    fn a_piston_refuses_more_poles_than_the_limit() {
        // Every cell behind (and in front) is a pole of the piston's axis.
        let cell = |p: [i32; 3]| {
            if p[1] == 0 && p[2] == 0 && p[0] != 0 {
                PoleCell::Pole(Axis::X)
            } else {
                PoleCell::Other
            }
        };
        assert_eq!(
            collect([0, 0, 0], Dir::East, false, cell),
            Err(Refused::TooManyPistonPoles)
        );
    }

    #[test]
    fn glued_faces_and_an_extended_sticker_take_their_neighbours() {
        use crate::glue::{Glue, glued_faces};
        // Pushed east from x 1: stone at x 1, a stone glued on top of it (y 1), a loose stone
        // north of it, and an extended sticker at x 2 facing up holding a block at (2, 1, 0).
        let glue = [Glue::span([1, 0, 0], [1, 1, 0])];
        let at = |p: [i32; 3]| -> Option<Found> {
            let stone = Found {
                state: 1,
                movable: true,
                glued: glued_faces(&glue, p),
                ..Default::default()
            };
            match p {
                [1, 0, 0] | [1, 1, 0] | [1, 0, -1] | [2, 1, 0] => Some(stone),
                [2, 0, 0] => Some(Found {
                    state: 2,
                    sticker: Some(Dir::Up),
                    ..stone
                }),
                _ => None,
            }
        };
        let mut got = gather([1, 0, 0], Dir::East, &[], at).unwrap();
        got.sort();
        assert_eq!(
            got,
            vec![
                ([0, 0, 0], 1),
                ([0, 1, 0], 1),
                ([1, 0, 0], 2),
                ([1, 1, 0], 1)
            ],
            "the glued and stuck blocks come, the loose one stays"
        );
        // A sticker facing bedrock refuses the move.
        let stuck = |p: [i32; 3]| match p {
            [1, 0, 0] => Some(Found {
                movable: true,
                sticker: Some(Dir::Up),
                ..Default::default()
            }),
            [1, 1, 0] => Some(Found {
                movable: false,
                ..Default::default()
            }),
            _ => None,
        };
        assert_eq!(
            gather([1, 0, 0], Dir::East, &[], stuck),
            Err(Refused::Unmovable([1, 1, 0]))
        );
    }

    #[test]
    fn a_push_refuses_an_unmovable_block_ahead_and_leaves_excluded_ones() {
        // Stone at x 1 and 2, an unmovable block at x 3, pushed east from x 1.
        let at = |p: [i32; 3]| match p {
            [1..=2, 0, 0] => Some(Found {
                state: 1,
                ..Default::default()
            }),
            [3, 0, 0] => Some(Found {
                movable: false,
                ..Default::default()
            }),
            _ => None,
        };
        assert_eq!(
            gather([1, 0, 0], Dir::East, &[], at),
            Err(Refused::Unmovable([3, 0, 0]))
        );
        // The block at x 2 is not the structure's (the piston's own pole): not taken, and the
        // push stops there.
        assert_eq!(
            gather([1, 0, 0], Dir::East, &[[2, 0, 0]], at),
            Ok(vec![([0, 0, 0], 1)])
        );
    }

    #[test]
    fn it_pushes_what_is_ahead_and_moves_at_its_speed() {
        let stone = |p: [i32; 3]| {
            (p[0] >= 1 && p[0] <= 2 && p[1] == 0 && p[2] == 0).then_some(Found {
                state: 1,
                sail_facing: None,
                sticky: None,
                movable: true,
                chassis: None,
                ..Default::default()
            })
        };
        let got = gather([1, 0, 0], Dir::East, &[], stone).unwrap();
        assert_eq!(got, vec![([0, 0, 0], 1), ([1, 0, 0], 1)]);
        // Facing east: -64 rpm extends 0.125 blocks a tick, 64 retracts (none left at 0); the
        // far end stops it.
        assert_eq!(movement(64.0, Dir::East, 0.0, 3), 0.0);
        assert_eq!(movement(-64.0, Dir::East, 0.0, 3), 0.125);
        assert_eq!(movement(-64.0, Dir::East, 2.95, 3), 0.049999952);
        assert_eq!(movement(64.0, Dir::North, 1.0, 3), -0.125);
    }

    #[test]
    fn a_plain_piston_pulls_nothing_back_and_a_sticky_one_its_front_block() {
        // Stone in a row at x 1..3 in front of a head facing east; a torch on the first.
        let at = |p: [i32; 3]| match p {
            [1..=3, 0, 0] => Some(Found {
                state: 1,
                movable: true,
                ..Default::default()
            }),
            [1, 1, 0] => Some(Found {
                state: 2,
                movable: true,
                attached: Dir::Down.bit(),
                unsupportive: 0x3F,
                ..Default::default()
            }),
            _ => None,
        };
        let mut out = gather_piston([1, 0, 0], Dir::East, false, false, &[], at).unwrap();
        out.sort();
        assert_eq!(
            out,
            vec![
                ([0, 0, 0], 1),
                ([0, 1, 0], 2),
                ([1, 0, 0], 1),
                ([2, 0, 0], 1)
            ],
            "extending pushes the row and what hangs on it"
        );
        assert!(
            gather_piston([1, 0, 0], Dir::East, true, false, &[], at)
                .unwrap()
                .is_empty()
        );
        let mut back = gather_piston([1, 0, 0], Dir::East, true, true, &[], at).unwrap();
        back.sort();
        assert_eq!(back, vec![([0, 0, 0], 1), ([0, 1, 0], 2)]);
    }

    #[test]
    fn a_sticky_piston_at_the_top_of_the_world_pulls_back() {
        // A head facing up at the top of the world: above it is outside the world, passed over
        // as it pulls back (`isOutsideBuildHeight`), refused as unloaded as it pushes out.
        let outside = |p: [i32; 3]| {
            if p[1] > 0 {
                Reach::Outside
            } else {
                Reach::Loaded
            }
        };
        let stone = |_| {
            Some(Found {
                state: 1,
                ..Default::default()
            })
        };
        assert_eq!(
            gather_piston_loaded([0, 1, 0], Dir::Up, true, true, &[], outside, stone),
            Ok(vec![])
        );
        assert_eq!(
            gather_piston_loaded([0, 1, 0], Dir::Up, false, true, &[], outside, stone),
            Err(Refused::Unloaded([0, 1, 0]))
        );
    }

    #[test]
    fn a_sticky_piston_pulls_nothing_a_piston_only_pushes() {
        // A block in front of a sticky piston's head.
        let push_only = |p: [i32; 3]| {
            (p == [1, 0, 0]).then_some(Found {
                state: 1,
                push_only: true,
                ..Default::default()
            })
        };
        assert_eq!(
            gather_piston([1, 0, 0], Dir::East, true, true, &[], push_only),
            Ok(vec![])
        );
        let plain = |p: [i32; 3]| {
            (p == [1, 0, 0]).then_some(Found {
                state: 1,
                ..Default::default()
            })
        };
        assert_eq!(
            gather_piston([1, 0, 0], Dir::East, true, true, &[], plain),
            Ok(vec![([0, 0, 0], 1)])
        );
    }

    #[test]
    fn a_piston_refuses_an_unmovable_block_ahead_that_need_not_move() {
        // Pushed east from x 1: an unmovable block at x 2 that needn't move (a light block).
        let at = |p: [i32; 3]| match p {
            [1, 0, 0] => Some(Found {
                state: 1,
                ..Default::default()
            }),
            [2, 0, 0] => Some(Found {
                necessary: false,
                movable: false,
                ..Default::default()
            }),
            _ => None,
        };
        assert_eq!(
            gather([1, 0, 0], Dir::East, &[], at),
            Err(Refused::Unmovable([2, 0, 0]))
        );
        // One that may move is passed over, wherever it stands.
        let airlike = |p: [i32; 3]| match p {
            [1, 0, 0] => Some(Found {
                state: 1,
                ..Default::default()
            }),
            [2, 0, 0] => Some(Found {
                necessary: false,
                ..Default::default()
            }),
            _ => None,
        };
        assert_eq!(
            gather([1, 0, 0], Dir::East, &[], airlike),
            Ok(vec![([0, 0, 0], 1)])
        );
    }

    #[test]
    fn encased_poles_collect_when_occupied_and_aligned_and_stop_when_empty_or_cross_axis() {
        // Retracted piston at origin facing east:
        // [-1, 0, 0] occupied X-axis encased pole, [-2, 0, 0] plain X-axis pole,
        // [-3, 0, 0] empty X-axis encased sleeve (stops scan), [-4, 0, 0] plain pole behind it.
        let c = collect([0, 0, 0], Dir::East, false, |p| match p {
            [-1, 0, 0] => PoleCell::EncasedPole {
                axis: Axis::X,
                empty: false,
            },
            [-2, 0, 0] => PoleCell::Pole(Axis::X),
            [-3, 0, 0] => PoleCell::EncasedPole {
                axis: Axis::X,
                empty: true,
            },
            [-4, 0, 0] => PoleCell::Pole(Axis::X),
            _ => PoleCell::Other,
        })
        .unwrap();
        assert_eq!(c.range, 2);
        assert_eq!(c.progress, 0);
        assert_eq!(c.poles.len(), 3);

        // Misaligned occupied encased pole stops the scan.
        assert_eq!(
            collect([0, 0, 0], Dir::East, false, |p| match p {
                [-1, 0, 0] => PoleCell::EncasedPole {
                    axis: Axis::Y,
                    empty: false,
                },
                _ => PoleCell::Other,
            }),
            Err(Refused::NoPistonPoles)
        );
    }

    #[test]
    fn an_extended_piston_collects_an_occupied_encased_pole_in_front() {
        // Extended piston at origin facing east: an occupied X-axis encased sleeve at [1, 0, 0]
        // and its head at [2, 0, 0].
        let c = collect([0, 0, 0], Dir::East, true, |p| match p {
            [1, 0, 0] => PoleCell::EncasedPole {
                axis: Axis::X,
                empty: false,
            },
            [2, 0, 0] => PoleCell::Head(Dir::East),
            _ => PoleCell::Other,
        })
        .unwrap();
        assert_eq!((c.range, c.progress), (2, 2));
        assert_eq!(c.poles.len(), 3);
        // An empty sleeve in front stops the scan instead of counting as a pole.
        assert_eq!(
            collect([0, 0, 0], Dir::East, true, |p| match p {
                [1, 0, 0] => PoleCell::EncasedPole {
                    axis: Axis::X,
                    empty: true,
                },
                [2, 0, 0] => PoleCell::Head(Dir::East),
                _ => PoleCell::Other,
            }),
            Err(Refused::NoPistonPoles)
        );
    }
}
