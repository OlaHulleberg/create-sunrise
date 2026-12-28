//! Create's mechanical piston (`MechanicalPistonBlockEntity`, `LinearActuatorBlockEntity`,
//! `PistonContraption`): its poles behind it set how far it reaches; turning, it takes its head,
//! poles and the structure in front off the world and slides them `speed / 512` blocks a tick,
//! then puts them back where they stop.

use crate::config::Server;
use crate::contraption::{Carrier, Found, Reach, Refused, Steadies, search_loaded};
use crate::kinetics::{Axis, Dir};
use std::collections::HashSet;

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
    /// A mechanical piston, sticky or not, facing a direction.
    Piston(Dir),
    Other,
}

/// Whether the pole at `pos` is on the rod of a piston that is out: its line ends in a head.
pub fn on_a_rod(pos: [i32; 3], cell: impl Fn([i32; 3]) -> PoleCell) -> bool {
    let PoleCell::Pole(axis) = cell(pos) else {
        return false;
    };
    Dir::ALL.into_iter().filter(|d| d.axis() == axis).any(|d| {
        let mut at = pos;
        loop {
            at = crate::pos::saturating_add(at, d.offset());
            match cell(at) {
                PoleCell::Pole(a) | PoleCell::EncasedPole { axis: a, .. } if a == axis => {}
                PoleCell::Head(facing) => return facing == d,
                _ => return false,
            }
        }
    })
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

    /// The axis of an extension pole here, an encased one included whether it holds its pole or not
    /// (`MechanicalPistonBlock.isExtensionPole`).
    fn extension_axis(self) -> Option<Axis> {
        match self {
            Self::Pole(axis) | Self::EncasedPole { axis, .. } => Some(axis),
            _ => None,
        }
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
    most: i32,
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
                // front too, where the head going back stops at it ([`Line::stops`]).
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
            if front > most {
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
        if front + back > most {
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

/// What breaks with a block of a piston's line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Breaks {
    /// `destroyBlock`ed, in this order.
    pub cells: Vec<[i32; 3]>,
    /// The piston left standing, which retracts.
    pub retracts: Option<[i32; 3]>,
    /// `onLengthBroken`: the piston's offset is reset as well.
    pub resets: bool,
}

/// The first cell from `pos` along `dir` that holds no extension pole along it, within `most`
/// (`maxAllowedPistonPoles`).
fn past_poles(
    most: i32,
    pos: [i32; 3],
    dir: Dir,
    cell: &impl Fn([i32; 3]) -> PoleCell,
) -> Option<(i32, PoleCell)> {
    (1..most)
        .map(|n| (n, cell(add(pos, dir, n))))
        .find(|(_, c)| c.extension_axis() != Some(dir.axis()))
}

/// `playerWillDestroy` of the piston, head or extension pole at `pos`: what else of its line
/// breaks.
pub fn breaks(most: i32, pos: [i32; 3], cell: impl Fn([i32; 3]) -> PoleCell) -> Breaks {
    match cell(pos) {
        PoleCell::Piston(facing) => Breaks {
            cells: piston_breaks(most, pos, facing, cell),
            ..Breaks::default()
        },
        PoleCell::Head(facing) => head_breaks(most, pos, facing, &cell),
        PoleCell::Pole(axis) | PoleCell::EncasedPole { axis, .. } => {
            pole_breaks(most, pos, axis, &cell)
        }
        PoleCell::Other => Breaks::default(),
    }
}

/// `MechanicalPistonBlock.playerWillDestroy` of a piston that stood at `pos` facing `facing`: the
/// poles in front with its head, where there is one, and those behind. Also what breaks once a
/// piston removed while it moved has put its structure back (`MechanicalPistonBlockEntity.disassemble`).
pub fn piston_breaks(
    most: i32,
    pos: [i32; 3],
    facing: Dir,
    cell: impl Fn([i32; 3]) -> PoleCell,
) -> Vec<[i32; 3]> {
    let front = match past_poles(most, pos, facing, &cell) {
        Some((n, PoleCell::Head(f))) if f == facing => n,
        _ => 0,
    };
    let back = past_poles(most, pos, facing.opposite(), &cell).map_or(most, |(n, _)| n);
    (1..=front)
        .map(|n| add(pos, facing, n))
        .chain((1..back).map(|n| add(pos, facing.opposite(), n)))
        .collect()
}

/// `MechanicalPistonHeadBlock.playerWillDestroy`: the poles back to its piston.
fn head_breaks(
    most: i32,
    pos: [i32; 3],
    facing: Dir,
    cell: &impl Fn([i32; 3]) -> PoleCell,
) -> Breaks {
    match past_poles(most, pos, facing.opposite(), cell) {
        Some((n, PoleCell::Piston(f))) if f == facing => Breaks {
            cells: (1..n).rev().map(|i| add(pos, facing, -i)).collect(),
            retracts: Some(add(pos, facing, -n)),
            resets: false,
        },
        _ => Breaks::default(),
    }
}

/// `PistonExtensionPoleBlock.playerWillDestroy`: between a piston and its head, all but the
/// piston.
fn pole_breaks(
    most: i32,
    pos: [i32; 3],
    axis: Axis,
    cell: &impl Fn([i32; 3]) -> PoleCell,
) -> Breaks {
    let (mut base, mut head) = (None, None);
    for dir in Dir::ALL.into_iter().filter(|d| d.axis() == axis) {
        match past_poles(most, pos, dir, cell) {
            Some((n, PoleCell::Piston(f))) if f.axis() == axis => base = Some((n, dir, f)),
            Some((n, PoleCell::Head(f))) if f.axis() == axis => head = Some((n, f)),
            _ => {}
        }
    }
    let (Some((back, dir, facing)), Some((front, head_facing))) = (base, head) else {
        return Breaks::default();
    };
    if facing != head_facing {
        return Breaks::default();
    }
    let base = add(pos, dir, back);
    Breaks {
        cells: (1..=back + front)
            .filter(|n| *n != back)
            .map(|n| add(base, dir.opposite(), n))
            .collect(),
        retracts: Some(base),
        resets: true,
    }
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

/// The head and poles of a moving piston among its blocks, whose offsets are from the anchor: the
/// head is as far behind that as the piston was out when it started (`initial`), and its `range`
/// poles follow it.
#[derive(Clone, Copy, Debug)]
pub struct Line {
    pub facing: Dir,
    pub range: i32,
    pub initial: i32,
}

impl Line {
    /// The offset of the head.
    fn head(self) -> [i32; 3] {
        add([0; 3], self.facing, -1 - self.initial)
    }

    /// Whether the block at `local` is one of the piston's own poles, not one it carries.
    fn has_pole(self, local: [i32; 3]) -> bool {
        let o = self.facing.offset();
        let head = self.head();
        let behind = (0..3).map(|i| (head[i] - local[i]) * o[i]).sum::<i32>();
        (1..=self.range).contains(&behind) && add(head, self.facing, -behind) == local
    }

    /// [`colliders`] of the piston's structure, and its head going back: it follows the poles into
    /// the cells of their sleeves.
    pub fn colliders(self, blocks: &[([i32; 3], u32)], dir: Dir) -> Vec<[i32; 3]> {
        let mut leading = colliders(blocks, dir);
        if dir != self.facing {
            leading.push(self.head());
        }
        leading
    }

    /// Whether the block at `local`, of [`Self::colliders`], stops at the world cell it enters
    /// going `dir`. An encased pole's sleeve lets the piston's own poles through it and nothing
    /// else, so whatever stops has a pole in each sleeve and nothing lands in one. `blocked` is
    /// whether a leading block can't pass what is there.
    pub fn stops(
        self,
        dir: Dir,
        local: [i32; 3],
        cell: impl FnOnce() -> PoleCell,
        blocked: impl FnOnce() -> bool,
    ) -> bool {
        let axis = self.facing.axis();
        if dir != self.facing && local == self.head() {
            return matches!(cell(), PoleCell::EncasedPole { axis: a, .. } if a == axis);
        }
        !(self.has_pole(local) && cell().is_empty_sleeve(axis)) && blocked()
    }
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
    let mut grid = [0, 1, 2].map(|i| match f[i] {
        0 => anchor[i],
        way => (anchor[i] as f32 + way as f32 * to).floor() as i32,
    });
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
/// blocks ([`colliders`], offsets from `anchor`) would enter one block on going `dir`, each with
/// its block's offset. A structure that would collide there doesn't start.
pub fn start_cells(
    anchor: [i32; 3],
    dir: Dir,
    colliders: &[[i32; 3]],
) -> Vec<([i32; 3], [i32; 3])> {
    let ahead = add(anchor, dir, 1);
    colliders
        .iter()
        .map(|l| ([ahead[0] + l[0], ahead[1] + l[1], ahead[2] + l[2]], *l))
        .collect()
}

/// The level as a moving structure meets it.
pub trait Ahead {
    fn loaded(&self, cell: [i32; 3]) -> bool;
    fn cocoa(&self, cell: [i32; 3]) -> bool;
    /// `canBeReplaced`.
    fn replaceable(&self, cell: [i32; 3]) -> bool;
    /// Whether the block has no collision shape.
    fn hollow(&self, cell: [i32; 3]) -> bool;
    /// Create's own pulley magnet.
    fn magnet(&self, cell: [i32; 3]) -> bool;
}

/// `ContraptionCollider.isCollidingWithWorld` for one leading block of a structure, at `local`,
/// and the world cell it enters going `dir`. `breaks` is whether that block, a breaker or
/// harvester, takes what is there; none for any other block. What it doesn't take stops it even
/// where it could be replaced, as deep snow.
pub fn stopped(
    world: &impl Ahead,
    (cell, local): ([i32; 3], [i32; 3]),
    dir: Dir,
    breaks: impl FnOnce() -> Option<bool>,
) -> bool {
    let free = world.loaded(cell)
        && (breaks().unwrap_or_else(|| {
            world.replaceable(cell) || (dir == Dir::Up && local == [0; 3] && world.magnet(cell))
        }) || world.hollow(cell)
            || world.cocoa(cell));
    !free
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

/// What a click on a piston or a chassis holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    Nothing,
    /// One of `c:slimeballs`; to a chassis super glue too.
    Slime,
    Other,
}

/// `MechanicalPistonBlock.useItemOn`, not sneaking and with the build permission. `held` is
/// what the clicking hand holds, and `on_front` whether the click landed on the face the
/// piston extends toward.
pub fn click(
    may_build: bool,
    sneaking: bool,
    held: Held,
    retracted: bool,
    on_front: bool,
    sticky: bool,
) -> Click {
    if !may_build || sneaking {
        return Click::Pass;
    }
    match held {
        Held::Nothing => Click::Assemble,
        Held::Slime if retracted && on_front && !sticky => Click::MakeSticky,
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
        &Server::default(),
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
#[allow(clippy::too_many_arguments)]
pub fn gather_piston_loaded(
    rules: &Server,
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
    for offset in 0..=rules.max_chassis_range {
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
        if !f.necessary || f.brittle && !f.carpet {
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
    let carrier = Carrier {
        origin: start,
        forced: (!retracting).then_some(facing),
        pushes: true,
        steadies: Steadies::sliding(rules),
    };
    search_loaded(
        rules,
        frontier,
        carrier,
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
    fn a_pole_is_on_a_rod_whose_line_ends_in_a_head() {
        use PoleCell::*;
        let sleeve = |empty| EncasedPole {
            axis: Axis::X,
            empty,
        };
        for (line, on) in [
            // From the pole asked about, eastward.
            (&[Pole(Axis::X), Pole(Axis::X), Head(Dir::East)][..], true),
            (&[Pole(Axis::X), sleeve(false), Head(Dir::East)], true),
            (&[Pole(Axis::X), Head(Dir::West)], false),
            (&[Pole(Axis::X), Pole(Axis::Y), Head(Dir::East)], false),
            (&[Pole(Axis::X), Other, Head(Dir::East)], false),
            (&[Pole(Axis::X), Piston(Dir::East)], false),
            (&[Pole(Axis::Y), Head(Dir::East)], false),
            (&[Head(Dir::East)], false),
        ] {
            let cell = |[x, y, z]: [i32; 3]| match usize::try_from(x) {
                Ok(x) if (y, z) == (0, 0) => line.get(x).copied().unwrap_or(Other),
                _ => Other,
            };
            assert_eq!(on_a_rod([0; 3], cell), on, "{line:?}");
        }
    }

    #[test]
    fn a_structure_stops_only_at_what_has_a_collision_shape_and_stays() {
        #[derive(Default)]
        struct Cell {
            unloaded: bool,
            cocoa: bool,
            replaceable: bool,
            hollow: bool,
            magnet: bool,
        }
        impl Ahead for Cell {
            fn loaded(&self, _: [i32; 3]) -> bool {
                !self.unloaded
            }
            fn cocoa(&self, _: [i32; 3]) -> bool {
                self.cocoa
            }
            fn replaceable(&self, _: [i32; 3]) -> bool {
                self.replaceable
            }
            fn hollow(&self, _: [i32; 3]) -> bool {
                self.hollow
            }
            fn magnet(&self, _: [i32; 3]) -> bool {
                self.magnet
            }
        }
        let met = |cell: Cell, dir, local, breaks| stopped(&cell, ([5; 3], local), dir, || breaks);
        let solid = Cell::default;
        let snow = || Cell {
            replaceable: true,
            ..solid()
        };
        for dir in Dir::ALL {
            let at = |cell| met(cell, dir, [0; 3], None);
            assert!(at(solid()));
            assert!(!met(solid(), dir, [0; 3], Some(true)));
            assert!(met(snow(), dir, [0; 3], Some(false)));
            assert!(!at(Cell {
                hollow: true,
                ..solid()
            }));
            assert!(!at(snow()));
            assert!(!at(Cell {
                cocoa: true,
                ..solid()
            }));
            let unloaded = Cell {
                unloaded: true,
                hollow: true,
                ..solid()
            };
            assert!(met(unloaded, dir, [0; 3], Some(true)));
            // A magnet stands over the block at the anchor, and only going up lets it through.
            let magnet = || Cell {
                magnet: true,
                ..solid()
            };
            assert_eq!(at(magnet()), dir != Dir::Up);
            assert!(met(magnet(), dir, [1, 0, 0], None));
        }
    }

    #[test]
    fn an_empty_hand_assembles_and_a_slime_ball_makes_a_retracted_piston_sticky() {
        assert_eq!(
            click(true, false, Held::Nothing, false, false, false),
            Click::Assemble
        );
        assert_eq!(
            click(true, false, Held::Slime, true, true, false),
            Click::MakeSticky
        );
        // A sticky piston, one moving or extended, and a click off its front: the click passes.
        assert_eq!(
            click(true, false, Held::Slime, true, true, true),
            Click::Pass
        );
        assert_eq!(
            click(true, false, Held::Slime, false, true, false),
            Click::Pass
        );
        assert_eq!(
            click(true, false, Held::Slime, true, false, false),
            Click::Pass
        );
        // Anything else, and a player who may not build or sneaks, passes.
        assert_eq!(
            click(true, false, Held::Other, true, true, false),
            Click::Pass
        );
        assert_eq!(
            click(false, false, Held::Nothing, false, false, false),
            Click::Pass
        );
        assert_eq!(
            click(true, true, Held::Nothing, false, false, false),
            Click::Pass
        );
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
        // Far out, where an `f32` no longer tells blocks apart, the column is still its own.
        let far = entered_cells(
            [20_000_001, 64, -20_000_001],
            Dir::Down,
            0.5,
            Dir::Down,
            &[[0; 3]],
        );
        assert_eq!(far, vec![([20_000_001, 63, -20_000_001], [0; 3])]);
        let mut ahead = start_cells([10, 0, 0], Dir::West, &west);
        ahead.sort();
        assert_eq!(ahead, vec![([9, 0, 0], [0, 0, 0]), ([9, 1, 0], [0, 1, 0])]);
        assert_eq!(
            start_cells([10, 0, 0], Dir::Up, &[[0, 0, 0]]),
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
        let c = collect(64, [0, 0, 0], Dir::East, false, cell).unwrap();
        assert_eq!((c.anchor, c.range, c.progress), ([1, 0, 0], 3, 0));
        assert_eq!(c.poles[0], ([-1, 0, 0], true), "the head, in the piston");
        assert_eq!(c.poles.last(), Some(&([-4, 0, 0], false)));
        assert_eq!(
            collect(64, [0, 0, 0], Dir::East, false, |_| PoleCell::Other),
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
            collect(64, [0, 0, 0], Dir::East, false, cell),
            Err(Refused::TooManyPistonPoles)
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
        let got = gather_piston([1, 0, 0], Dir::East, false, false, &[], stone).unwrap();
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
                brittle: true,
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

    /// `addToInitialFrontier`: a piston stops before what is brittle but a carpet, and takes a block
    /// that pushes nothing with any face, but nothing past it.
    #[test]
    fn a_piston_takes_a_block_that_pushes_nothing_and_a_carpet_but_nothing_brittle() {
        let taken = |second: Found, facing: Dir| {
            let o = facing.offset();
            let at = |p: [i32; 3]| match (1..=3).find(|n| o.map(|x| x * n) == p)? {
                2 => Some(second.clone()),
                _ => Some(Found::default()),
            };
            gather_piston(o, facing, false, false, &[], at)
                .unwrap()
                .len()
        };
        let mute = Found {
            unsupportive: 0x3F,
            ..Found::default()
        };
        let brittle = Found {
            brittle: true,
            ..mute.clone()
        };
        let carpet = Found {
            unsupportive: Dir::Up.bit(),
            carpet: true,
            ..brittle.clone()
        };
        assert_eq!(taken(Found::default(), Dir::East), 3);
        assert_eq!(taken(mute.clone(), Dir::East), 2);
        assert_eq!(taken(carpet.clone(), Dir::East), 3);
        assert_eq!(taken(carpet.clone(), Dir::Up), 2);
        // The block in front of a brittle one is still pushed into it (`moveBlock`).
        assert_eq!(taken(brittle.clone(), Dir::East), 2);
        let alone = |f: Found| {
            let at = |p| (p == [1, 0, 0]).then(|| f.clone());
            gather_piston([1, 0, 0], Dir::East, true, true, &[], at).map(|b| b.len())
        };
        assert_eq!(alone(mute), Ok(1));
        assert_eq!(alone(carpet), Ok(1));
        assert_eq!(alone(brittle), Ok(0));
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
            gather_piston_loaded(
                &Server::default(),
                [0, 1, 0],
                Dir::Up,
                true,
                true,
                &[],
                outside,
                stone
            ),
            Ok(vec![])
        );
        assert_eq!(
            gather_piston_loaded(
                &Server::default(),
                [0, 1, 0],
                Dir::Up,
                false,
                true,
                &[],
                outside,
                stone
            ),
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
    fn encased_poles_collect_when_occupied_and_aligned_and_stop_when_empty_or_cross_axis() {
        // Retracted piston at origin facing east:
        // [-1, 0, 0] occupied X-axis encased pole, [-2, 0, 0] plain X-axis pole,
        // [-3, 0, 0] empty X-axis encased sleeve (stops scan), [-4, 0, 0] plain pole behind it.
        let c = collect(64, [0, 0, 0], Dir::East, false, |p| match p {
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
            collect(64, [0, 0, 0], Dir::East, false, |p| match p {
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
        let c = collect(64, [0, 0, 0], Dir::East, true, |p| match p {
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
            collect(64, [0, 0, 0], Dir::East, true, |p| match p {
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

    /// A line along x from its cells, west to east, the piston at 0: `E` and `<` pistons facing east
    /// and west, `H` a head facing east, `p` poles, `|` one across, `O` and `o` filled and empty
    /// sleeves.
    fn line(text: &'static str) -> impl Fn([i32; 3]) -> PoleCell {
        let zero = text.find(['E', '<']).unwrap_or(0) as i32;
        move |p| match usize::try_from(p[0] + zero)
            .ok()
            .filter(|_| p[1] == 0 && p[2] == 0)
            .and_then(|i| text.as_bytes().get(i))
        {
            Some(b'E') => PoleCell::Piston(Dir::East),
            Some(b'<') => PoleCell::Piston(Dir::West),
            Some(b'H') => PoleCell::Head(Dir::East),
            Some(b'p') => PoleCell::Pole(Axis::X),
            Some(b'|') => PoleCell::Pole(Axis::Y),
            Some(b'O') => PoleCell::EncasedPole {
                axis: Axis::X,
                empty: false,
            },
            Some(b'o') => PoleCell::EncasedPole {
                axis: Axis::X,
                empty: true,
            },
            _ => PoleCell::Other,
        }
    }

    #[test]
    fn a_broken_block_takes_the_rest_of_its_pistons_line() {
        let cases: [(&str, i32, &[i32], Option<i32>); 12] = [
            ("SppEpoHpp", 0, &[1, 2, 3, -1, -2], None),
            // No head at the end of the poles in front: they stay.
            ("pEpp", 0, &[-1], None),
            ("pEp|H", 0, &[-1], None),
            ("<pHS", 0, &[1], None),
            ("ppEpOH", 3, &[1, 2], Some(0)),
            ("EppH", 1, &[2, 3], Some(0)),
            ("EppH", 2, &[1, 3], Some(0)),
            ("EoH", 1, &[2], Some(0)),
            // Behind the piston, or without both ends facing one way: only itself.
            ("ppEpH", -1, &[], None),
            ("<ppH", 1, &[], None),
            ("Ep|H", 3, &[], None),
            ("EpS", 1, &[], None),
        ];
        for (text, at, cells, retracts) in cases {
            let got = breaks(64, [at, 0, 0], line(text));
            let want: Vec<_> = cells.iter().map(|x| [*x, 0, 0]).collect();
            assert_eq!(got.cells, want, "{text} at {at}");
            assert_eq!(got.retracts, retracts.map(|x| [x, 0, 0]), "{text} at {at}");
        }
        assert!(breaks(64, [1, 0, 0], line("EpH")).resets);
        assert!(!breaks(64, [2, 0, 0], line("EpH")).resets);
        // It looks no further than `maxAllowedPistonPoles`.
        let endless = |p: [i32; 3]| match p[0] {
            0 => PoleCell::Piston(Dir::East),
            _ => PoleCell::Pole(Axis::X),
        };
        assert_eq!(breaks(64, [0; 3], endless).cells.len() as i32, 64 - 1);
    }

    #[test]
    fn a_line_runs_up_and_down_too() {
        let cell = |p: [i32; 3]| match p {
            [0, 0, 0] => PoleCell::Piston(Dir::Down),
            [0, -1 | 1, 0] => PoleCell::Pole(Axis::Y),
            [0, -2, 0] => PoleCell::Head(Dir::Down),
            _ => PoleCell::Other,
        };
        assert_eq!(
            breaks(64, [0; 3], cell).cells,
            [[0, -1, 0], [0, -2, 0], [0, 1, 0]]
        );
        assert_eq!(breaks(64, [0, -1, 0], cell).cells, [[0, -2, 0]]);
        assert_eq!(breaks(64, [0, -2, 0], cell).retracts, Some([0; 3]));
    }

    #[test]
    fn only_a_pistons_own_poles_pass_a_sleeve() {
        let empty = || PoleCell::EncasedPole {
            axis: Axis::Z,
            empty: true,
        };
        let filled = || PoleCell::EncasedPole {
            axis: Axis::Z,
            empty: false,
        };
        // Facing north, so behind the anchor is +z: the head at 1, its three poles at 2 to 4.
        let (out, back) = (Dir::North, Dir::South);
        let at = |z| [0, 0, z];
        // The head and poles of one that started two blocks out are two blocks further back.
        for initial in [0, 2] {
            let line = Line {
                facing: Dir::North,
                range: 3,
                initial,
            };
            let own = |z| at(z + initial);
            let stops = |dir, local, cell: fn() -> PoleCell| line.stops(dir, local, cell, || true);
            assert!(!stops(back, own(4), empty));
            assert!(stops(back, own(4), filled));
            assert!(stops(back, own(1), empty) && stops(back, own(1), filled));
            assert!(!stops(back, own(1), || PoleCell::Other), "its piston, home");
            for local in [own(1), own(0), own(-1), own(5), [1, 0, 2 + initial]] {
                assert!(stops(out, local, empty), "{local:?}");
            }
            let blocks = [0, 1, 2, 3, 4].map(|z| (own(z), 1));
            assert_eq!(line.colliders(&blocks, out), [own(0)]);
            assert_eq!(line.colliders(&blocks, back), [own(4), own(1)]);
        }
    }
}
