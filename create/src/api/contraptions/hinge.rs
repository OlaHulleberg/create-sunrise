//! Addon hinges: an addon's block that holds the structure in front of it as Create's mechanical
//! bearing does (`MechanicalBearingBlockEntity` as an `IControlContraption`, its
//! `BearingContraption`), and turns it where and as fast as the addon asks. A turret, a crane
//! or a motor set to an angle is the addon's own rules on top: when to assemble, which angle to
//! head for and when to let go.
//!
//! Register the block on both sides in `Hooks::register`, after declaring its block entity type
//! ([`register`]). On the server, [`assemble`] gathers the structure in front of the block,
//! exactly as a mechanical bearing does; [`turn_to`] turns it toward an angle at a speed, and
//! holds it there; [`disassemble`] puts it back into the world; [`state`] reads whether the
//! block holds one, its angle now and whether an actor stalls it.
//!
//! Create keeps the structure: it saves it with the block entity (under `HingeContraption`),
//! draws it on clients, runs its actors and storage, lets players stand, sit and click on it, and
//! lands it when the block goes. A turn is sent to clients once, as a speed and the degrees left to
//! turn: they turn the structure smoothly by themselves and stop where it stops. The block may also
//! be a kinetic part of Create's networks ([`crate::api::kinetics::register_part`]), as Create's
//! own bearing is.
//!
//! Call [`assemble`] and [`disassemble`] from the level's own tick, as the block entity's ticker
//! is: in a level the server is not ticking then, the game writes no block.

use crate::platform::{
    BlockEntityPartError, BlockEntityTypeKey, Compound, Direction, LevelRef, Registrar, ServerHost,
};

/// What a hinge block holds now, as the server keeps it ([`state`]).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct HingeState {
    /// Whether the block holds an assembled structure.
    pub assembled: bool,
    /// The structure's angle now in degrees, in `(-180, 180]`, about the axis of the facing it
    /// was assembled with, as Create's mechanical bearing measures it (the same angle whichever
    /// way along the axis the block faces). `0` while nothing is assembled.
    pub angle: f32,
    /// Whether an actor on the structure stalls it (`isStalled`): it stands still until the
    /// actor lets go, then goes on turning toward its target. `false` while nothing is
    /// assembled.
    pub stalled: bool,
}

/// Why [`register`] refused a block.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegisterError {
    /// The block id is not a namespaced id of lowercase letters, digits and `_-.` (and `/` in
    /// its path), as `mymod:turret`.
    InvalidId { block: String },
    /// The block id is in a namespace whose blocks Create or the game already decide
    /// (`create:`, `minecraft:`).
    ReservedNamespace { block: String },
    /// The block or its block entity type acts as one of Create's blocks
    /// ([`crate::api::blocks::acts_as`]).
    ActsAsCreate { block: String },
    /// The block already has an addon role its block entity can't share with a hinge (a
    /// kinetic forwarder, which has no block entity, a rope or magnet, a pole, a Redstone Link,
    /// a railway edge point, bogey or track material, or a settings widget), or its block entity
    /// type is attached to one. A kinetic part ([`crate::api::kinetics::register_part`]) is not
    /// one: a block may be both.
    ConflictingRole { block: String },
    /// The game refused Create's part on the block entity type.
    BlockEntityPart(BlockEntityPartError),
}

impl std::fmt::Display for RegisterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { block } => write!(f, "`{block}` is not a namespaced block id"),
            Self::ReservedNamespace { block } => write!(
                f,
                "`{block}` is in a namespace another mod can't register hinges in"
            ),
            Self::ActsAsCreate { block } => write!(
                f,
                "`{block}` or its block entity type acts as one of Create's blocks"
            ),
            Self::ConflictingRole { block } => {
                write!(f, "`{block}` already has an addon role a hinge can't share")
            }
            Self::BlockEntityPart(e) => write!(
                f,
                "Create's hinge part on the block entity type was refused: {e}"
            ),
        }
    }
}

impl std::error::Error for RegisterError {}

/// Why Create refused to gather the structure in front of a hinge, as a mechanical bearing's
/// assembly is refused (`AssemblyException`). [`assemble`] also writes the exception into the
/// block entity's `LastException`, as Create's bearings do, for an overlay to show.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AssemblyRefused {
    /// Nothing in front of the block could be taken (`assemble` returning false): no block
    /// there, or none Create could take out of the world. No `LastException` is written.
    Empty,
    /// The structure has more blocks than Create moves (`structureTooLarge`,
    /// `kinetics.maxBlocksMoved`).
    TooLarge,
    /// A block of the structure can't be moved (`unmovableBlock`): its position and its block
    /// id where the level names one.
    Unmovable {
        pos: [i32; 3],
        block: Option<String>,
    },
    /// A block of the structure is in a chunk that is not loaded (`chunkNotLoaded`).
    Unloaded { pos: [i32; 3] },
    /// A mechanical piston on the structure is moving: Create gathers nothing, with nothing to
    /// say why (no `LastException`).
    PistonMoving,
}

impl std::fmt::Display for AssemblyRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => f.write_str("there is no structure to assemble"),
            Self::TooLarge => f.write_str("the structure is too large"),
            Self::Unmovable {
                pos: [x, y, z],
                block: Some(block),
            } => write!(f, "`{block}` at {x} {y} {z} can't be moved"),
            Self::Unmovable {
                pos: [x, y, z],
                block: None,
            } => write!(f, "the block at {x} {y} {z} can't be moved"),
            Self::Unloaded { pos: [x, y, z] } => {
                write!(f, "the block at {x} {y} {z} is in an unloaded chunk")
            }
            Self::PistonMoving => f.write_str("a piston on the structure is moving"),
        }
    }
}

impl std::error::Error for AssemblyRefused {}

/// Why [`assemble`] assembled nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AssembleError {
    /// No world is open.
    WorldClosed,
    /// Called while Create is changing the world (from inside one of Create's callbacks).
    Busy,
    /// `level` is not one of the world's, or `pos` is not loaded, or Create has not read its
    /// chunk yet.
    NotLoaded,
    /// The block at `pos` is not registered as a hinge ([`register`]).
    NotRegistered,
    /// The block already holds a structure.
    AlreadyAssembled,
    /// The server is ticking another level, or none, and the game writes no block in this one
    /// then: call from the level's own tick, as from the block entity's.
    LevelParked,
    /// Create refused the structure, with its reason.
    Refused(AssemblyRefused),
}

impl std::fmt::Display for AssembleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WorldClosed => f.write_str("no world is open"),
            Self::Busy => f.write_str("Create is changing the world"),
            Self::NotLoaded => f.write_str("the hinge's position is not loaded"),
            Self::NotRegistered => f.write_str("the block is not a registered hinge"),
            Self::AlreadyAssembled => f.write_str("the hinge already holds a structure"),
            Self::LevelParked => f.write_str("the server is not ticking the hinge's level"),
            Self::Refused(why) => write!(f, "the structure was refused: {why}"),
        }
    }
}

impl std::error::Error for AssembleError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Refused(why) => Some(why),
            _ => None,
        }
    }
}

/// Why [`turn_to`] changed nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TurnError {
    /// No world is open.
    WorldClosed,
    /// Called while Create is changing the world (from inside one of Create's callbacks).
    Busy,
    /// `level` is not one of the world's, or `pos` is not loaded.
    NotLoaded,
    /// The block at `pos` is not registered as a hinge ([`register`]).
    NotRegistered,
    /// The hinge holds no structure.
    NotAssembled,
    /// The angle is not finite.
    InvalidAngle,
    /// The speed is not finite, or below zero.
    InvalidSpeed,
}

impl std::fmt::Display for TurnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::WorldClosed => "no world is open",
            Self::Busy => "Create is changing the world",
            Self::NotLoaded => "the hinge's position is not loaded",
            Self::NotRegistered => "the block is not a registered hinge",
            Self::NotAssembled => "the hinge holds no structure",
            Self::InvalidAngle => "the angle is not finite",
            Self::InvalidSpeed => "the speed is not a finite number of RPM at least 0",
        })
    }
}

impl std::error::Error for TurnError {}

/// Lets `block` (`mymod:turret`), whose block entity type is `kind`, hold a mechanical bearing's
/// structure. Call it from `Hooks::register` on both sides, after declaring the block entity
/// type: clients draw the structure by it. A second call for `block` changes nothing.
///
/// Create attaches its hinge part to `kind` once; blocks sharing the type share it, and only the
/// registered ones are hinges. The block entity's own data is kept: Create keeps the saved
/// structure under `HingeContraption`, its drawing under `Contraption` (with its actors' under
/// `Actors`) and a refused assembly under `LastException`.
///
/// The block may also be a kinetic part ([`crate::api::kinetics::register_part`] on the same
/// block and type, before or after): both parts work side by side, and Create's update tag
/// carries both. A block entity that sends an update tag of its own attaches its part first and
/// puts [`synced_keys`] (and the kinetic part's
/// [`synced_keys`](crate::api::kinetics::synced_keys)) in it. A block that is not namespaced, in
/// `create:` or `minecraft:`, acting as a Create block, or with another addon role its block
/// entity can't share, is refused (see [`RegisterError`]).
pub fn register(
    r: &mut dyn Registrar,
    block: &str,
    kind: &BlockEntityTypeKey,
) -> Result<(), RegisterError> {
    crate::glue::contraptions::hinge::register(r, block, kind)
}

/// `MechanicalBearingBlockEntity.assemble` for the hinge at `pos`: the structure in front of it
/// on `facing` (`BearingContraption.assemble`) leaves the world, its storage, actors, seats and
/// glue riding along, with Create's sound and advancement. It stands at angle `0`, still, until
/// [`turn_to`]. `facing` is kept with the structure: it turns about its axis and lands by it.
///
/// A refused structure leaves the world as it was (blocks Create could not take drop, as for a
/// bearing) and returns [`AssembleError::Refused`] with Create's reason, which is also written
/// into the block entity's `LastException`; an assembly that worked clears it.
///
/// Server thread only.
pub fn assemble(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    facing: Direction,
) -> Result<(), AssembleError> {
    crate::glue::contraptions::hinge::assemble(host, level, pos, facing)
}

/// Turns the structure the hinge at `pos` holds toward `angle` degrees at `rpm`, and holds it
/// there.
///
/// From where it stands now (on its way to an earlier target too), it turns the short way round
/// (the signed difference in `(-180, 180]`; half a turn goes the positive way) at `rpm`
/// revolutions per minute (`0.3 * rpm` degrees a tick, `convertToAngular`), and stops at
/// `angle`, as a sequenced gearshift's turn stops: clients are told once, with the speed and the
/// degrees left, and turn it smoothly by themselves. `rpm` `0` holds it where it stands. `angle`
/// may be any finite number: `-90` and `270` are the same target. A call that changes nothing
/// (the target it already heads for at the same speed, the one it stands at, or `0` rpm while it
/// stands still) tells clients nothing, so it may be called every tick; each call that does tells
/// them once, with the whole structure.
///
/// While an actor stalls the structure it stands still; it goes on toward the target from there
/// when the actor lets go. A Create speed through the block (as a kinetic part) does not turn it.
///
/// Server thread only.
pub fn turn_to(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    angle: f32,
    rpm: f32,
) -> Result<(), TurnError> {
    crate::glue::contraptions::hinge::turn_to(host, level, pos, angle, rpm)
}

/// `MechanicalBearingBlockEntity.disassemble` for the hinge at `pos`: its structure goes back
/// into the world from where it stands now, turned to the nearest quarter turn about its facing,
/// each block's state turned with it; a block whose place is taken drops. Its actors stop and
/// its storage and glue go back with it. True when it held a structure.
///
/// Server thread only. False as well when no world is open, Create is changing it, the server is
/// not ticking the level, or `pos` is not a loaded registered hinge.
pub fn disassemble(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> bool {
    crate::glue::contraptions::hinge::disassemble(host, level, pos)
}

/// What the hinge at `pos` holds now: whether it is assembled, its angle now (between turns
/// too) and whether an actor stalls it. `None` when no world is open, Create is changing it,
/// `level` is not one of the world's, `pos` is not loaded or its block is not a registered hinge.
///
/// Server thread only.
pub fn state(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<HingeState> {
    crate::glue::contraptions::hinge::state(host, level, pos)
}

/// Create's keys of a hinge's block entity `data` that its clients read (the structure's drawing,
/// its actors' and `LastException`), for a block entity that sends an update tag of its own: the
/// game sends the first update tag the block entity type's parts give, in the order they were
/// attached. So a block entity with its own update tag attaches its part before calling
/// [`register`] and puts these in its tag. A key that is gone is in the tag as gone, so clients
/// drop it. Server side.
pub fn synced_keys(data: &Compound) -> Compound {
    crate::glue::contraptions::hinge::synced_keys(data)
}

/// What a hinge's own drawing needs on clients.
pub mod client {
    use crate::platform::{BlockEntityDrawContext, Compound};

    /// `IBearingBlockEntity.getInterpolatedAngle`: the angle in degrees, in `(-180, 180]`, at
    /// which Create draws the hinge's structure in the frame `draw` is of, about the axis of the
    /// facing it was assembled with, as [`HingeState::angle`](super::HingeState::angle) measures
    /// it. For a part that turns with the structure, as a bearing's top.
    ///
    /// Call it from the block entity's own `block_entity_submit` with the `data` it is given
    /// (`event.entity.nbt()`). `None` when that data tells of no structure: nothing is
    /// assembled, or the block entity sends an update tag of its own without
    /// [`synced_keys`](super::synced_keys).
    ///
    /// The angle is of this frame only: what is drawn by it must not be kept
    /// ([`crate::api::kinetics::client::keep`]) while there is one.
    pub fn angle(data: &Compound, draw: &dyn BlockEntityDrawContext) -> Option<f32> {
        crate::glue::contraptions::hinge::drawn_angle(data, draw)
    }
}

/// Forgets the hinges registered, as a fresh game registration does.
pub(crate) fn reset() {
    crate::glue::contraptions::hinge::reset_api();
}
