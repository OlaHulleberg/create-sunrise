//! Create's contraptions (`Contraption.searchMovedStructure`, `BlockMovementChecks`), for the
//! windmill bearing first (`BearingContraption`, `WindmillBearingBlockEntity`): the structure in
//! front of the bearing, as Create gathers it, and the speed its sails give.

use crate::config::Server;
use crate::kinetics::{Axis, Dir};
use crate::pos::{checked_add, dist_sq, saturating_add as add, saturating_sub};
use crate::pulley::RopePart;
use std::collections::{HashSet, VecDeque};

/// A block as the search reads it: its id, whether it counts as a sail, a `SailBlock`'s `facing`,
/// whether it is slime or honey, whether it needs moving at all and whether it can move.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub state: u32,
    /// `BearingContraption.addBlock`: in `create:windmill_sails` (wool too; a copycat panel by its
    /// material).
    pub sail: bool,
    pub sail_facing: Option<Dir>,
    pub sticky: Option<Sticky>,
    /// `BlockMovementChecks.isMovementNecessary`: false for a block a structure passes through
    /// (no collision shape, nothing brittle), which the search skips wherever it stands. A
    /// piston still asks [`Found::movable`] of the one ahead of it.
    pub necessary: bool,
    /// `BlockMovementChecks.isMovementAllowed`: whether it can move at all.
    pub movable: bool,
    /// `getPistonPushReaction() == PUSH_ONLY` (glazed terracotta, a gearbox): a piston pushes
    /// it but pulls nothing, and no sticky block holds it.
    pub push_only: bool,
    /// A linear chassis (`LinearChassisBlock`) and what it holds on to.
    pub chassis: Option<Chassis>,
    /// Its faces super glue holds to the block beside them (`SuperGlueEntity.isGlued`, a
    /// `Dir::bit` each).
    pub glued: u8,
    /// An extended sticker's facing (`StickerBlock.EXTENDED`): it takes the block it faces.
    pub sticker: Option<Dir>,
    /// The sides it hangs on to the block beside (`BlockMovementChecks.isBlockAttachedTowards`
    /// for all but sails: a torch down, a ladder or button the way it faces), a `Dir::bit` each.
    pub attached: u8,
    /// The faces that push nothing in front of them (`BlockMovementChecks.isNotSupportive`: a
    /// drill's head, a sail's flat sides, anything brittle), a `Dir::bit` each.
    pub unsupportive: u8,
    /// `BlockMovementChecks.isBrittle`: slime doesn't stick to it, and a chassis' or a piston's
    /// reach ends before it.
    pub brittle: bool,
    /// A `WoolCarpetBlock`: brittle, but a piston takes it.
    pub carpet: bool,
    /// A belt segment (`BeltBlock`): the whole belt moves with it (`moveBelt`).
    pub belt: Option<crate::belt::Segment>,
    /// What of a rope pulley it is, Create's or another mod's: a pulley takes the rope under it
    /// (`movePulley`).
    pub pulley: Option<RopePart>,
    /// What else `Contraption.moveBlock` has it bring along.
    pub part: Option<Part>,
}

/// `MechanicalPistonBlock.PistonState`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PistonState {
    Retracted,
    Moving,
    Extended,
}

/// A block that brings others along by a rule of its own in `Contraption.moveBlock`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Piston {
        facing: Dir,
        state: PistonState,
        sticky: bool,
    },
    /// A piston extension pole, another mod's encased one included.
    Pole(Axis),
    Head {
        facing: Dir,
        sticky: bool,
    },
    GantryCarriage {
        facing: Dir,
        /// The axis its pinion turns about (`getRotationAxis`).
        pinion: Axis,
    },
    GantryShaft(Dir),
    MechanicalBearing(Dir),
    WindmillBearing(Dir),
    CartAssembler,
    /// Half a double chest, and the way to the other (`ChestBlock.getConnectedDirection`).
    Chest(Dir),
    /// A bogey, by its axis.
    Bogey(Axis),
}

/// `Contraption.canBeStabilized`: which mechanical bearings on a structure keep what they hold
/// upright, as a contraption of its own that rides along. `anchor` is the block the search starts
/// from, in front of the bearing that turns the structure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Steadies {
    /// A train, a cabin itself, and what only slides, unless its setting says otherwise.
    Nothing,
    /// A cart's structure.
    Everything,
    Bearing {
        facing: Dir,
        anchor: [i32; 3],
    },
    Clock {
        facing: Dir,
        anchor: [i32; 3],
    },
}

impl Steadies {
    /// `TranslatingContraption.canBeStabilized`: what only slides, by the setting.
    pub fn sliding(rules: &Server) -> Self {
        match rules.stabilise_stable_contraptions {
            true => Self::Everything,
            false => Self::Nothing,
        }
    }

    /// Whether the mechanical bearing at `pos` facing `way` does.
    pub fn holds(self, pos: [i32; 3], way: Dir) -> bool {
        match self {
            Self::Nothing => false,
            Self::Everything => true,
            Self::Bearing { facing, anchor } => {
                !(way.opposite() == facing && pos == anchor) && way.axis() == facing.axis()
            }
            Self::Clock { facing, anchor } => {
                pos != anchor && add(pos, way.offset()) != anchor && way.axis() == facing.axis()
            }
        }
    }
}

/// The two directions along `axis`.
fn along(axis: Axis) -> impl Iterator<Item = Dir> {
    Dir::ALL.into_iter().filter(move |d| d.axis() == axis)
}

/// The blocks the `part` at `pos` brings along: `moveGantryPinion`, `moveGantryShaft`, the double
/// chest, `getStickySurfaces`, `moveBearing`, `moveWindmillBearing`, `moveMechanicalPiston`,
/// `movePistonPole` and `movePistonHead`. None for a moving piston, which refuses the structure.
/// What a bearing `steadies` holds comes along as a structure of its own ([`crate::cabin`]).
fn brings(
    pos: [i32; 3],
    part: Part,
    steadies: Steadies,
    at: &impl Fn([i32; 3]) -> Option<Found>,
) -> Option<Vec<[i32; 3]>> {
    let beside = |d: Dir| at(add(pos, d.offset())).and_then(|f| f.part);
    let pole = |d: Dir| beside(d) == Some(Part::Pole(d.axis()));
    let ways: Vec<Dir> = match part {
        Part::GantryCarriage { facing, pinion } => {
            let shaft =
                |d: &Dir| matches!(beside(*d), Some(Part::GantryShaft(f)) if f.axis() == pinion);
            std::iter::once(facing)
                .chain(along(pinion).filter(shaft))
                .collect()
        }
        Part::GantryShaft(facing) => Dir::ALL
            .into_iter()
            .filter(|d| match beside(*d) {
                Some(Part::GantryShaft(f)) => d.axis() == facing.axis() && f == facing,
                Some(Part::GantryCarriage { facing: f, .. }) => f == *d,
                _ => false,
            })
            .collect(),
        Part::Chest(other) => vec![other],
        Part::Bogey(axis) => along(axis).collect(),
        Part::CartAssembler => Vec::new(),
        Part::MechanicalBearing(facing) if steadies.holds(pos, facing) => Vec::new(),
        Part::MechanicalBearing(facing) | Part::WindmillBearing(facing) => vec![facing],
        Part::Piston {
            state: PistonState::Moving,
            ..
        } => return None,
        Part::Piston {
            facing,
            state,
            sticky,
        } => {
            let back = facing.opposite();
            let front = state == PistonState::Extended || sticky;
            let back = pole(back).then_some(back);
            back.into_iter().chain(front.then_some(facing)).collect()
        }
        Part::Pole(axis) => along(axis)
            .filter(|d| match beside(*d) {
                Some(Part::Pole(a)) => a == axis,
                Some(Part::Head { facing, .. }) => facing.axis() == axis,
                Some(Part::Piston { facing, state, .. }) => {
                    facing == *d || facing == d.opposite() && state == PistonState::Extended
                }
                _ => false,
            })
            .collect(),
        Part::Head { facing, sticky } => {
            let back = facing.opposite();
            let piston = matches!(
                beside(back),
                Some(Part::Piston { facing: f, state: PistonState::Extended, .. }) if f == facing
            );
            let back = (pole(back) || piston).then_some(back);
            back.into_iter().chain(sticky.then_some(facing)).collect()
        }
    };
    Some(ways.into_iter().map(|d| add(pos, d.offset())).collect())
}

/// The block a structure takes `block` as (`Contraption.capture`): a powered shaft leaves its
/// engine and rides as a shaft.
pub fn captured(block: crate::Block) -> crate::Block {
    match block {
        crate::Block::PoweredShaft => crate::Block::Shaft,
        _ => block,
    }
}

/// A plain block: one that needs moving and may.
impl Default for Found {
    fn default() -> Self {
        Found {
            state: 0,
            sail: false,
            sail_facing: None,
            sticky: None,
            necessary: true,
            movable: true,
            push_only: false,
            chassis: None,
            glued: 0,
            sticker: None,
            attached: 0,
            unsupportive: 0,
            brittle: false,
            carpet: false,
            belt: None,
            pulley: None,
            part: None,
        }
    }
}

/// `Contraption.moveBlock`'s extended sticker: the block it faces joins the frontier (an
/// unmovable one there then refuses the structure).
pub(crate) fn sticker_target(pos: [i32; 3], f: &Found) -> Option<[i32; 3]> {
    f.sticker.map(|d| add(pos, d.offset()))
}

/// `Contraption.moveBelt`: a belt segment takes the segments before and after it.
pub(crate) fn belt_neighbours(pos: [i32; 3], f: &Found) -> impl Iterator<Item = [i32; 3]> + '_ {
    [true, false]
        .into_iter()
        .filter_map(move |forward| f.belt.as_ref()?.next(pos, forward))
}

/// `Contraption.movePulley`: the ropes and magnets hanging under the pulley at `pos`, whichever
/// pulley's they are, and the block under them. They join as they are: whether they may move isn't
/// asked, and nothing that holds on to them comes along. The walk looks at one cell more than
/// `maxRopeLength` and finds no block under a rope that goes on past that, or out of the loaded
/// world.
fn hanging(
    pos: [i32; 3],
    rope_length: i32,
    chunk: impl Fn([i32; 3]) -> Reach,
    at: impl Fn([i32; 3]) -> Option<Found>,
) -> (impl Iterator<Item = ([i32; 3], u32)>, Option<[i32; 3]>) {
    let mut rope = Vec::new();
    let mut under = None;
    for i in 1..=rope_length.saturating_add(1) {
        let p = add(pos, [0, -i, 0]);
        if !matches!(chunk(p), Reach::Loaded) {
            break;
        }
        match at(p) {
            Some(f) if f.pulley.is_some_and(RopePart::is_rope) => rope.push((p, f.state)),
            _ => {
                under = Some(p);
                break;
            }
        }
    }
    (rope.into_iter(), under)
}

/// `faceHasGlue`: glue on this face of the block takes its neighbour.
pub(crate) fn glued_toward(f: &Found, d: Dir) -> bool {
    f.glued & d.bit() != 0
}

/// A linear chassis as the search reads it: its kind (`sameKind`: linear or secondary), axis,
/// glued ends (`sticky_top` toward the positive end, `sticky_bottom`) and range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chassis {
    pub secondary: bool,
    pub axis: crate::kinetics::Axis,
    pub sticky_top: bool,
    pub sticky_bottom: bool,
    pub range: i32,
    /// A radial chassis (`RadialChassisBlock`): its glued sides (a `Dir::bit` each, across its
    /// axis) instead of glued ends.
    pub radial: Option<u8>,
}

/// `RadialChassisBlock.getGlueableSide`: the `sticky_*` property a face of a radial chassis on
/// `axis` glues (none along its axis).
pub fn radial_side(axis: crate::kinetics::Axis, face: Dir) -> Option<&'static str> {
    use crate::kinetics::Axis;
    Some(match (axis, face) {
        (Axis::X, Dir::North) => "sticky_west",
        (Axis::X, Dir::South) => "sticky_east",
        (Axis::X, Dir::Up) => "sticky_north",
        (Axis::X, Dir::Down) => "sticky_south",
        (Axis::Y, Dir::North) => "sticky_north",
        (Axis::Y, Dir::South) => "sticky_south",
        (Axis::Y, Dir::East) => "sticky_east",
        (Axis::Y, Dir::West) => "sticky_west",
        (Axis::Z, Dir::Up) => "sticky_north",
        (Axis::Z, Dir::Down) => "sticky_south",
        (Axis::Z, Dir::East) => "sticky_east",
        (Axis::Z, Dir::West) => "sticky_west",
        _ => return None,
    })
}

/// `ChassisBlockEntity.getIncludedBlockPositionsRadial`: from each glued side, the blocks in the
/// chassis' plane reached through blocks that need moving, closer than its range and a half.
/// The squared distance ([`dist_sq`]) is compared as `4·d² < (2·range + 1)²`, which is
/// `d² < (range + ½)²` exactly (`closer_than` has whole-block ranges only).
fn radial_reach(
    pos: [i32; 3],
    c: Chassis,
    sides: u8,
    at: &impl Fn([i32; 3]) -> Option<Found>,
) -> Vec<[i32; 3]> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let limit = (2 * i128::from(c.range) + 1).pow(2);
    for facing in Dir::ALL {
        if facing.axis() == c.axis || sides & facing.bit() == 0 {
            continue;
        }
        let mut frontier = VecDeque::from([add(pos, facing.offset())]);
        let mut visited = HashSet::new();
        while let Some(p) = frontier.pop_front() {
            if visited.contains(&p) {
                continue;
            }
            if dist_sq(p, pos) * 4 >= limit {
                continue;
            }
            // `isMovementNecessary`, and nothing brittle.
            let Some(f) = at(p).filter(|f| f.necessary && !f.brittle) else {
                continue;
            };
            visited.insert(p);
            if p != pos && seen.insert(p) {
                out.push(p);
            }
            for offset in Dir::ALL {
                // Back through the chassis only the way of this glued side.
                if offset.axis() == c.axis
                    || (p == pos && offset != facing)
                    || not_supportive(&f, offset)
                {
                    continue;
                }
                frontier.push_back(add(p, offset.offset()));
            }
        }
    }
    out
}

/// `positions` without repeats, in first-seen order.
fn unique(mut positions: Vec<[i32; 3]>) -> Vec<[i32; 3]> {
    let mut seen = HashSet::new();
    positions.retain(|p| seen.insert(*p));
    positions
}

/// `ChassisBlockEntity`'s range when not set (`maxChassisRange / 2`).
pub const CHASSIS_RANGE: i32 = 8;

pub fn is_chassis(block: crate::Block) -> bool {
    use crate::Block::{LinearChassis, RadialChassis, SecondaryLinearChassis};
    matches!(
        block,
        LinearChassis | SecondaryLinearChassis | RadialChassis
    )
}

/// What joins chassis to one another (`addAttachedChasses`, `sameKind`): a radial one, or a
/// linear one of either kind, and its axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Joint {
    pub radial: bool,
    pub secondary: bool,
    pub axis: crate::kinetics::Axis,
}

/// `ChassisBlockEntity.collectChassisGroup`: the chassis joined to the one at `pos`, beside one
/// another (radial chassis along their axis only). `at` reads the chassis at a position, None
/// where nothing is loaded.
pub fn chassis_group(
    pos: [i32; 3],
    at: impl Fn([i32; 3]) -> Option<Option<Joint>>,
) -> Vec<[i32; 3]> {
    let Some(own) = at(pos).flatten() else {
        return Vec::new();
    };
    let mut group = vec![pos];
    let mut seen = HashSet::from([pos]);
    let mut i = 0;
    while i < group.len() {
        let p = group[i];
        i += 1;
        for d in Dir::ALL {
            if own.radial && d.axis() != own.axis {
                continue;
            }
            let n = add(p, d.offset());
            // An unloaded neighbour ends this chassis' search (`level.isLoaded`).
            let Some(there) = at(n) else {
                break;
            };
            // Each cell is looked at once, whether or not it joins.
            if seen.insert(n) && there == Some(own) {
                group.push(n);
            }
        }
    }
    group
}

/// `ChassisBlockEntity.getIncludedBlockPositions`: the blocks the chassis at `pos` holds on to.
/// A linear one (`getIncludedBlockPositionsLinear`) takes from each end, along its axis, up to
/// its range of blocks that need moving, while that end is glued or is the way the structure
/// moves (`forced`).
pub fn chassis_included(
    pos: [i32; 3],
    c: Chassis,
    forced: Option<Dir>,
    at: &impl Fn([i32; 3]) -> Option<Found>,
) -> Vec<[i32; 3]> {
    if let Some(sides) = c.radial {
        return radial_reach(pos, c, sides, at);
    }
    let mut out = Vec::new();
    for positive in [true, false] {
        let facing = Dir::ALL
            .into_iter()
            .find(|d| d.axis() == c.axis && d.positive() == positive)
            .unwrap_or(Dir::Up);
        let sticky = if positive {
            c.sticky_top
        } else {
            c.sticky_bottom
        };
        if forced != Some(facing) && !sticky {
            continue;
        }
        let o = facing.offset();
        for i in 1..=c.range {
            let Some(current) = checked_add(pos, o.map(|x| x * i)) else {
                break;
            };
            // Up to air, a brittle block, or a face that pushes nothing on.
            let Some(f) = at(current).filter(|f| f.necessary && !f.brittle) else {
                break;
            };
            out.push(current);
            if not_supportive(&f, facing) {
                break;
            }
        }
    }
    out
}

/// `Contraption.moveChassis` for the chassis at `pos`: the chassis beside it of its kind on its
/// axis (`addAttachedChasses`), then the blocks it holds on to ([`chassis_included`]).
pub fn chassis_reach(
    pos: [i32; 3],
    c: Chassis,
    forced: Option<Dir>,
    at: &impl Fn([i32; 3]) -> Option<Found>,
) -> Vec<[i32; 3]> {
    // `addAttachedChasses` for a radial chassis: the radial chassis on its axis either side.
    if let Some(sides) = c.radial {
        let mut out = radial_reach(pos, c, sides, at);
        for positive in [true, false] {
            let d = Dir::ALL
                .into_iter()
                .find(|d| d.axis() == c.axis && d.positive() == positive)
                .unwrap_or(Dir::Up);
            let Some(next) = checked_add(pos, d.offset()) else {
                continue;
            };
            // Off the plane of the reach, so never one of its blocks already.
            if let Some(Found {
                chassis: Some(o), ..
            }) = at(next)
                && o.radial.is_some()
                && o.axis == c.axis
            {
                out.push(next);
            }
        }
        return out;
    }
    let mut out = Vec::new();
    for d in Dir::ALL {
        let Some(next) = checked_add(pos, d.offset()) else {
            continue;
        };
        if let Some(Found {
            chassis: Some(o), ..
        }) = at(next)
            && o.radial.is_none()
            && o.secondary == c.secondary
            && o.axis == c.axis
        {
            out.push(next);
        }
    }
    out.extend(chassis_included(pos, c, forced, at));
    unique(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sticky {
    Slime,
    Honey,
}

/// Where a cell the search reaches lies, as `Contraption.moveBlock` asks before it reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    Loaded,
    Unloaded,
    /// Above or below the world (`isOutsideBuildHeight`): passed over, never refused.
    Outside,
}

/// Why a structure could not be gathered (`AssemblyException`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    Unmovable([i32; 3]),
    /// `AssemblyException.unloadedChunk`: a block of the structure is in a chunk that is not
    /// loaded.
    Unloaded([i32; 3]),
    /// A piston on the structure is moving (`moveMechanicalPiston`): `assemble` returns false, with
    /// nothing to say why.
    PistonMoving,
    TooLarge,
    NotEnoughSails(u32),
    Empty,
    /// `AssemblyException.noPistonPoles`.
    NoPistonPoles,
    /// `AssemblyException.tooManyPistonPoles`.
    TooManyPistonPoles,
    /// `AssemblyException` "no_contacts": an elevator structure with no horizontal redstone
    /// contact on it.
    NoContacts,
    /// `AssemblyException` "too_many_contacts".
    TooManyContacts,
    /// `AssemblyException` "column_conflict": another elevator is already in the column.
    ColumnConflict,
}

/// A gathered structure: each block's offset from the bearing and state, and its sail count.
pub type Gathered = (Vec<([i32; 3], u32)>, u32);

/// `BlockMovementChecks.isBlockAttachedTowards`: a sail holds on to the blocks beside it in its
/// own plane; other blocks to the sides they hang on (`Found::attached`).
pub(crate) fn attached_towards(f: &Found, toward: Dir) -> bool {
    f.attached & toward.bit() != 0 || f.sail_facing.is_some_and(|d| toward.axis() != d.axis())
}

/// `BlockMovementChecks.isNotSupportive`: the face `facing` of the block pushes nothing.
pub(crate) fn not_supportive(f: &Found, facing: Dir) -> bool {
    f.unsupportive & facing.bit() != 0 || f.sail_facing.is_some_and(|d| facing.axis() == d.axis())
}

/// `SuperGlueEntity.isValidFace`: the faces of the block super glue holds on to, a `Dir::bit`
/// each.
pub fn glueable_faces(f: &Found) -> u8 {
    Dir::ALL
        .into_iter()
        .filter(|d| attached_towards(f, *d) || f.necessary && !not_supportive(f, *d))
        .fold(0, |acc, d| acc | d.bit())
}

/// `canStickTo` both ways, as vanilla pistons treat sticky blocks: slime and honey blocks stick
/// to any block but each other, and to nothing a piston only pushes. `Contraption.moveBlock` has
/// `a` take nothing brittle this way, and nothing by a face of either that pushes nothing; `b` is
/// `toward` of `a`.
pub(crate) fn sticks(a: &Found, b: &Found, toward: Dir) -> bool {
    let either = a.sticky.is_some() || b.sticky.is_some();
    let clash = matches!(
        (a.sticky, b.sticky),
        (Some(Sticky::Slime), Some(Sticky::Honey)) | (Some(Sticky::Honey), Some(Sticky::Slime))
    );
    either
        && !clash
        && !b.brittle
        && !a.push_only
        && !b.push_only
        && !not_supportive(a, toward)
        && !not_supportive(b, toward.opposite())
}

/// `BearingContraption.assemble` for a windmill bearing at `bearing` facing `facing`: the blocks
/// (offset from the bearing, state) and how many of them are sails. `at` reads the world: None
/// for air and a fluid (what else needn't move is found with `necessary` false).
pub fn gather_windmill(
    bearing: [i32; 3],
    facing: Dir,
    at: impl Fn([i32; 3]) -> Option<Found>,
) -> Result<Gathered, Refused> {
    gather_windmill_loaded(&Server::default(), bearing, facing, |_| Reach::Loaded, at)
}

/// [`gather_windmill`] with `chunk` saying whether a cell's chunk is loaded
/// (`Contraption.moveBlock` checks it before it reads the block).
pub fn gather_windmill_loaded(
    rules: &Server,
    bearing: [i32; 3],
    facing: Dir,
    chunk: impl Fn([i32; 3]) -> Reach,
    at: impl Fn([i32; 3]) -> Option<Found>,
) -> Result<Gathered, Refused> {
    let least = rules.minimum_windmill_sails as u32;
    gather_bearing_loaded(rules, bearing, facing, least, chunk, at)
}

/// `BearingContraption.assemble` for any bearing: a windmill needs `min_sails` (a mechanical
/// bearing none).
pub fn gather_bearing(
    bearing: [i32; 3],
    facing: Dir,
    min_sails: u32,
    at: impl Fn([i32; 3]) -> Option<Found>,
) -> Result<Gathered, Refused> {
    gather_bearing_loaded(
        &Server::default(),
        bearing,
        facing,
        min_sails,
        |_| Reach::Loaded,
        at,
    )
}

/// [`gather_bearing`] with the loads of [`gather_windmill_loaded`].
pub fn gather_bearing_loaded(
    rules: &Server,
    bearing: [i32; 3],
    facing: Dir,
    min_sails: u32,
    chunk: impl Fn([i32; 3]) -> Reach,
    at: impl Fn([i32; 3]) -> Option<Found>,
) -> Result<Gathered, Refused> {
    let start = add(bearing, facing.offset());
    let (blocks, sails) = gather_from_loaded(
        rules,
        start,
        bearing,
        Steadies::Bearing {
            facing,
            anchor: start,
        },
        |p| p == bearing,
        chunk,
        at,
    )?;
    if sails < min_sails {
        return Err(Refused::NotEnoughSails(sails));
    }
    if blocks.is_empty() {
        return Err(Refused::Empty);
    }
    Ok((blocks, sails))
}

/// `Contraption.searchMovedStructure` from `start` with no forced direction: the block there
/// and what holds on to it (slime, honey, sails in their plane, chassis), never a block `skip`
/// names (`isAnchoringBlockAt`, a clock's other hand); nothing from a brittle block. Offsets from
/// `origin`, and the sails.
pub fn gather_from(
    start: [i32; 3],
    origin: [i32; 3],
    skip: impl Fn([i32; 3]) -> bool,
    at: impl Fn([i32; 3]) -> Option<Found>,
) -> Result<Gathered, Refused> {
    gather_from_loaded(
        &Server::default(),
        start,
        origin,
        Steadies::Nothing,
        skip,
        |_| Reach::Loaded,
        at,
    )
}

/// [`gather_from`] with the loads of [`gather_windmill_loaded`], on a structure whose bearings do
/// as `steadies` says.
pub fn gather_from_loaded(
    rules: &Server,
    start: [i32; 3],
    origin: [i32; 3],
    steadies: Steadies,
    skip: impl Fn([i32; 3]) -> bool,
    chunk: impl Fn([i32; 3]) -> Reach,
    at: impl Fn([i32; 3]) -> Option<Found>,
) -> Result<Gathered, Refused> {
    let carrier = Carrier {
        origin,
        forced: None,
        pushes: false,
        steadies,
    };
    let brittle = matches!(chunk(start), Reach::Loaded) && at(start).is_some_and(|f| f.brittle);
    let starts = (!brittle).then_some(start);
    search_loaded(rules, starts, carrier, skip, chunk, at)
}

/// `GantryContraption.assemble` (`searchMovedStructure` from the carriage): the carriage and what
/// it brings along (`moveGantryPinion`), never the shaft it rides
/// on (`isAnchoringBlockAt`); a chassis reaches along the way it moves. Offsets from the carriage.
pub fn gather_gantry(
    carriage: [i32; 3],
    facing: Dir,
    moving: Dir,
    at: impl Fn([i32; 3]) -> Option<Found>,
) -> Result<Vec<([i32; 3], u32)>, Refused> {
    gather_gantry_loaded(
        &Server::default(),
        carriage,
        facing,
        moving,
        |_| Reach::Loaded,
        at,
    )
}

/// [`gather_gantry`] with the loads of [`gather_windmill_loaded`].
pub fn gather_gantry_loaded(
    rules: &Server,
    carriage: [i32; 3],
    facing: Dir,
    moving: Dir,
    chunk: impl Fn([i32; 3]) -> Reach,
    at: impl Fn([i32; 3]) -> Option<Found>,
) -> Result<Vec<([i32; 3], u32)>, Refused> {
    let shaft = add(carriage, facing.opposite().offset());
    let carrier = Carrier {
        origin: carriage,
        forced: Some(moving),
        pushes: false,
        steadies: Steadies::sliding(rules),
    };
    search_loaded(rules, [carriage], carrier, |p| p == shaft, chunk, at).map(|(blocks, _)| blocks)
}

/// What moves the structure a search gathers.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Carrier {
    /// The offsets are from here.
    pub origin: [i32; 3],
    /// The way a chassis reaches though it isn't glued there.
    pub forced: Option<Dir>,
    /// The block ahead in `forced` joins too unless the face pushes nothing
    /// (`Contraption.moveBlock`'s `forcedDirection`), and an unmovable one there refuses the move
    /// (a piston's push); otherwise `forced` only sets how a chassis reaches.
    pub pushes: bool,
    pub steadies: Steadies,
}

/// The breadth-first search every gather shares: from `starts`, each block `at` finds joins the
/// structure with what it brings along and the neighbours that hold on to it, never a block `skip`
/// names. Offsets from the carrier's origin, and the sails. `chunk` says whether a cell's chunk is
/// loaded, as `Contraption.moveBlock` asks before it reads the block there.
pub(crate) fn search_loaded(
    rules: &Server,
    starts: impl IntoIterator<Item = [i32; 3]>,
    carrier: Carrier,
    skip: impl Fn([i32; 3]) -> bool,
    chunk: impl Fn([i32; 3]) -> Reach,
    at: impl Fn([i32; 3]) -> Option<Found>,
) -> Result<Gathered, Refused> {
    let Carrier {
        origin,
        forced,
        pushes,
        steadies,
    } = carrier;
    let mut frontier: VecDeque<[i32; 3]> = starts.into_iter().collect();
    let mut visited: HashSet<[i32; 3]> = HashSet::new();
    let mut ropes: HashSet<[i32; 3]> = HashSet::new();
    let mut blocks = Vec::new();
    let mut sails = 0;
    while let Some(pos) = frontier.pop_front() {
        if !visited.insert(pos) {
            continue;
        }
        match chunk(pos) {
            Reach::Outside => continue,
            Reach::Unloaded => return Err(Refused::Unloaded(pos)),
            Reach::Loaded => {}
        }
        if skip(pos) {
            continue;
        }
        let Some(found) = at(pos) else {
            continue;
        };
        // `moveBlock`: what needn't move is passed over where it stands.
        if !found.necessary {
            continue;
        }
        if !found.movable {
            return Err(Refused::Unmovable(pos));
        }
        let chassis = found
            .chassis
            .into_iter()
            .flat_map(|c| chassis_reach(pos, c, forced, &at));
        let sticker = sticker_target(pos, &found);
        let part = match found.part {
            Some(part) => brings(pos, part, steadies, &at).ok_or(Refused::PistonMoving)?,
            None => Vec::new(),
        };
        for p in chassis
            .chain(sticker)
            .chain(belt_neighbours(pos, &found))
            .chain(part)
        {
            if !visited.contains(&p) && !skip(p) {
                frontier.push_back(p);
            }
        }
        if found.pulley == Some(RopePart::Pulley) {
            let (rope, under) = hanging(pos, rules.max_rope_length, &chunk, &at);
            for (p, state) in rope {
                if !visited.contains(&p) && ropes.insert(p) {
                    blocks.push((saturating_sub(p, origin), state));
                }
            }
            frontier.extend(under);
        }
        // "Cart assemblers attach themselves" to the block above.
        let below = add(pos, Dir::Down.offset());
        let assembler = |f: Found| f.part == Some(Part::CartAssembler);
        if !visited.contains(&below) && !skip(below) && at(below).is_some_and(assembler) {
            frontier.push_back(below);
        }
        for d in Dir::ALL {
            let next = add(pos, d.offset());
            if visited.contains(&next) || skip(next) {
                continue;
            }
            let Some(other) = at(next) else {
                continue;
            };
            let pushed = pushes && Some(d) == forced;
            // Asked of every neighbour, what needn't move included: ahead of a piston, an
            // unmovable block there refuses the move.
            if !other.movable {
                if pushed {
                    return Err(Refused::Unmovable(next));
                }
                continue;
            }
            if !other.necessary {
                continue;
            }
            if sticks(&found, &other, d)
                || attached_towards(&other, d.opposite())
                || glued_toward(&found, d)
                || (pushed && !not_supportive(&found, d))
            {
                frontier.push_back(next);
            }
        }
        if found.sail {
            sails += 1;
        }
        if !ropes.contains(&pos) {
            blocks.push((saturating_sub(pos, origin), found.state));
        }
        if blocks.len() > rules.max_blocks_moved as usize {
            return Err(Refused::TooLarge);
        }
    }
    Ok((blocks, sails))
}

/// `WindmillBearingBlockEntity.getGeneratedSpeed`: an rpm for each `windmillSailsPerRPM`, 1 to 16,
/// clockwise positive.
pub fn windmill_speed(sails: u32, sails_per_rpm: i32, clockwise: bool) -> f32 {
    let rpm = (sails / sails_per_rpm.max(1) as u32).clamp(1, 16) as f32;
    if clockwise { rpm } else { -rpm }
}

/// `StructureTransform`'s angle: the nearest quarter turn (`Math.round(angle / 90) × 90`, in
/// -90..270); none (0) for an angle that is not finite. The angle is held under a turn first
/// (`%` keeps its sign), so the rounding and `× 90` stay in `i32` for any `f32`.
pub fn quarter(angle: f32) -> i32 {
    if !angle.is_finite() {
        return 0;
    }
    let mut a = ((angle % 360.0 / 90.0 + 0.5).floor() as i32 * 90) % 360;
    if a < -90 {
        a += 360;
    }
    a
}

/// `StructureTransform.rotation.ordinal()`: how many `getClockWise(axis)` turns a facing takes.
pub fn clockwise_turns(quarter: i32) -> u8 {
    match quarter {
        -90 | 270 => 1,
        180 => 2,
        90 => 3,
        _ => 0,
    }
}

/// `StructureTransform.apply` for a `FaceAttachedHorizontalDirectionalBlock` about the level `axis`:
/// the face it hangs on and its `facing` after `turns` ([`clockwise_turns`]).
pub fn turned_face(
    mut face: crate::steam::Face,
    mut facing: crate::kinetics::Dir,
    axis: crate::kinetics::Axis,
    turns: u8,
) -> (crate::steam::Face, crate::kinetics::Dir) {
    use crate::kinetics::{Axis, Dir};
    use crate::steam::Face;
    if face == Face::Wall && facing.axis() == axis {
        return (face, facing);
    }
    let (forced, to_floor) = match axis {
        Axis::Z => (Dir::West, [Dir::West, Dir::North]),
        _ => (Dir::South, [Dir::East, Dir::South]),
    };
    for _ in 0..turns {
        let was = facing;
        facing = if face == Face::Ceiling {
            forced
        } else {
            forced.opposite()
        };
        face = match face {
            Face::Wall if to_floor.contains(&was) => Face::Floor,
            Face::Wall => Face::Ceiling,
            Face::Floor | Face::Ceiling => Face::Wall,
        };
    }
    (face, facing)
}

/// `VecHelper.rotate` by a quarter-turn angle about `axis`, exact for whole blocks.
pub fn rotate(v: [i32; 3], quarter: i32, axis: crate::kinetics::Axis) -> [i32; 3] {
    use crate::kinetics::Axis;
    let (s, c) = match quarter.rem_euclid(360) {
        90 => (1, 0),
        180 => (0, -1),
        270 => (-1, 0),
        _ => (0, 1),
    };
    // `c` and `s` are 0 or ±1: the products only overflow at `i32::MIN`, held at the ends.
    let mul = i32::saturating_mul;
    let [x, y, z] = v;
    match axis {
        Axis::X => [
            x,
            mul(y, c).saturating_sub(mul(z, s)),
            mul(z, c).saturating_add(mul(y, s)),
        ],
        Axis::Y => [
            mul(x, c).saturating_add(mul(z, s)),
            y,
            mul(z, c).saturating_sub(mul(x, s)),
        ],
        Axis::Z => [
            mul(x, c).saturating_sub(mul(y, s)),
            mul(y, c).saturating_add(mul(x, s)),
            z,
        ],
    }
}

/// `StructureTransform` as a moved block sees it: the quarter turns taking its offsets and
/// directions from where it was to where it went back (none for a structure that only slid).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transform {
    /// Column `i` is where unit vector `i` goes.
    m: [[i32; 3]; 3],
}

impl Transform {
    pub const NONE: Transform = Transform {
        m: [[1, 0, 0], [0, 1, 0], [0, 0, 1]],
    };

    /// The turn of `place` (offset in the structure to where it went back), from where it puts
    /// the three unit offsets; none when that is no quarter-turn rotation. A difference that
    /// leaves `i32` is held at its end, which no unit offset is.
    pub fn from_place(place: impl Fn([i32; 3]) -> [i32; 3]) -> Transform {
        let o = place([0; 3]);
        let col = |e: [i32; 3]| saturating_sub(place(e), o);
        let cols = [col([1, 0, 0]), col([0, 1, 0]), col([0, 0, 1])];
        let m = [0, 1, 2].map(|r| [0, 1, 2].map(|c| cols[c][r]));
        let unit = |v: [i32; 3]| v.iter().map(|x| i64::from(*x).abs()).sum::<i64>() == 1;
        let rows_unit = m.iter().all(|r| unit(*r));
        if !(cols.iter().all(|c| unit(*c)) && rows_unit) {
            return Transform::NONE;
        }
        // Every entry is 0 or ±1 now, so the determinant stays in `i32`.
        let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
        if det == 1 {
            Transform { m }
        } else {
            Transform::NONE
        }
    }

    /// Offset `v` turned, a component that leaves `i32` held at its end ([`Self::checked_vec`]
    /// refuses instead).
    pub fn vec(&self, v: [i32; 3]) -> [i32; 3] {
        let row = |r: &[i32; 3]| {
            r[0].saturating_mul(v[0])
                .saturating_add(r[1].saturating_mul(v[1]))
                .saturating_add(r[2].saturating_mul(v[2]))
        };
        [row(&self.m[0]), row(&self.m[1]), row(&self.m[2])]
    }

    /// Offset `v` turned, or none when a component overflows `i32`.
    pub fn checked_vec(&self, v: [i32; 3]) -> Option<[i32; 3]> {
        let row = |r: &[i32; 3]| {
            r[0].checked_mul(v[0])?
                .checked_add(r[1].checked_mul(v[1])?)?
                .checked_add(r[2].checked_mul(v[2])?)
        };
        Some([row(&self.m[0])?, row(&self.m[1])?, row(&self.m[2])?])
    }

    /// Vector `v` turned.
    pub fn way(&self, v: [f64; 3]) -> [f64; 3] {
        self.m
            .map(|r| (0..3).map(|i| f64::from(r[i]) * v[i]).sum::<f64>())
    }

    /// Direction `d` turned.
    pub fn dir(&self, d: crate::kinetics::Dir) -> crate::kinetics::Dir {
        let v = self.vec(d.offset());
        crate::kinetics::Dir::ALL
            .into_iter()
            .find(|x| x.offset() == v)
            .unwrap_or(d)
    }

    /// Whether it turns anything.
    pub fn turns(&self) -> bool {
        *self != Transform::NONE
    }

    /// The axis it turns about and by how much ([`rotate`]'s quarter, in degrees); none when it
    /// turns nothing (or is no single quarter turn about an axis).
    pub fn quarter_axis(&self) -> Option<(i32, crate::kinetics::Axis)> {
        use crate::kinetics::Axis;
        for axis in [Axis::X, Axis::Y, Axis::Z] {
            for quarter in [90, 180, 270] {
                let same = [[1, 0, 0], [0, 1, 0], [0, 0, 1]]
                    .into_iter()
                    .all(|e| self.vec(e) == rotate(e, quarter, axis));
                if same {
                    return Some((quarter, axis));
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_powered_shaft_is_captured_as_a_shaft() {
        use crate::Block;
        assert_eq!(captured(Block::PoweredShaft), Block::Shaft);
        assert_eq!(captured(Block::Cogwheel), Block::Cogwheel);
    }

    #[test]
    fn a_transform_is_the_turn_its_placement_makes() {
        use crate::kinetics::{Axis, Dir};
        let slid = Transform::from_place(|o| [o[0] + 3, o[1] - 2, o[2] + 7]);
        assert_eq!(slid, Transform::NONE);
        assert!(!slid.turns());
        let turned = Transform::from_place(|o| {
            let r = rotate(o, 90, Axis::Y);
            [r[0] + 10, r[1], r[2] - 4]
        });
        assert!(turned.turns());
        for d in Dir::ALL {
            let v = rotate(d.offset(), 90, Axis::Y);
            assert_eq!(turned.dir(d).offset(), v, "{d:?}");
        }
        assert_eq!(turned.dir(Dir::Up), Dir::Up);
        assert_eq!(turned.quarter_axis(), Some((90, Axis::Y)));
        assert_eq!(slid.quarter_axis(), None);
        // Not a rotation (a mirror): none.
        assert_eq!(
            Transform::from_place(|o| [-o[0], o[1], o[2]]),
            Transform::NONE
        );
    }

    #[test]
    fn checked_vec_matches_vec_and_refuses_overflow() {
        use crate::kinetics::Axis;
        let v = [3, -5, 7];
        for quarter in [90, 180, 270] {
            for axis in [Axis::X, Axis::Y, Axis::Z] {
                let t = Transform::from_place(|o| rotate(o, quarter, axis));
                assert_eq!(t.checked_vec(v), Some(t.vec(v)), "{quarter} {axis:?}");
            }
        }
        // Each turn negates one component: `i32::MIN` has no negation.
        let about_y = |quarter| Transform::from_place(move |o| rotate(o, quarter, Axis::Y));
        assert_eq!(about_y(90).checked_vec([i32::MIN, 0, 0]), None);
        assert_eq!(about_y(270).checked_vec([0, 0, i32::MIN]), None);
        assert_eq!(about_y(180).checked_vec([i32::MIN, 0, 0]), None);
        assert_eq!(about_y(180).checked_vec([0, 0, i32::MIN]), None);
        // A turn that negates nothing of it keeps it.
        assert_eq!(
            about_y(90).checked_vec([0, 0, i32::MIN]),
            Some([i32::MIN, 0, 0])
        );
        let corner = [i32::MIN, i32::MAX, i32::MIN];
        assert_eq!(Transform::NONE.checked_vec(corner), Some(corner));
    }

    #[test]
    fn a_stopped_bearing_snaps_to_the_nearest_quarter_turn() {
        use crate::kinetics::Axis;
        assert_eq!(
            (
                quarter(96.0),
                quarter(44.0),
                quarter(-100.0),
                quarter(200.0)
            ),
            (90, 0, -90, 180)
        );
        assert_eq!(
            (
                clockwise_turns(90),
                clockwise_turns(-90),
                clockwise_turns(180)
            ),
            (3, 1, 2)
        );
        // East of an up-facing bearing's anchor, a quarter turn about y goes north
        // (counterclockwise from above).
        assert_eq!(rotate([1, 0, 0], 90, Axis::Y), [0, 0, -1]);
        assert_eq!(rotate([0, 1, 0], 90, Axis::X), [0, 0, 1]);
        assert_eq!(rotate([2, 1, 0], 180, Axis::Z), [-2, -1, 0]);
    }

    #[test]
    fn a_chassis_carries_its_glued_end_and_its_linked_chassis() {
        use crate::kinetics::Axis;
        // A vertical chassis at the origin glued on top, a second one above it, stone above
        // both up to y 4, air at 5; another stone below (its bottom isn't glued).
        let chassis = Chassis {
            secondary: false,
            axis: Axis::Y,
            sticky_top: true,
            sticky_bottom: false,
            range: CHASSIS_RANGE,
            radial: None,
        };
        let at = |p: [i32; 3]| -> Option<Found> {
            if p[0] != 0 || p[2] != 0 || !(-1..=4).contains(&p[1]) {
                return None;
            }
            Some(Found {
                state: 1,
                sail_facing: None,
                sticky: None,
                movable: true,
                chassis: (p[1] == 0 || p[1] == 1).then_some(chassis),
                ..Default::default()
            })
        };
        let reach = chassis_reach([0, 0, 0], chassis, None, &at);
        // The chassis beside it is also the first block along its end: listed once.
        assert_eq!(reach, vec![[0, 1, 0], [0, 2, 0], [0, 3, 0], [0, 4, 0]]);
        // Moved down, its bottom end goes too.
        assert!(chassis_reach([0, 0, 0], chassis, Some(Dir::Down), &at).contains(&[0, -1, 0]));
        let range = Chassis {
            range: 2,
            ..chassis
        };
        assert!(!chassis_reach([0, 0, 0], range, None, &at).contains(&[0, 3, 0]));
    }

    #[test]
    fn a_chassis_holds_its_blocks_without_the_chassis_beside_it() {
        use crate::kinetics::Axis;
        // A chassis on x glued on top at the origin, one of its kind above it, stone along x.
        let chassis = Chassis {
            secondary: false,
            axis: Axis::X,
            sticky_top: true,
            sticky_bottom: false,
            range: 3,
            radial: None,
        };
        let at = |p: [i32; 3]| {
            let here = p[2] == 0 && (p[1] == 0 || p == [0, 1, 0]);
            here.then(|| Found {
                chassis: (p[0] == 0).then_some(chassis),
                ..Found::default()
            })
        };
        assert_eq!(
            chassis_included([0; 3], chassis, None, &at),
            [[1, 0, 0], [2, 0, 0], [3, 0, 0]]
        );
        assert!(chassis_reach([0; 3], chassis, None, &at).contains(&[0, 1, 0]));
    }

    #[test]
    fn a_group_is_the_chassis_of_one_kind_and_axis_beside_one_another() {
        use crate::kinetics::Axis;
        let joint = |radial, secondary, axis| Joint {
            radial,
            secondary,
            axis,
        };
        let linear = joint(false, false, Axis::X);
        let group = |cells: &[([i32; 3], Joint)]| {
            let mut g = chassis_group([0; 3], |p| {
                Some(cells.iter().find(|c| c.0 == p).map(|c| c.1))
            });
            g.sort_unstable();
            g
        };
        // Round a corner; not another kind, another axis or one a block away.
        assert_eq!(
            group(&[
                ([0, 0, 0], linear),
                ([0, 1, 0], linear),
                ([0, 1, 1], linear),
                ([1, 0, 0], joint(false, true, Axis::X)),
                ([0, 0, 1], joint(false, false, Axis::Z)),
                ([0, 3, 0], linear),
            ]),
            [[0, 0, 0], [0, 1, 0], [0, 1, 1]]
        );
        // Radial chassis join along their axis alone.
        let radial = joint(true, false, Axis::Y);
        assert_eq!(
            group(&[
                ([0, 0, 0], radial),
                ([0, 1, 0], radial),
                ([0, 2, 0], radial),
                ([1, 0, 0], radial),
            ]),
            [[0, 0, 0], [0, 1, 0], [0, 2, 0]]
        );
        assert!(chassis_group([0; 3], |_| Some(None)).is_empty());
    }

    #[test]
    fn a_radial_chassis_carries_its_glued_sides_within_its_radius() {
        use crate::kinetics::Axis;
        // A radial chassis on y glued on its east side; a 5x5 floor of stone around it at its
        // height and one stone above it; range 2.
        let chassis = Chassis {
            secondary: false,
            axis: Axis::Y,
            sticky_top: false,
            sticky_bottom: false,
            range: 2,
            radial: Some(Dir::East.bit()),
        };
        let at = |p: [i32; 3]| {
            let floor = p[1] == 0 && p[0].abs() <= 3 && p[2].abs() <= 3;
            (floor || p == [0, 1, 0]).then(|| Found {
                state: 1,
                movable: true,
                chassis: (p == [0, 0, 0]).then_some(chassis),
                ..Found::default()
            })
        };
        let reach = chassis_reach([0, 0, 0], chassis, None, &at);
        assert!(reach.contains(&[1, 0, 0]) && reach.contains(&[2, 0, 0]));
        // Through the plane round the chassis, within 2.5 of it.
        assert!(reach.contains(&[-2, 0, 0]) && reach.contains(&[1, 0, 2]));
        assert!(!reach.contains(&[2, 0, 2]), "2.83 away");
        assert!(!reach.contains(&[3, 0, 0]));
        assert!(!reach.contains(&[0, 1, 0]), "not along its axis");
        assert!(!reach.contains(&[0, 0, 0]));
        assert_eq!(radial_side(Axis::X, Dir::Up), Some("sticky_north"));
        assert_eq!(radial_side(Axis::Z, Dir::North), None);
    }

    fn sail() -> Found {
        Found {
            state: 7,
            sail: true,
            sail_facing: Some(Dir::North),
            sticky: None,
            movable: true,
            chassis: None,
            ..Default::default()
        }
    }

    #[test]
    fn sails_in_front_of_the_bearing_gather_in_their_plane() {
        // A bearing at the origin facing north; a cross of sails at z = -1 in the xy plane
        // (facing north), and a stone behind the plane that nothing holds.
        let at = |p: [i32; 3]| match p {
            [x, y, -1]
                if (x == 0 && (-4..=4).contains(&y)) || (y == 0 && (-4..=4).contains(&x)) =>
            {
                Some(sail())
            }
            [0, 0, -2] => Some(Found {
                state: 1,
                sail_facing: None,
                sticky: None,
                movable: true,
                chassis: None,
                ..Default::default()
            }),
            _ => None,
        };
        let (blocks, sails) = gather_windmill([0, 0, 0], Dir::North, at).unwrap();
        assert_eq!(sails, 17);
        assert_eq!(blocks.len(), 17, "the stone behind is not attached");
        assert!(blocks.iter().all(|(o, _)| o[2] == -1));
        assert_eq!(windmill_speed(sails, 8, true), 2.0);
        assert_eq!(windmill_speed(200, 8, false), -16.0);
        assert_eq!(windmill_speed(3, 8, true), 1.0);
    }

    #[test]
    fn a_cell_in_an_unloaded_chunk_refuses_the_structure() {
        // A block in an unloaded chunk the search reaches is refused, with its position; a
        // neighbour in one that no block holds on to is only read as air and left out.
        let stone = |p: [i32; 3]| (p == [0, 0, 0]).then_some(Found::default());
        assert_eq!(
            gather_from_loaded(
                &Server::default(),
                [0, 0, 0],
                [0, 0, 0],
                Steadies::Nothing,
                |_| false,
                |_| Reach::Unloaded,
                stone
            ),
            Err(Refused::Unloaded([0, 0, 0]))
        );
        let beside = |p: [i32; 3]| {
            if p == [0, 0, 1] {
                Reach::Unloaded
            } else {
                Reach::Loaded
            }
        };
        let (blocks, _) = gather_from_loaded(
            &Server::default(),
            [0, 0, 0],
            [0, 0, 0],
            Steadies::Nothing,
            |_| false,
            beside,
            stone,
        )
        .unwrap();
        assert_eq!(blocks, vec![([0, 0, 0], 0)]);
        // Above or below the world there is nothing, loaded or not (`isOutsideBuildHeight`).
        assert_eq!(
            gather_from_loaded(
                &Server::default(),
                [0, 0, 0],
                [0, 0, 0],
                Steadies::Nothing,
                |_| false,
                |_| Reach::Outside,
                stone
            ),
            Ok((vec![], 0))
        );
    }

    #[test]
    fn a_wool_block_counts_as_a_sail_and_holds_on_to_nothing() {
        // Glued wool at z = -1, with a wool block beside it that no glue holds.
        let wool = |glued| Found {
            state: 3,
            sail: true,
            glued,
            ..Default::default()
        };
        let at = |p: [i32; 3]| match p {
            [x @ 0..=15, 0, -1] => Some(wool(if x < 15 { Dir::East.bit() } else { 0 })),
            [0, 1, -1] => Some(wool(0)),
            _ => None,
        };
        let (blocks, sails) = gather_windmill([0, 0, 0], Dir::North, at).unwrap();
        assert_eq!((blocks.len(), sails), (16, 16));
        assert_eq!(windmill_speed(sails, 8, true), 2.0);
    }

    /// `Contraption.moveBlock`'s `canStick`: slime takes no block by a face of either that pushes
    /// nothing, and nothing brittle.
    #[test]
    fn slime_takes_nothing_brittle_nor_by_a_face_that_pushes_nothing() {
        let taken = |slime: Found, beside: Found| {
            let at = |p: [i32; 3]| match p {
                [0, 0, 0] => Some(Found {
                    sticky: Some(Sticky::Slime),
                    ..slime.clone()
                }),
                [1, 0, 0] => Some(beside.clone()),
                _ => None,
            };
            let gathered = gather_from_loaded(
                &Server::default(),
                [0, 0, 0],
                [0, 0, 0],
                Steadies::Nothing,
                |_| false,
                |_| Reach::Loaded,
                at,
            );
            gathered.unwrap().0.len() == 2
        };
        let plain = Found::default();
        let face = |dir: Dir| Found {
            unsupportive: dir.bit(),
            ..plain.clone()
        };
        assert!(taken(plain.clone(), plain.clone()));
        assert!(!taken(plain.clone(), face(Dir::West)));
        assert!(taken(plain.clone(), face(Dir::East)));
        assert!(!taken(face(Dir::East), plain.clone()));
        let sail = |facing| Found {
            sail_facing: Some(facing),
            ..plain.clone()
        };
        assert!(!taken(plain.clone(), sail(Dir::East)), "a sail's flat side");
        // A carpet beside it hangs on to the block under it alone.
        let carpet = Found {
            brittle: true,
            carpet: true,
            attached: Dir::Down.bit(),
            ..face(Dir::Up)
        };
        assert!(!taken(plain.clone(), carpet.clone()));
        let hangs_on = Found {
            attached: Dir::West.bit(),
            ..carpet.clone()
        };
        assert!(taken(plain.clone(), hangs_on));
    }

    /// `searchMovedStructure` doesn't begin with a brittle block, a carpet neither, though a bearing
    /// takes one that hangs on to what it does begin with.
    #[test]
    fn no_structure_begins_with_a_brittle_block() {
        let torch = Found {
            brittle: true,
            unsupportive: 0x3F,
            attached: Dir::Down.bit(),
            ..Found::default()
        };
        let carpet = Found {
            carpet: true,
            unsupportive: Dir::Up.bit(),
            ..torch.clone()
        };
        let bearing = |line: [Found; 2]| {
            let at = |p: [i32; 3]| match p {
                [0, y @ 1..=2, 0] => Some(line[y as usize - 1].clone()),
                _ => None,
            };
            gather_bearing([0; 3], Dir::Up, 0, at).map(|(blocks, _)| blocks.len())
        };
        let stone = Found::default;
        for brittle in [torch, carpet] {
            assert_eq!(bearing([brittle.clone(), stone()]), Err(Refused::Empty));
            assert_eq!(bearing([stone(), brittle]), Ok(2));
        }
        assert_eq!(bearing([stone(), stone()]), Ok(1));
    }

    /// `getIncludedBlockPositions`: a chassis' reach ends before what is brittle, a carpet too, and
    /// takes a block that pushes nothing with any face, but nothing past it.
    #[test]
    fn a_chassis_reaches_a_block_that_pushes_nothing_and_stops_before_a_brittle_one() {
        use crate::kinetics::Axis;
        let chassis = |radial: bool| Chassis {
            secondary: false,
            axis: if radial { Axis::Y } else { Axis::X },
            sticky_top: !radial,
            sticky_bottom: false,
            range: 3,
            radial: radial.then_some(Dir::East.bit()),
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
        for radial in [false, true] {
            let reach = |second: &Found| {
                let at = |p: [i32; 3]| match p {
                    [0 | 1 | 3, 0, 0] => Some(Found::default()),
                    [2, 0, 0] => Some(second.clone()),
                    _ => None,
                };
                chassis_included([0; 3], chassis(radial), None, &at)
            };
            assert_eq!(reach(&Found::default()).len(), 3, "{radial}");
            assert_eq!(reach(&mute), [[1, 0, 0], [2, 0, 0]], "{radial}");
            assert_eq!(reach(&brittle), [[1, 0, 0]], "{radial}");
            assert_eq!(reach(&carpet), [[1, 0, 0]], "{radial}");
        }
    }

    #[test]
    fn nothing_sticks_to_a_block_a_piston_only_pushes() {
        // Slime at the origin, stone east of it, a block a piston only pushes north of it.
        let at = |p: [i32; 3]| match p {
            [0, 0, 0] => Some(Found {
                state: 1,
                sticky: Some(Sticky::Slime),
                ..Default::default()
            }),
            [1, 0, 0] => Some(Found {
                state: 2,
                ..Default::default()
            }),
            [0, 0, -1] => Some(Found {
                state: 3,
                push_only: true,
                ..Default::default()
            }),
            _ => None,
        };
        let mut got = gather_from([0, 0, 0], [0, 0, 0], |_| false, at).unwrap().0;
        got.sort();
        assert_eq!(got, vec![([0, 0, 0], 1), ([1, 0, 0], 2)]);
    }

    #[test]
    fn too_few_sails_or_an_unmovable_block_refuse() {
        let few = |p: [i32; 3]| (p[2] == -1 && p[0] == 0 && (0..3).contains(&p[1])).then(sail);
        assert_eq!(
            gather_windmill([0, 0, 0], Dir::North, few),
            Err(Refused::NotEnoughSails(3))
        );
        let stuck = |p: [i32; 3]| {
            (p == [0, 0, -1]).then(|| Found {
                movable: false,
                chassis: None,
                ..sail()
            })
        };
        assert_eq!(
            gather_windmill([0, 0, 0], Dir::North, stuck),
            Err(Refused::Unmovable([0, 0, -1]))
        );
    }

    #[test]
    fn a_radial_chassis_takes_only_what_its_glued_side_reaches() {
        // A radial chassis on y at the origin glued north, stone north and south of it.
        let chassis = Chassis {
            secondary: false,
            axis: crate::kinetics::Axis::Y,
            sticky_top: false,
            sticky_bottom: false,
            range: 2,
            radial: Some(Dir::North.bit()),
        };
        let at = |p: [i32; 3]| match p {
            [0, 0, 0] => Some(Found {
                movable: true,
                chassis: Some(chassis),
                ..Default::default()
            }),
            [0, 0, -1] | [0, 0, 1] => Some(Found {
                movable: true,
                ..Default::default()
            }),
            _ => None,
        };
        assert_eq!(
            chassis_reach([0, 0, 0], chassis, None, &at),
            vec![[0, 0, -1]]
        );
    }

    const MAX: i32 = i32::MAX;
    const MIN: i32 = i32::MIN;

    #[test]
    fn a_quarter_of_an_angle_that_is_not_finite_or_is_huge_stays_in_range() {
        for angle in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN] {
            assert_eq!(quarter(angle), 0, "{angle}");
        }
        for angle in [
            f32::MAX,
            f32::MIN,
            1e10,
            -1e10,
            3.5e9,
            1e20,
            359.99,
            -359.99,
        ] {
            let q = quarter(angle);
            assert!((-90..=270).contains(&q) && q % 90 == 0, "{angle}: {q}");
        }
        // Whole turns away change nothing.
        assert_eq!((quarter(720.0 + 96.0), quarter(-720.0 - 100.0)), (90, -90));
    }

    #[test]
    fn rotating_and_transforming_at_the_edges_of_i32_holds_at_the_ends() {
        use crate::kinetics::Axis;
        assert_eq!(rotate([MIN, MIN, MIN], 90, Axis::Y), [MIN, MIN, MAX]);
        assert_eq!(rotate([0, MIN, MAX], 180, Axis::X), [0, MAX, -MAX]);
        assert_eq!(rotate([MIN, MAX, 5], 270, Axis::Z), [MAX, MAX, 5]);
        assert_eq!(rotate([MIN, MIN, MIN], 0, Axis::Z), [MIN, MIN, MIN]);
        // A difference that overflows is no unit offset: no turn, and no panic.
        let wide = Transform::from_place(|o| if o == [0; 3] { [MIN; 3] } else { [MAX; 3] });
        assert_eq!(wide, Transform::NONE);
        let unmoved = Transform::from_place(|_| [MAX, MIN, MAX]);
        assert_eq!(unmoved, Transform::NONE);
        // A turn placed at the edge is still that turn.
        let turned = Transform::from_place(|o| {
            crate::pos::saturating_add(rotate(o, 90, Axis::Y), [MIN, 0, 0])
        });
        assert_eq!(turned, Transform::from_place(|o| rotate(o, 90, Axis::Y)));
        assert_eq!(turned.quarter_axis(), Some((90, Axis::Y)));
        // `vec` agrees with `rotate` there, and holds at the ends rather than wrapping.
        assert_eq!(turned.vec([MIN, MIN, MIN]), [MIN, MIN, MAX]);
        let flip = Transform::from_place(|o| rotate(o, 180, Axis::Z));
        assert_eq!(flip.vec([MIN, MAX, MIN]), [MAX, -MAX, MIN]);
        assert_eq!(Transform::NONE.vec([MIN, MAX, MIN]), [MIN, MAX, MIN]);
    }

    #[test]
    fn chassis_reach_lists_each_block_once() {
        use crate::kinetics::Axis;
        // A radial chassis glued east and west: both sides reach the same floor.
        let radial = Chassis {
            secondary: false,
            axis: Axis::Y,
            sticky_top: false,
            sticky_bottom: false,
            range: 2,
            radial: Some(Dir::East.bit() | Dir::West.bit()),
        };
        let at = |p: [i32; 3]| {
            let floor = p[1] == 0 && p[0].abs() <= 3 && p[2].abs() <= 3;
            floor.then(|| Found {
                movable: true,
                chassis: (p == [0, 0, 0]).then_some(radial),
                ..Found::default()
            })
        };
        let reach = chassis_reach([0, 0, 0], radial, None, &at);
        let set: HashSet<_> = reach.iter().collect();
        assert_eq!(set.len(), reach.len());
        assert!(reach.contains(&[2, 0, 0]) && reach.contains(&[-2, 0, 0]));
        // A linear chassis glued both ends, another chassis of its kind beside it.
        let linear = Chassis {
            radial: None,
            sticky_top: true,
            sticky_bottom: true,
            ..radial
        };
        let column = |p: [i32; 3]| {
            (p[0] == 0 && p[2] == 0 && (-2..=2).contains(&p[1])).then(|| Found {
                movable: true,
                chassis: (p[1] == 0 || p[1] == 1).then_some(linear),
                ..Found::default()
            })
        };
        let reach = chassis_reach([0, 0, 0], linear, None, &column);
        assert_eq!(reach, vec![[0, 1, 0], [0, 2, 0], [0, -1, 0], [0, -2, 0]]);
    }

    #[test]
    fn chassis_reach_at_the_edge_of_the_world_does_not_overflow() {
        use crate::kinetics::Axis;
        // A linear chassis on x at the positive edge, glued at both ends: the end past the edge
        // reaches nothing, and the chassis is not its own neighbour.
        let linear = Chassis {
            secondary: false,
            axis: Axis::X,
            sticky_top: true,
            sticky_bottom: true,
            range: CHASSIS_RANGE,
            radial: None,
        };
        let high = [MAX, 0, 0];
        let at = |p: [i32; 3]| {
            (p[1] == 0 && p[2] == 0 && p[0] >= MAX - 3).then(|| Found {
                movable: true,
                chassis: (p == high).then_some(linear),
                ..Found::default()
            })
        };
        assert_eq!(
            chassis_reach(high, linear, None, &at),
            vec![[MAX - 1, 0, 0], [MAX - 2, 0, 0], [MAX - 3, 0, 0]]
        );
        // The same at the negative edge.
        let low = [MIN, 0, 0];
        let at = |p: [i32; 3]| {
            (p[1] == 0 && p[2] == 0 && p[0] <= MIN + 3).then(|| Found {
                movable: true,
                chassis: (p == low).then_some(linear),
                ..Found::default()
            })
        };
        assert_eq!(
            chassis_reach(low, linear, None, &at),
            vec![[MIN + 1, 0, 0], [MIN + 2, 0, 0], [MIN + 3, 0, 0]]
        );
        // A radial chassis at the edge: its own side is the chassis itself, not a block to take.
        let radial = Chassis {
            radial: Some(Dir::West.bit() | Dir::East.bit()),
            axis: Axis::Y,
            range: 2,
            ..linear
        };
        let at = |p: [i32; 3]| {
            (p[1] == 0 && p[2] == 0 && p[0] >= MAX - 3).then(|| Found {
                movable: true,
                chassis: (p == high).then_some(radial),
                ..Found::default()
            })
        };
        assert_eq!(
            chassis_reach(high, radial, None, &at),
            vec![[MAX - 1, 0, 0], [MAX - 2, 0, 0]]
        );
    }

    #[test]
    fn a_wide_radial_reach_squares_its_distances_without_overflow() {
        use crate::kinetics::Axis;
        // 50,000 blocks along x: a distance of 46,341 squares past `i32`.
        let radial = Chassis {
            secondary: false,
            axis: Axis::Y,
            sticky_top: false,
            sticky_bottom: false,
            range: 100_000,
            radial: Some(Dir::East.bit()),
        };
        let at = |p: [i32; 3]| {
            (p[1] == 0 && p[2] == 0 && (0..=50_000).contains(&p[0])).then(|| Found {
                movable: true,
                chassis: (p == [0, 0, 0]).then_some(radial),
                ..Found::default()
            })
        };
        let reach = chassis_reach([0, 0, 0], radial, None, &at);
        assert_eq!(reach.len(), 50_000);
        assert_eq!(reach.last(), Some(&[50_000, 0, 0]));
    }

    /// A block that is `part` to the rules for what a block brings along.
    fn a(part: Part) -> Found {
        Found {
            part: Some(part),
            ..Found::default()
        }
    }

    /// The x of the blocks of a line along it that come with the one at 0 of a structure whose
    /// bearings do as `steadies` says.
    fn line(
        cells: &[(i32, Found)],
        steadies: Steadies,
    ) -> Result<std::collections::BTreeSet<i32>, Refused> {
        let at = |p: [i32; 3]| {
            let cell = cells.iter().find(|(x, _)| p == [*x, 0, 0]);
            cell.map(|(_, f)| f.clone())
        };
        let loaded = |_| Reach::Loaded;
        let (blocks, _) = gather_from_loaded(
            &Server::default(),
            [0; 3],
            [0; 3],
            steadies,
            |_| false,
            loaded,
            at,
        )?;
        Ok(blocks.into_iter().map(|(p, _)| p[0]).collect())
    }

    fn assert_line(cells: &[(i32, Part)], taken: &[i32]) {
        let cells: Vec<_> = cells.iter().map(|(x, part)| (*x, a(*part))).collect();
        let got = line(&cells, Steadies::Nothing).unwrap();
        assert_eq!(got, taken.iter().copied().collect(), "{cells:?}");
    }

    const fn piston(facing: Dir, state: PistonState, sticky: bool) -> Part {
        Part::Piston {
            facing,
            state,
            sticky,
        }
    }

    const fn head(facing: Dir, sticky: bool) -> Part {
        Part::Head { facing, sticky }
    }

    #[test]
    fn a_piston_takes_its_poles_and_a_sticky_one_the_block_in_front() {
        use PistonState::Retracted;
        let pole = Part::Pole(Axis::X);
        let stone = Part::MechanicalBearing(Dir::Up);
        let plain = piston(Dir::East, Retracted, false);
        assert_line(
            &[(0, plain), (-1, pole), (-2, pole), (1, stone)],
            &[0, -1, -2],
        );
        let sticky = piston(Dir::East, Retracted, true);
        assert_line(&[(0, sticky), (-1, pole), (1, stone)], &[0, -1, 1]);
        // A pole across it, or one in front of it, isn't its own.
        assert_line(&[(0, plain), (-1, Part::Pole(Axis::Y)), (1, pole)], &[0]);
    }

    #[test]
    fn an_extended_piston_takes_its_poles_and_head_and_a_moving_one_refuses() {
        use PistonState::{Extended, Moving};
        let pole = Part::Pole(Axis::X);
        let stone = Part::MechanicalBearing(Dir::Up);
        let out = piston(Dir::East, Extended, false);
        let cells = |sticky| {
            [
                (0, out),
                (1, pole),
                (2, head(Dir::East, sticky)),
                (3, stone),
            ]
        };
        assert_line(&cells(false), &[0, 1, 2]);
        assert_line(&cells(true), &[0, 1, 2, 3]);
        let moving = [(0, a(piston(Dir::East, Moving, false)))];
        assert_eq!(line(&moving, Steadies::Nothing), Err(Refused::PistonMoving));
    }

    #[test]
    fn a_pole_takes_the_line_it_is_part_of() {
        use PistonState::{Extended, Retracted};
        let pole = Part::Pole(Axis::X);
        // Behind a piston, and between one and its head.
        let retracted = piston(Dir::East, Retracted, false);
        let extended = piston(Dir::East, Extended, false);
        assert_line(&[(0, pole), (1, retracted)], &[0, 1]);
        let h = head(Dir::East, false);
        assert_line(&[(0, pole), (-1, extended), (1, h)], &[0, -1, 1]);
        // In front of one that isn't out, and beside parts of another axis.
        assert_line(&[(0, pole), (-1, retracted)], &[0]);
        let across = [
            (0, pole),
            (-1, Part::Pole(Axis::Y)),
            (1, head(Dir::Up, false)),
        ];
        assert_line(&across, &[0]);
    }

    #[test]
    fn a_head_takes_what_is_behind_it_and_a_sticky_one_what_is_in_front() {
        use PistonState::{Extended, Retracted};
        let stone = Part::MechanicalBearing(Dir::Up);
        let h = head(Dir::East, false);
        assert_line(&[(0, h), (-1, Part::Pole(Axis::X)), (1, stone)], &[0, -1]);
        assert_line(&[(0, head(Dir::East, true)), (1, stone)], &[0, 1]);
        let behind = |facing, state| [(0, h), (-1, piston(facing, state, false))];
        assert_line(&behind(Dir::East, Extended), &[0, -1]);
        assert_line(&behind(Dir::East, Retracted), &[0]);
        assert_line(&behind(Dir::West, Extended), &[0]);
    }

    #[test]
    fn a_gantry_carriage_takes_what_it_carries_and_the_shafts_at_its_pinion() {
        let carriage = |facing| Part::GantryCarriage {
            facing,
            pinion: Axis::X,
        };
        let east = Part::GantryShaft(Dir::East);
        let up = Part::GantryShaft(Dir::Up);
        assert_line(&[(0, carriage(Dir::Up)), (-1, east), (1, up)], &[0, -1]);
        assert_eq!(
            taken(|p| match p {
                [0, 0, 0] => Some(a(carriage(Dir::Up))),
                [0, 1, 0] => Some(solid(0)),
                // The shaft it rides on is another's.
                [0, -1, 0] => Some(a(Part::GantryShaft(Dir::South))),
                _ => None,
            })
            .unwrap()
            .len(),
            2
        );
    }

    #[test]
    fn a_gantry_shaft_takes_its_line_and_the_carriages_on_it() {
        let shaft = |facing| Part::GantryShaft(facing);
        let carriage = |facing| Part::GantryCarriage {
            facing,
            pinion: Axis::Z,
        };
        let east = shaft(Dir::East);
        assert_line(
            &[(0, east), (1, east), (2, east), (-1, shaft(Dir::West))],
            &[0, 1, 2],
        );
        // Side by side, two lines stay two.
        assert_line(&[(0, shaft(Dir::Up)), (1, shaft(Dir::Up))], &[0]);
        let up = shaft(Dir::Up);
        assert_line(&[(0, up), (1, carriage(Dir::East))], &[0, 1]);
        assert_line(&[(0, up), (1, carriage(Dir::West))], &[0]);
    }

    #[test]
    fn a_bearing_takes_the_block_in_front_of_it_unless_it_is_steadied() {
        let stone = |x| (x, solid(0));
        let both = std::collections::BTreeSet::from([0, 1]);
        let alone = std::collections::BTreeSet::from([0]);
        let windmill = [(0, a(Part::WindmillBearing(Dir::East))), stone(1)];
        let bearing = [(0, a(Part::MechanicalBearing(Dir::East))), stone(1)];
        let turned = |facing, x| Steadies::Bearing {
            facing,
            anchor: [x, 0, 0],
        };
        let clock = |x| Steadies::Clock {
            facing: Dir::East,
            anchor: [x, 0, 0],
        };
        for steadies in [
            Steadies::Nothing,
            Steadies::Everything,
            turned(Dir::East, 5),
        ] {
            assert_eq!(line(&windmill, steadies), Ok(both.clone()), "{steadies:?}");
        }
        for (steadies, taken) in [
            (Steadies::Nothing, &both),
            (Steadies::Everything, &alone),
            (turned(Dir::Up, 5), &both),
            (turned(Dir::West, 5), &alone),
            (turned(Dir::East, 0), &alone),
            // Face to face with the bearing that turns it.
            (turned(Dir::West, 0), &both),
            (clock(5), &alone),
            (clock(0), &both),
            (clock(1), &both),
        ] {
            assert_eq!(line(&bearing, steadies).as_ref(), Ok(taken), "{steadies:?}");
        }
    }

    #[test]
    fn carts_bearings_and_clocks_steady_the_bearings_on_them() {
        let takes = |bearing: [i32; 3], way: Dir| {
            let load = add(bearing, way.offset());
            let at = |p: [i32; 3]| match p {
                _ if p == bearing => Some(a(Part::MechanicalBearing(way))),
                _ if p == load => Some(solid(0)),
                [0, 1, 0] => Some(Found {
                    sticky: Some(Sticky::Slime),
                    ..solid(0)
                }),
                _ => None,
            };
            let has = |blocks: &[([i32; 3], u32)]| blocks.iter().any(|(p, _)| *p == load);
            let cart = crate::cart::gather(&crate::config::Server::default(), [0; 3], 9, at)
                .unwrap()
                .unwrap();
            let (turned, _) = gather_bearing([0; 3], Dir::Up, 0, at).unwrap();
            let clock = crate::clock::gather([0; 3], Dir::Up, at).unwrap().unwrap();
            [has(&cart), has(&turned), has(&clock.hour)]
        };
        assert_eq!(takes([1, 1, 0], Dir::Up), [false; 3]);
        assert_eq!(takes([1, 1, 0], Dir::East), [false, true, true]);
        // The block the hand starts from isn't steadied, the one a bearing turns is.
        assert_eq!(takes([0, 1, 0], Dir::Up), [false, false, true]);
    }

    #[test]
    fn what_only_slides_takes_what_the_bearings_on_it_hold() {
        let at = |p: [i32; 3]| match p {
            [0, 0, 0] => Some(Found {
                sticky: Some(Sticky::Slime),
                ..solid(0)
            }),
            [0, 0, 1] => Some(a(Part::MechanicalBearing(Dir::East))),
            [1, 0, 1] => Some(solid(0)),
            _ => None,
        };
        let (start, east, loaded) = ([0; 3], Dir::East, |_| Reach::Loaded);
        for (carrier, blocks) in [
            ("pulley", crate::pulley::gather(start, 1, at)),
            (
                "piston",
                crate::piston::gather_piston(start, east, false, false, &[], at),
            ),
            (
                "gantry",
                gather_gantry_loaded(&Server::default(), start, Dir::Up, east, loaded, at),
            ),
        ] {
            assert!(blocks.unwrap().contains(&([1, 0, 1], 3)), "{carrier}");
        }
    }

    #[test]
    fn half_a_chest_takes_the_other_and_a_bogey_the_blocks_at_its_ends() {
        let chest = [(0, Part::Chest(Dir::East)), (1, Part::Chest(Dir::West))];
        assert_line(&chest, &[0, 1]);
        let stone = Part::MechanicalBearing(Dir::Up);
        let bogey = |axis| [(0, Part::Bogey(axis)), (1, stone), (-1, stone)];
        assert_line(&bogey(Axis::X), &[0, 1, -1]);
        assert_line(&bogey(Axis::Z), &[0]);
    }

    fn solid(glued: u8) -> Found {
        Found {
            state: 3,
            movable: true,
            glued,
            ..Found::default()
        }
    }

    fn part(state: u32, pulley: RopePart) -> Found {
        Found {
            state,
            movable: !pulley.is_rope(),
            pulley: Some(pulley),
            ..Found::default()
        }
    }

    /// A pulley at y 0 over `rope` cells of rope, the last a magnet, and what `under` is there.
    fn hung(rope: i32, under: Option<Found>) -> impl Fn([i32; 3]) -> Option<Found> {
        move |p| match p {
            [0, 0, 0] => Some(part(1, RopePart::Pulley)),
            [0, y, 0] if y == -rope && rope > 0 => Some(part(4, RopePart::Magnet)),
            [0, y, 0] if y < 0 && y > -rope => Some(part(2, RopePart::Rope)),
            [0, y, 0] if y == -rope - 1 => under.clone(),
            _ => None,
        }
    }

    fn taken(at: impl Fn([i32; 3]) -> Option<Found>) -> Result<Vec<([i32; 3], u32)>, Refused> {
        let mut blocks = gather_from([0; 3], [0; 3], |_| false, at)?.0;
        blocks.sort_by_key(|(p, _)| std::cmp::Reverse(*p));
        Ok(blocks)
    }

    #[test]
    fn a_pulley_takes_its_rope_and_the_block_under_it() {
        assert_eq!(
            taken(hung(3, Some(solid(0)))),
            Ok(vec![
                ([0, 0, 0], 1),
                ([0, -1, 0], 2),
                ([0, -2, 0], 2),
                ([0, -3, 0], 4),
                ([0, -4, 0], 3),
            ])
        );
        let bare = vec![([0, 0, 0], 1), ([0, -1, 0], 4)];
        assert_eq!(taken(hung(1, None)), Ok(bare));
        // Wound up: the block under the pulley itself.
        let wound_up = vec![([0, 0, 0], 1), ([0, -1, 0], 3)];
        assert_eq!(taken(hung(0, Some(solid(0)))), Ok(wound_up));
        // One that can't move keeps the whole structure there.
        let fixed = Found {
            movable: false,
            ..solid(0)
        };
        assert_eq!(
            taken(hung(3, Some(fixed))),
            Err(Refused::Unmovable([0, -4, 0]))
        );
    }

    #[test]
    fn a_pulley_takes_one_cell_more_than_the_longest_rope() {
        for (rope, cells) in [(384, 386), (385, 386), (386, 386)] {
            let got = taken(hung(rope, Some(solid(0)))).unwrap();
            assert_eq!(got.len(), cells, "{rope}");
            let under = got.iter().any(|(_, s)| *s == 3);
            assert_eq!(under, rope == 384, "{rope}");
        }
    }

    #[test]
    fn what_holds_on_to_a_rope_stays() {
        // Glued stone beside the rope, and a second pulley's rope beside this one's.
        let column = hung(3, None);
        let at = |p: [i32; 3]| match p {
            [1, -2, 0] => Some(solid(0x3F)),
            [-1, -2, 0] => Some(part(2, RopePart::Rope)),
            _ => column(p).map(|f| Found { glued: 0x3F, ..f }),
        };
        assert_eq!(taken(at).unwrap().len(), 4);
    }

    #[test]
    fn a_rope_that_may_move_is_taken_once() {
        // Glued to each other, the search comes by each rope again; from under it, first.
        let column = hung(3, None);
        let at = |p| {
            column(p).map(|f| Found {
                movable: true,
                glued: 0x3F,
                ..f
            })
        };
        assert_eq!(taken(at).unwrap().len(), 4);
        let (from_below, _) = gather_from([0, -3, 0], [0; 3], |_| false, at).unwrap();
        assert_eq!(from_below.len(), 4);
    }

    #[test]
    fn a_rope_out_of_the_loaded_world_ends_the_walk() {
        for end in [Reach::Unloaded, Reach::Outside] {
            let chunk = |p: [i32; 3]| if p[1] < -2 { end } else { Reach::Loaded };
            let at = hung(5, Some(solid(0)));
            let got = gather_from_loaded(
                &Server::default(),
                [0; 3],
                [0; 3],
                Steadies::Nothing,
                |_| false,
                chunk,
                at,
            )
            .unwrap();
            assert_eq!(got.0.len(), 3, "{end:?}");
        }
    }

    #[test]
    fn gather_from_follows_glue_and_stops_at_what_it_skips() {
        // A line of glued stone along x from 0 to 4; the block at 3 is skipped.
        let line =
            |p: [i32; 3]| (p[1] == 0 && p[2] == 0 && (0..=4).contains(&p[0])).then(|| solid(0x3F));
        let (blocks, sails) = gather_from([0, 0, 0], [0, 0, 0], |p| p == [3, 0, 0], line).unwrap();
        assert_eq!(sails, 0);
        let offsets: Vec<_> = blocks.iter().map(|(o, _)| *o).collect();
        assert_eq!(offsets, vec![[0, 0, 0], [1, 0, 0], [2, 0, 0]]);
        // Offsets are from the origin.
        let (blocks, _) = gather_from([1, 0, 0], [-1, 0, 0], |_| false, line).unwrap();
        assert_eq!(blocks.first(), Some(&([2, 0, 0], 3)));
        // Past `MAX_BLOCKS` is too large.
        let long = |p: [i32; 3]| (p[1] == 0 && p[2] == 0 && p[0] >= 0).then(|| solid(0x3F));
        assert_eq!(
            gather_from([0, 0, 0], [0, 0, 0], |_| false, long),
            Err(Refused::TooLarge)
        );
        // An unmovable block in the way refuses.
        let stuck = |p: [i32; 3]| {
            (p == [0, 0, 0]).then(|| Found {
                movable: false,
                ..solid(0)
            })
        };
        assert_eq!(
            gather_from([0, 0, 0], [0, 0, 0], |_| false, stuck),
            Err(Refused::Unmovable([0, 0, 0]))
        );
    }

    #[test]
    fn gather_from_offsets_hold_at_the_edge_of_the_world() {
        let at = |p: [i32; 3]| (p == [MAX, 0, 0]).then(|| solid(0));
        let (blocks, _) = gather_from([MAX, 0, 0], [MIN, 0, 0], |_| false, at).unwrap();
        assert_eq!(blocks, vec![([MAX, 0, 0], 3)]);
    }

    #[test]
    fn a_gantry_takes_the_carriage_and_what_is_in_front_but_not_its_shaft() {
        // A carriage at the origin on a shaft below it, stone glued above it and above that.
        let at =
            |p: [i32; 3]| (p[0] == 0 && p[2] == 0 && (-1..=2).contains(&p[1])).then(|| solid(0x3F));
        let mut blocks = gather_gantry([0, 0, 0], Dir::Up, Dir::Up, at).unwrap();
        blocks.sort();
        let offsets: Vec<_> = blocks.iter().map(|(o, _)| *o).collect();
        assert_eq!(offsets, vec![[0, 0, 0], [0, 1, 0], [0, 2, 0]]);
        // An unmovable block in front of the carriage refuses.
        let stuck = |p: [i32; 3]| match p {
            [0, 0, 0] => Some(a(Part::GantryCarriage {
                facing: Dir::Up,
                pinion: Axis::X,
            })),
            [0, 1, 0] => Some(Found {
                movable: false,
                ..solid(0)
            }),
            _ => None,
        };
        assert_eq!(
            gather_gantry([0, 0, 0], Dir::Up, Dir::Up, stuck),
            Err(Refused::Unmovable([0, 1, 0]))
        );
    }
    /// [`search_loaded`] pushed `forced` from `start`, never taking `exclude`.
    fn push(
        start: [i32; 3],
        forced: Dir,
        exclude: &[[i32; 3]],
        at: impl Fn([i32; 3]) -> Option<Found>,
    ) -> Result<Vec<([i32; 3], u32)>, Refused> {
        let carrier = Carrier {
            origin: start,
            forced: Some(forced),
            pushes: true,
            steadies: Steadies::Nothing,
        };
        let skip = |p| exclude.contains(&p);
        search_loaded(
            &Server::default(),
            [start],
            carrier,
            skip,
            |_| Reach::Loaded,
            at,
        )
        .map(|g| g.0)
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
        let mut got = push([1, 0, 0], Dir::East, &[], at).unwrap();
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
            push([1, 0, 0], Dir::East, &[], stuck),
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
            push([1, 0, 0], Dir::East, &[], at),
            Err(Refused::Unmovable([3, 0, 0]))
        );
        // The block at x 2 is not the structure's (the piston's own pole): not taken, and the
        // push stops there.
        assert_eq!(
            push([1, 0, 0], Dir::East, &[[2, 0, 0]], at),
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
            push([1, 0, 0], Dir::East, &[], at),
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
            push([1, 0, 0], Dir::East, &[], airlike),
            Ok(vec![([0, 0, 0], 1)])
        );
    }

    /// Wherever it turns to, it still hangs on the block it hung on.
    #[test]
    fn what_hangs_on_a_face_hangs_on_the_turned_one() {
        use crate::kinetics::{Axis, Dir};
        use crate::steam::{Face, connected_direction};
        for axis in [Axis::X, Axis::Z] {
            for face in [Face::Floor, Face::Wall, Face::Ceiling] {
                for facing in [Dir::North, Dir::East, Dir::South, Dir::West] {
                    for angle in [0, 90, 180, 270] {
                        let (f, d) = turned_face(face, facing, axis, clockwise_turns(angle));
                        let away = connected_direction(face, facing).offset();
                        assert_eq!(
                            connected_direction(f, d).offset(),
                            rotate(away, angle, axis),
                            "{face:?} {facing:?} {axis:?} {angle}"
                        );
                    }
                }
            }
        }
    }
}
