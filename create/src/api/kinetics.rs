//! Reading Create's rotation: a kinetic block's speed and its network's stress
//! (`KineticBlockEntity.getSpeed`, `getTheoreticalSpeed`, `isOverStressed`, and the network's
//! stress and capacity as a stressometer reads them).
//!
//! The server reads ([`speed`] and the rest) answer from Create's network on the server's thread.
//! The [`client`] reads answer from what the block entity last sent the client.
//! Either answers `None` for a position that holds no kinetic block of Create's.
//!
//! Another mod's block joins Create's networks as a [`KineticPart`]: [`register_part`] says what
//! each of its states is, and [`refresh`] asks again when something other than its state
//! changes it. Both reads answer for such a block too, and [`client::spin`] draws its parts
//! turning in step with Create's.

use crate::glue::world::{level_index_for_key, level_of, try_with_world};
use crate::platform::{
    BlockEntityPartError, BlockEntityTypeKey, BlockState, Compound, Direction, LevelRef, Registrar,
    ServerHost,
};
use create_engine::kinetics::{Dir, Kinetics};

/// A kinetic network's load, as of Create's last solve.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Stress {
    /// The stress its members apply in all, in stress units (`KineticNetwork.calculateStress`):
    /// each member's impact per RPM times its speed.
    pub applied: f32,
    /// The stress its sources can take (`KineticNetwork.calculateCapacity`).
    pub capacity: f32,
    /// Whether the applied stress is over the capacity, which stops the network
    /// (`KineticBlockEntity.isOverStressed`).
    pub overstressed: bool,
}

/// `KineticBlockEntity.getSpeed`: the speed in RPM, signed along the block's axis, that the
/// block at `pos` turns at: 0 while its network is overstressed or the game's ticking is frozen
/// (`/tick freeze`).
///
/// Server thread only. `None` for a position without a kinetic block of Create's, or a level
/// Create hasn't opened, or when called while Create is changing the world (from inside one of
/// Create's own callbacks).
pub fn speed(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<f32> {
    let speed = read(level, |k| k.speed(pos))?;
    Some(unless_frozen(host, speed))
}

/// `KineticBlockEntity.getTheoreticalSpeed`: the speed the network drives the block at `pos`
/// at, overstressed or frozen or not. Server thread only; `None` as for [`speed`].
pub fn theoretical_speed(level: LevelRef, pos: [i32; 3]) -> Option<f32> {
    read(level, |k| k.theoretical(pos).map(|(speed, _)| speed))
}

/// `KineticBlockEntity.isSpeedRequirementFulfilled`: whether the block at `pos` turns, by
/// [`speed`], as fast as the speed level it needs to work asks for: an addon's part its
/// [`KineticPart::minimum_speed`], Create's mixer and display board [`SpeedLevel::Medium`]. A block
/// that needs none is always fast enough, at rest too.
///
/// Server thread only; `None` as for [`speed`].
pub fn speed_requirement_fulfilled(
    host: &dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
) -> Option<bool> {
    let turning = speed(host, level, pos)?;
    let dim = level_of(level).or_else(|| level_index_for_key(level.dimension()))?;
    let block = try_with_world(|w| w.block_at(dim, pos))?;
    let rules = crate::glue::config::rules();
    let needed = crate::glue::addon_parts::minimum_speed(host, level, pos, block, &rules);
    Some(turning.abs() >= needed.unwrap_or(0.0))
}

/// The speed the shaft end on face `face` of the block at `pos` turns at: [`speed`] with the
/// block's own ratio for that face, as a gearbox reverses and a gearshift or clutch changes it
/// (`RotationPropagator.getAxisModifier`). A block beside a shaft end reads it here.
///
/// Server thread only. `None` as for [`speed`], and for a face with no shaft end
/// (`IRotate.hasShaftTowards`): a shaft's sides, or a gearbox's faces along its axis.
pub fn face_speed(
    host: &dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    face: Direction,
) -> Option<f32> {
    let speed = read(level, |k| k.face_speed(pos, dir(face)))?;
    Some(unless_frozen(host, speed))
}

/// The load of the network the block at `pos` is in. Server thread only; `None` as for
/// [`speed`].
pub fn stress(level: LevelRef, pos: [i32; 3]) -> Option<Stress> {
    read(level, |k| stress_of(k, pos))
}

/// The largest generated speed, capacity, impact or rotation ratio a [`KineticPart`] counts,
/// either way: far past any of Create's own blocks (a creative motor's 16,384 SU per RPM), and
/// small enough that a network's totals stay finite.
pub const FIGURE_LIMIT: f32 = 1_000_000.0;

/// The axis a part turns on (`IRotate.getRotationAxis`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
    Z,
}

/// The cogwheel a part has, which meshes with cogs beside it (`ICogWheel.isSmallCog`,
/// `isLargeCog`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cog {
    None,
    Small,
    Large,
}

/// How a part turns its shaft ends relative to the one its rotation comes from
/// (`RotationPropagator.getAxisModifier`).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Rotation {
    /// Every end turns as the part does.
    Straight,
    /// A gearbox's: the ends away from the source turn back (`GearboxBlockEntity`).
    Gearbox,
    /// The source end turns as the part does, every other end at this many times its speed
    /// (`SplitShaftBlockEntity.getRotationSpeedModifier`: a clutch's 0, a gearshift's -1).
    Split(f32),
    /// A ratio for each pair of faces, `ratios[from][to]`, the face the rotation comes from
    /// first: what a block whose `getRotationSpeedModifier(from, to)` follows no Create pattern
    /// needs (a six-way gearbox's axis speeds, a brass gearbox's inversions). Both indices are
    /// [`Direction`]s in vanilla's order, `Direction.get3DDataValue`: Down 0, Up 1, North 2,
    /// South 3, West 4, East 5. The source face always passes 1. Built with [`Rotation::faces`].
    Faces([[f32; 6]; 6]),
}

impl Rotation {
    /// A ratio for every pair of faces: `f(from, to)` is called once for each, `from` the
    /// face the rotation comes from and `to` the face it leaves by
    /// (`RotationPropagator.getAxisModifier`). The source face passes 1 whatever `f` says
    /// for it.
    ///
    /// ```
    /// use create::api::kinetics::Rotation;
    /// // A six-way gearbox: half speed to the opposite face, twice to the others.
    /// let rotation = Rotation::faces(|from, to| if from.opposite() == to { 0.5 } else { 2.0 });
    /// ```
    pub fn faces(f: impl Fn(Direction, Direction) -> f32) -> Self {
        let mut ratios = [[1.0; 6]; 6];
        for from in Dir::ALL {
            for to in Dir::ALL {
                ratios[from as usize][to as usize] =
                    f(Direction::ALL[from as usize], Direction::ALL[to as usize]);
            }
        }
        Rotation::Faces(ratios)
    }
}

/// A chain drive's chain (`ChainDriveBlock`): the chain drives beside it on the faces it reaches
/// turn with it, at its modifier over theirs (`ChainDriveBlock.getRotationSpeedModifier`), and
/// Create's own drives beside it take it into their chain (`updateShape`). Built with
/// [`Chain::new`] and attached with [`KineticPart::with_chain`].
///
/// ```
/// use create::api::kinetics::{Axis, Chain, KineticPart};
/// // About x, in the middle of a chain along z, at an adjustable chain gearshift's 1.5.
/// let part = KineticPart::shaft(Axis::X).with_chain(Chain::new(Axis::Z, true, true).with_modifier(1.5));
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Chain {
    /// The axis the chain runs along: one of the two other than the part's own axis, as
    /// `ChainDriveBlock.getConnectionAxis` always is. A chain along the part's own axis is
    /// dropped: the part is no chain drive.
    pub along: Axis,
    /// Whether it reaches the drive on the positive side of `along` (Create's `START` and
    /// `MIDDLE`).
    pub positive: bool,
    /// Whether it reaches the drive on the negative side (`MIDDLE` and `END`).
    pub negative: bool,
    /// The speed modifier across it, 1 for a plain chain. Create's adjustable chain gearshift
    /// gives 1 without a signal and `1 + (signal + 1) / 16`, 1.125 to 2, with one
    /// (`ChainGearshiftBlockEntity.getModifierForSignal`); any other modifier up to
    /// [`FIGURE_LIMIT`] works the same way. One that isn't above 0 (or isn't a number) counts as
    /// 1, since the speeds across a chain divide by it.
    pub modifier: f32,
}

impl Chain {
    /// A plain chain (modifier 1) along `along`, reaching the drive on its positive side, its
    /// negative side, or both: Create's `START` is `(true, false)`, `MIDDLE` `(true, true)`,
    /// `END` `(false, true)`, and a drive alone `(false, false)`.
    pub fn new(along: Axis, positive: bool, negative: bool) -> Self {
        Self {
            along,
            positive,
            negative,
            modifier: 1.0,
        }
    }

    /// With the speed modifier `modifier` across it (see [`Chain::modifier`]).
    pub fn with_modifier(self, modifier: f32) -> Self {
        Self { modifier, ..self }
    }
}

/// One state of another mod's block as Create's network sees it: where it connects, what it
/// drives and what it loads (`IRotate`, `ICogWheel`, `GeneratingKineticBlockEntity`,
/// `BlockStressValues`). Built from [`KineticPart::shaft`] or [`KineticPart::half`] and the
/// `with_` methods.
///
/// A figure that isn't finite counts as 0, a negative capacity or impact as 0, and every
/// figure past [`FIGURE_LIMIT`] either way as that limit.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct KineticPart {
    pub(crate) propagation: [Option<create_engine::kinetics::Propagation>; 8],
    /// The first declaration past the eighth, kept only to warn that it is ignored.
    pub(crate) past_eighth: Option<create_engine::kinetics::Propagation>,
    pub axis: Axis,
    /// The faces with a shaft end, by [`Direction`] (`IRotate.hasShaftTowards`).
    pub shafts: [bool; 6],
    pub cog: Cog,
    pub rotation: Rotation,
    /// The chain it runs on, joining it to the chain drives beside it (`ChainDriveBlock`).
    pub chain: Option<Chain>,
    /// The speed it drives its network at, in RPM, signed along its axis
    /// (`GeneratingKineticBlockEntity.getGeneratedSpeed`): 0 for a part that drives nothing.
    pub generated: f32,
    /// The stress it can take per RPM it drives, in stress units (`BlockStressValues.getCapacity`).
    pub capacity: f32,
    /// The stress it applies per RPM it turns at, in stress units (`BlockStressValues.getImpact`).
    pub impact: f32,
    /// The speed level it needs to work (`IRotate.getMinimumRequiredSpeedLevel`): a goggle
    /// overlay warns of a part turning slower. The part turns all the same: its machine asks
    /// [`speed_requirement_fulfilled`].
    pub minimum_speed: SpeedLevel,
    /// The radii in blocks at which its rotation indicators start and end their circle
    /// (`KineticBlock.getParticleInitialRadius`, `getParticleTargetRadius`).
    pub indicator_radii: [f32; 2],
    /// None: it passes on its source's sequence, as most blocks do.
    pub(crate) sequence: Option<Option<Sequence>>,
}

/// How fast something turns, as Create's gauges and goggles tell it (`IRotate.SpeedLevel`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum SpeedLevel {
    /// Slower than 1 RPM.
    #[default]
    None,
    /// From 1 RPM.
    Slow,
    /// From `mediumSpeed` of the server's Create config (30 RPM), as Create's mixer needs.
    Medium,
    /// From `fastSpeed` of the server's Create config (100 RPM).
    Fast,
}

/// How far a part turns what it drives before it stops (`SequenceContext.fromGearshift`): Create's
/// bearings (an angle), pistons, rope pulleys and gantry carriages (a distance) stop there
/// exactly, rather than wherever they are when the part stops.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Sequence {
    /// So many `degrees`, turning at `rpm` (`SequencerInstructions.TURN_ANGLE`).
    #[non_exhaustive]
    Angle { degrees: f32, rpm: f32 },
    /// So many `blocks`, turning at `rpm` (`SequencerInstructions.TURN_DISTANCE`).
    #[non_exhaustive]
    Distance { blocks: f32, rpm: f32 },
}

impl Sequence {
    /// A turn of `degrees` at `rpm`, the speed of the part itself.
    pub const fn angle(degrees: f32, rpm: f32) -> Self {
        Self::Angle { degrees, rpm }
    }

    /// A move of `blocks` at `rpm`, the speed of the part itself.
    pub const fn distance(blocks: f32, rpm: f32) -> Self {
        Self::Distance { blocks, rpm }
    }
}

/// The engine's context for `sequence`, and its `relativeValue`.
pub(crate) fn engine_sequence(sequence: Sequence) -> (create_engine::kinetics::Context, f32) {
    let (distance, value, rpm) = match sequence {
        Sequence::Angle { degrees, rpm } => (false, degrees, rpm),
        Sequence::Distance { blocks, rpm } => (true, blocks, rpm),
    };
    create_engine::kinetics::Context::from_gearshift(distance, figure(value), figure(rpm))
}

impl KineticPart {
    /// Add a propagation location relative to this block, with the signed speed multiplier
    /// from here to there. Both parts must name the same channel (use a namespaced id),
    /// opposite offsets and reciprocal multipliers. A match overrides ordinary meshing.
    /// The first eight declarations count, first valid one per offset. Zero displacement,
    /// components outside -64..=64, empty channels and ratios whose absolute value is not
    /// in 0.000001..=1_000_000 are ignored, with a warning in the log once per declaration.
    /// The product of the two ratios must be within `f32::EPSILON` of one: write the reciprocal
    /// as `1.0 / r`. No blocks along the way are consulted.
    pub fn with_propagation(mut self, channel: &'static str, offset: [i32; 3], ratio: f32) -> Self {
        let link = create_engine::kinetics::Propagation {
            channel,
            offset,
            ratio,
        };
        match self.propagation.iter_mut().find(|slot| slot.is_none()) {
            Some(slot) => *slot = Some(link),
            None => {
                self.past_eighth.get_or_insert(link);
            }
        }
        self
    }

    /// A part with a shaft end at both ends of `axis`, as a shaft has.
    pub fn shaft(axis: Axis) -> Self {
        let mut shafts = [false; 6];
        for d in Dir::ALL {
            shafts[d as usize] = engine_axis(axis) == d.axis();
        }
        Self {
            propagation: [None; 8],
            past_eighth: None,
            axis,
            shafts,
            cog: Cog::None,
            rotation: Rotation::Straight,
            chain: None,
            generated: 0.0,
            capacity: 0.0,
            impact: 0.0,
            minimum_speed: SpeedLevel::None,
            indicator_radii: [0.75, 0.65],
            sequence: None,
        }
    }

    /// A part with one shaft end, on `face`, as a motor's output.
    pub fn half(face: Direction) -> Self {
        let mut shafts = [false; 6];
        shafts[dir(face) as usize] = true;
        Self {
            shafts,
            ..Self::shaft(api_axis(dir(face).axis()))
        }
    }

    /// Shaft ends on the four faces around `axis`, reversing away from their source, as a
    /// gearbox's.
    pub fn gearbox(axis: Axis) -> Self {
        let mut shafts = [false; 6];
        for d in Dir::ALL {
            shafts[d as usize] = engine_axis(axis) != d.axis();
        }
        Self {
            shafts,
            rotation: Rotation::Gearbox,
            ..Self::shaft(axis)
        }
    }

    /// With `cog`.
    pub fn with_cog(self, cog: Cog) -> Self {
        Self { cog, ..self }
    }

    /// With `rotation`.
    pub fn with_rotation(self, rotation: Rotation) -> Self {
        Self { rotation, ..self }
    }

    /// Running on `chain`, joined to the chain drives beside it.
    pub fn with_chain(self, chain: Chain) -> Self {
        Self {
            chain: Some(chain),
            ..self
        }
    }

    /// Driving its network at `rpm` (signed along its axis), with `capacity` stress units per RPM.
    pub fn generating(self, rpm: f32, capacity: f32) -> Self {
        Self {
            generated: rpm,
            capacity,
            ..self
        }
    }

    /// Applying `impact` stress units per RPM.
    pub fn with_impact(self, impact: f32) -> Self {
        Self { impact, ..self }
    }

    /// Needing at least speed level `minimum` to work.
    pub fn with_minimum_speed(self, minimum: SpeedLevel) -> Self {
        Self {
            minimum_speed: minimum,
            ..self
        }
    }

    /// With its rotation indicators circling from `initial` to `target` blocks from its axis, as
    /// Create's large cogwheel's from 1 to 1.125. Each is kept between 0 and 32.
    pub fn with_indicator_radii(self, initial: f32, target: f32) -> Self {
        Self {
            indicator_radii: [initial, target],
            ..self
        }
    }

    /// Owning the sequence of what it drives (`KineticBlockEntity.sequenceContext` with
    /// `copySequenceContextFrom` left empty, as a valve handle's and a sequenced gearshift's):
    /// `sequence` while it turns so far, None while it doesn't. Give it, None too, for each of the
    /// block's states, or the part passes on its source's sequence. What it drives takes the
    /// sequence as it starts to turn with it, so stop between two turns.
    pub fn with_sequence(self, sequence: Option<Sequence>) -> Self {
        Self {
            sequence: Some(sequence),
            ..self
        }
    }

    /// Whether it has a shaft end on `face`.
    pub fn has_shaft(&self, face: Direction) -> bool {
        self.shafts[dir(face) as usize]
    }
}

/// What a block's part is asked from: one of its states and its block entity's data.
#[non_exhaustive]
pub struct PartQuery<'a> {
    pub state: BlockState,
    /// The state's properties, as `("facing", "north")`.
    pub properties: &'a [(&'a str, &'a str)],
    /// The block entity's data: empty when it has none yet (as the block is placed). Create
    /// writes its own keys into it too (`Speeds`, `Theory`, `Over`, `KineticState`,
    /// `create:source_face`, `create:part`, the part as its network counted it, `Gen`, the
    /// speed a generating part generates, and `Freezes`, counting `/tick freeze`).
    ///
    /// On a client, for its reads and goggles, it is what the block entity was last sent:
    /// [`synced_keys`] and whatever else the block entity's own update tag holds.
    pub data: &'a Compound,
}

impl<'a> PartQuery<'a> {
    pub(crate) fn new(
        state: BlockState,
        properties: &'a [(&'a str, &'a str)],
        data: &'a Compound,
    ) -> Self {
        Self {
            state,
            properties,
            data,
        }
    }

    /// The value of property `name` (`"north"` for `facing`).
    pub fn property(&self, name: &str) -> Option<&'a str> {
        self.properties
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| *v)
    }
}

/// What a block's state is as a part: `None` for a state that isn't kinetic. A part that is
/// switched off or idle should still return `Some` with zero speed, capacity and impact rather
/// than `None`, so a network saved with it doesn't keep its old stress counted across a reload.
pub type PartFn = fn(&PartQuery<'_>) -> Option<KineticPart>;

/// Why [`register_part`] refused a block.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegisterPartError {
    /// A block already has another role: it is a passive forwarder, a rope or magnet of an
    /// addon rope pulley family, a Redstone Link, a railway edge point, a railway track material
    /// or a bogey (or its block entity type is one's). A forwarder, which has no block entity,
    /// can't be an addon hinge ([`hinge`](super::contraptions::hinge)) either; a part can.
    ConflictingRole { block: String },
    /// The block id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in
    /// its path), as `mymod:motor`.
    InvalidId { block: String },
    /// The block id is in a namespace whose blocks Create or the game already decide
    /// (`create:`, `minecraft:`).
    ReservedNamespace { block: String },
    /// The game refused Create's part on the block entity type.
    BlockEntityPart(BlockEntityPartError),
    /// The block acts as one of Create's ([`acts_as`](super::blocks::acts_as)), or its block
    /// entity type is that of a block that does: a type has Create's kinetic parts one way only.
    ActsAsCreate { block: String },
}

impl std::fmt::Display for RegisterPartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ConflictingRole { block } => {
                write!(f, "`{block}` already has another kinetic role")
            }
            Self::InvalidId { block } => write!(f, "`{block}` is not a namespaced block id"),
            Self::ReservedNamespace { block } => {
                write!(
                    f,
                    "`{block}` is in a namespace another mod can't register parts in"
                )
            }
            Self::BlockEntityPart(e) => {
                write!(f, "Create's part on the block entity type was refused: {e}")
            }
            Self::ActsAsCreate { block } => {
                write!(
                    f,
                    "`{block}` or its block entity type acts as one of Create's blocks"
                )
            }
        }
    }
}

impl std::error::Error for RegisterPartError {}

/// Makes `block` (`mymod:motor`), whose block entity type is `kind`, a kinetic block of Create's
/// networks: `part` says what each of its states is, asked as a state is placed or changed and
/// as its block entity loads (`IRotate`). Call it from the mod's registration, after declaring
/// the block entity type; Create's part on that type is what hears it load. Blocks that share
/// a block entity type each get a call. A second call for `block` replaces the first. A block
/// of `create:` or `minecraft:`, or an id that isn't namespaced, is refused.
///
/// Its part changes as Create's own do: a new shape detaches it and it attaches again on its
/// next tick, a new generated speed applies at once, and new stress figures alone update its
/// network in place. A part loads as it was saved, and takes what `part` gives now (a new speed
/// or shape, say) once its network's loaded parts have had their first tick in that load: a
/// change before then, from a block entity ticker, waits until then too. So the network counts
/// each part's share once.
///
/// Create keeps the part's kinetic state in the block entity's data and reads it back on load,
/// as for its own blocks. It writes its keys again at each save and [`refresh`], so a block
/// entity that rewrites its data without them loses nothing; one loaded without them, or with
/// ones it can't read, joins its network afresh on Create's next tick. Return `None` from `part`
/// only for a state that isn't kinetic: a switched-off part should give zero figures rather than
/// `None`, since a load saved as a part that loads as `None` leaves its saved stress counted on
/// its network. A block a contraption puts back is asked again with the data it comes back with.
///
/// Call it on a client too, as the mod's registration does: the [`client`] reads and Create's
/// goggles ask `part` there, with the block entity data the client has. A part that depends on
/// data its clients aren't sent gives its stress figures there as the client's copy says.
pub fn register_part(
    r: &mut dyn Registrar,
    block: &str,
    kind: &BlockEntityTypeKey,
    part: PartFn,
) -> Result<(), RegisterPartError> {
    claimable(block)?;
    if crate::glue::addon_parts::is_forwarder(block)
        || crate::glue::contraptions::ropes::is_rope_part(block)
        || crate::glue::contraptions::poles::is_registered(block)
    {
        return Err(RegisterPartError::ConflictingRole {
            block: block.to_owned(),
        });
    }
    if crate::glue::states::is_alias_name(block) || crate::glue::kinetics::is_kind(Some(*kind)) {
        return Err(RegisterPartError::ActsAsCreate {
            block: block.to_owned(),
        });
    }
    if crate::glue::redstone::addon_links::is_registered_id(block)
        || crate::glue::redstone::addon_links::has_type(kind)
        || crate::glue::trains::points::is_registered_id(block)
        || crate::glue::trains::points::has_type(kind)
        || crate::glue::trains::bogeys::is_registered_id(block)
        || crate::glue::trains::bogeys::has_type(kind)
        || crate::glue::trains::track_materials::is_registered_id(block)
        || crate::glue::trains::track_materials::has_type(kind)
        || crate::glue::interaction::addon_filters::is_registered_id(block)
        || crate::glue::interaction::addon_filters::has_type(kind)
    {
        return Err(RegisterPartError::ConflictingRole {
            block: block.to_owned(),
        });
    }
    crate::glue::addon_parts::register(r, block, kind, part)
        .map_err(RegisterPartError::BlockEntityPart)
}

/// A state-only block's independent straight-through shaft connections, in X, Y, Z order.
/// `data` is always empty. The block needs no block entity and has no speed of its own.
pub type ForwarderFn = fn(&PartQuery<'_>) -> [bool; 3];

/// Lets opposing shaft ends turn through one block of `block` (`mymod:cross`): `axes` says which
/// axes pass through each of its states. Call it from the mod's registration, on both sides, as
/// [`register_part`]. A second call for `block` replaces the first. Like [`register_part`],
/// incompatible with `acts_as`, and a block of `create:` or `minecraft:`, or an id that isn't
/// namespaced, is refused. Unlike a gearbox, the enabled axes never transfer rotation to one
/// another.
pub fn register_forwarder(
    r: &mut dyn Registrar,
    block: &str,
    axes: ForwarderFn,
) -> Result<(), RegisterPartError> {
    claimable(block)?;
    if crate::glue::states::is_alias_name(block) {
        return Err(RegisterPartError::ActsAsCreate {
            block: block.to_owned(),
        });
    }
    if (crate::glue::addon_parts::is_registered_id(block)
        && !crate::glue::addon_parts::is_forwarder(block))
        || crate::glue::contraptions::hinge::is_registered_id(block)
        || crate::glue::contraptions::ropes::is_rope_part(block)
        || crate::glue::contraptions::poles::is_registered(block)
    {
        return Err(RegisterPartError::ConflictingRole {
            block: block.to_owned(),
        });
    }
    if crate::glue::redstone::addon_links::is_registered_id(block)
        || crate::glue::trains::points::is_registered_id(block)
        || crate::glue::trains::bogeys::is_registered_id(block)
        || crate::glue::trains::track_materials::is_registered_id(block)
        || crate::glue::interaction::addon_settings::is_registered_id(block)
        || crate::glue::interaction::addon_filters::is_registered_id(block)
    {
        return Err(RegisterPartError::ConflictingRole {
            block: block.to_owned(),
        });
    }
    crate::glue::addon_parts::register_forwarder(r, block, axes);
    Ok(())
}

/// Whether another mod may register a part for `block`.
pub(super) fn claimable(block: &str) -> Result<(), RegisterPartError> {
    let invalid = || RegisterPartError::InvalidId {
        block: block.to_owned(),
    };
    if !super::is_id(block) {
        return Err(invalid());
    }
    if matches!(block.split_once(':'), Some(("create" | "minecraft", _))) {
        return Err(RegisterPartError::ReservedNamespace {
            block: block.to_owned(),
        });
    }
    Ok(())
}

/// Asks the registered block at `pos` for its part again, after something other than its
/// state changed it (a motor's setting in its block entity). It changes as [`register_part`]
/// says: a new shape detaches it until Create's next tick (`switchToBlockState`), a new
/// generated speed updates the network as it turns (`updateGeneratedRotation`), and new stress
/// figures alone update the network in place. A state change needs no call. Create's keys in the block entity's data
/// are written again at the level's next publication.
///
/// Server thread only. False when the block at `pos` isn't registered, its level isn't open,
/// or when called while Create is changing the world (from inside one of Create's callbacks).
pub fn refresh(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> bool {
    crate::glue::addon_parts::refresh(host, level, pos)
}

/// Create's keys of a registered block's block entity `data` that its clients read
/// (`client::speed`, the goggles). Create sends them in the block entity's update tag. The game sends the first update tag the block
/// entity type's parts give, in the order they were attached. So a block entity that sends an
/// update tag of its own attaches its part before calling [`register_part`] and puts these in
/// its tag; attached after, Create's tag goes in place of its own. Server side.
pub fn synced_keys(data: &Compound) -> Compound {
    crate::glue::kinetics::synced_speeds(data)
}

/// Reads from the block entity's data on a client, as Create's own renderers and goggles do, and
/// drawing in step with Create's parts. They answer for Create's blocks and for blocks registered
/// with [`register_part`]. Called from a renderer while a moving structure carries its block, the
/// readers answer at `event.pos` for that block as it rides: the game tells the renderer the
/// position of the structure's anchor there. At another position they answer for the block there.
pub mod client {
    use super::{Axis, Cog, dir, engine_axis};
    use crate::glue::kinetics::{axis_vector, client_speeds, source_face, theory_of};
    use crate::platform::{
        BlockEntityDrawContext, BlockState, ClientHost, Compound, Direction, LevelRef,
    };
    use create_engine::Block;
    use create_engine::kinetics::Part;
    use create_engine::parts::{Settings, StateInfo, parts};
    use std::borrow::Cow;

    /// `KineticBlockEntity.getSpeed` on a client: the speed in RPM the block at `pos` was last
    /// sent, 0 while the game's tick rate is frozen. `None` for a position without a kinetic
    /// block, or one whose block entity has sent nothing yet.
    pub fn speed(host: &dyn ClientHost, level: LevelRef, pos: [i32; 3]) -> Option<f32> {
        synced(host, level, pos, |block| client_speeds(host, block.data)[0])
    }

    /// The server's [`face_speed`](super::face_speed) on a client: [`speed`] with the block's
    /// ratio for face `face`, from the face its source drives it through, as Create's gearbox
    /// renderer turns each shaft end (`GearboxRenderer`, `RotationPropagator.getAxisModifier`).
    /// `None` as for [`speed`], and for a face with no shaft end.
    pub fn face_speed(
        host: &dyn ClientHost,
        level: LevelRef,
        pos: [i32; 3],
        face: Direction,
    ) -> Option<f32> {
        synced(host, level, pos, |b| {
            on_face(
                b.block,
                b.part,
                b.data,
                client_speeds(host, b.data),
                dir(face),
            )
        })?
    }

    /// `speeds` (`[entity, sequencer output]`) on `face` of `block` (`None` for another mod's
    /// part) whose part is `part` and block entity last sent `data`.
    pub(super) fn on_face(
        block: Option<Block>,
        part: Part,
        data: &Compound,
        speeds: [f32; 2],
        face: create_engine::kinetics::Dir,
    ) -> Option<f32> {
        if part.shafts & face.bit() == 0 {
            return None;
        }
        let source = source_face(data);
        if block == Some(Block::SequencedGearshift) {
            return Some(if source.is_none_or(|from| from == face) {
                speeds[0]
            } else {
                speeds[1]
            });
        }
        Some(speeds[0] * part.rotation.modifier(source, face))
    }

    /// `KineticBlockEntity.getTheoreticalSpeed` on a client, as the goggles show it. `None` as
    /// for [`speed`].
    pub fn theoretical_speed(host: &dyn ClientHost, level: LevelRef, pos: [i32; 3]) -> Option<f32> {
        synced(host, level, pos, |block| theory_of(block.data).0)
    }

    /// The server's [`speed_requirement_fulfilled`](super::speed_requirement_fulfilled) on a
    /// client, by [`speed`] and the server's settings, as the goggles warn. `None` as for
    /// [`speed`].
    pub fn speed_requirement_fulfilled(
        host: &dyn ClientHost,
        level: LevelRef,
        pos: [i32; 3],
    ) -> Option<bool> {
        synced(host, level, pos, |b| {
            let turning = client_speeds(host, b.data)[0];
            let rules = crate::glue::config::told();
            let part = || crate::glue::addon_parts::part_of(host, b.state, b.data);
            let needed = crate::glue::addon_parts::minimum_speed_of(b.block, &rules, part);
            turning.abs() >= needed.unwrap_or(0.0)
        })
    }

    /// `KineticBlockEntity.isOverStressed` on a client, as the goggles show it. `None` as for
    /// [`speed`].
    pub fn overstressed(host: &dyn ClientHost, level: LevelRef, pos: [i32; 3]) -> Option<bool> {
        synced(host, level, pos, |block| theory_of(block.data).1)
    }

    /// `KineticBlockEntityVisual.rotationOffset`: the angle in degrees a part about `axis` at
    /// `pos` starts from, so that it meshes with the cogs and shafts beside it.
    pub fn rotation_offset(pos: [i32; 3], axis: Axis, cog: Cog) -> f32 {
        let block = match cog {
            Cog::Large => Block::LargeCogwheel,
            Cog::None | Cog::Small => Block::Shaft,
        };
        create_engine::client::rotation_offset(block, engine_axis(axis), pos)
    }

    /// `KineticBlockEntityRenderer.renderRotatingBuffer`: what is drawn next, until
    /// `draw.still()`, turns about `axis` through the block's centre at `rpm`, as Create turns
    /// its own parts, from [`rotation_offset`]. On a moving structure that is the offset of the
    /// block's place in it, so that its cogs mesh: `event.pos` is the anchor's there.
    pub fn spin(
        draw: &mut dyn BlockEntityDrawContext,
        pos: [i32; 3],
        axis: Axis,
        cog: Cog,
        rpm: f32,
    ) {
        let pos = crate::glue::contraptions::draw::carried_at().unwrap_or(pos);
        spin_phase(draw, axis, rpm, rotation_offset(pos, axis, cog));
    }

    /// `KineticBlockEntityRenderer.kineticRotationTransform`: what is drawn next, until
    /// `draw.still()`, turns about `axis` through the block's centre at `rpm`, starting from the
    /// exact angle `phase` in degrees (rather than computing [`rotation_offset`], e.g.
    /// `rotation_offset(pos, axis, cog) + 180.0` for a powered shaft, or an explicit resting
    /// angle). Non-finite `rpm` and `phase` count as `0.0`. On a moving structure it stands still at
    /// `phase`, as Create's own parts do; `draw.spin` itself turns about the wrong place there.
    /// End it with [`still`]: after `draw.still()` what is drawn next wouldn't ride along.
    pub fn spin_phase(draw: &mut dyn BlockEntityDrawContext, axis: Axis, rpm: f32, phase: f32) {
        let rpm = if rpm.is_finite() { rpm } else { 0.0 };
        let phase = if phase.is_finite() { phase } else { 0.0 };
        let axis = axis_vector(engine_axis(axis));
        if !crate::glue::contraptions::draw::carried_spin(draw, axis, phase) {
            draw.spin(axis, [0.5; 3], rpm * 0.3, phase);
        }
    }

    /// Ends [`spin`] or [`spin_phase`], as `draw.still()` does: on a moving structure what is drawn
    /// next rides along again.
    pub fn still(draw: &mut dyn BlockEntityDrawContext) {
        if !crate::glue::contraptions::draw::carried_still(draw) {
            draw.still();
        }
    }

    /// `draw.keep()` for a block that may ride: a moving structure keeps what its blocks draw itself,
    /// or draws it anew each frame, and a `draw.keep()` from one of them would stop all of it where
    /// it is.
    pub fn keep(draw: &mut dyn BlockEntityDrawContext) {
        if !crate::glue::contraptions::draw::carries() {
            draw.keep();
        }
    }

    /// `KineticBlockEntityRenderer.kineticRotationTransform`'s colour, as ARGB: for a few ticks
    /// after the network of the block at `pos` turns overstressed (red) or recovers (green),
    /// the colour Create tints its turning parts with, fading back to white. `None` while it
    /// isn't flashing. Create puffs the smoke or cloud itself. A block that tints its parts
    /// with it draws them again each frame while it is `Some`, rather than keeping the draw. `None`
    /// for a block a moving structure carries, which is in no network.
    pub fn flash_color(pos: [i32; 3]) -> Option<u32> {
        if crate::glue::contraptions::draw::carries() {
            return None;
        }
        crate::glue::sources::stress::flash_color(pos)
    }

    /// A kinetic block, and what its block entity last sent.
    struct Synced<'a> {
        state: BlockState,
        /// Create's, `None` for a registered one.
        block: Option<Block>,
        part: Part,
        data: &'a Compound,
    }

    /// `read` of the block at `pos`, or of the one a structure has drawn now as the one there, if it is
    /// one of Create's kinetic blocks or a registered one whose part function gives a part for its
    /// state and its data.
    fn synced<R>(
        host: &dyn ClientHost,
        level: LevelRef,
        pos: [i32; 3],
        read: impl FnOnce(Synced<'_>) -> R,
    ) -> Option<R> {
        let there = || {
            let Some(state) = level.block_state(host, pos) else {
                return false;
            };
            match crate::glue::client_state(host, state) {
                Some((block, info)) => parts(block, &info, &Settings::default()).is_some(),
                None => crate::glue::addon_parts::is_registered(host, state),
            }
        };
        if let Some(rider) = crate::glue::contraptions::draw::carried_entity(pos, there) {
            return synced_of(
                host,
                rider.state,
                || Some(Cow::Borrowed(&rider.fields.nbt)),
                read,
            );
        }
        let state = level.block_state(host, pos)?;
        let data = || Some(Cow::Owned(host.block_entity(level, pos)?.data(host)?));
        synced_of(host, state, data, read)
    }

    fn synced_of<'a, R>(
        host: &dyn ClientHost,
        state: BlockState,
        data: impl FnOnce() -> Option<Cow<'a, Compound>>,
        read: impl FnOnce(Synced<'_>) -> R,
    ) -> Option<R> {
        let (block, part, data) = match crate::glue::client_state(host, state) {
            Some((block, info)) => {
                let (part, data) = kinetic_data(block, &info, data)?;
                (Some(block), part, data)
            }
            None => {
                let data = data()?;
                let part = crate::glue::addon_parts::client_part_of(host, state, &data)?;
                (None, part, data)
            }
        };
        Some(read(Synced {
            state,
            block,
            part,
            data: &data,
        }))
    }

    /// The part of a state of `block` and `data()`, `None` for a state without a kinetic part.
    pub(super) fn kinetic_data<D>(
        block: Block,
        info: &StateInfo,
        data: impl FnOnce() -> Option<D>,
    ) -> Option<(Part, D)> {
        let part = parts(block, info, &Settings::default())?;
        Some((part, data()?))
    }
}

fn read<R>(level: LevelRef, f: impl FnOnce(&Kinetics) -> Option<R>) -> Option<R> {
    let dim = level_of(level).or_else(|| level_index_for_key(level.dimension()))?;
    read_dim(dim, f)
}

fn read_dim<R>(dim: usize, f: impl FnOnce(&Kinetics) -> Option<R>) -> Option<R> {
    try_with_world(|w| w.dims.get(dim).and_then(|d| f(&d.kinetics))).flatten()
}

/// `speed`, or 0 while the game's ticking is frozen, as `KineticBlockEntity.getSpeed` reads
/// `level.tickRateManager().isFrozen()` (still frozen during `/tick step`).
pub(crate) fn unless_frozen(host: &dyn ServerHost, speed: f32) -> f32 {
    if host.tick_rate_is_frozen().unwrap_or(false) {
        0.0
    } else {
        speed
    }
}

fn stress_of(k: &Kinetics, pos: [i32; 3]) -> Option<Stress> {
    let (_, applied, capacity, overstressed) = k.network(pos)?;
    Some(Stress {
        applied,
        capacity,
        overstressed,
    })
}

fn dir(d: Direction) -> Dir {
    Dir::ALL[d as usize]
}

/// The engine's level for `l`.
pub(crate) fn engine_speed_level(l: SpeedLevel) -> create_engine::gauge::SpeedLevel {
    use create_engine::gauge::SpeedLevel as E;
    match l {
        SpeedLevel::None => E::None,
        SpeedLevel::Slow => E::Slow,
        SpeedLevel::Medium => E::Medium,
        SpeedLevel::Fast => E::Fast,
    }
}

fn engine_axis(a: Axis) -> create_engine::kinetics::Axis {
    use create_engine::kinetics::Axis as E;
    match a {
        Axis::X => E::X,
        Axis::Y => E::Y,
        Axis::Z => E::Z,
    }
}

fn api_axis(a: create_engine::kinetics::Axis) -> Axis {
    use create_engine::kinetics::Axis as E;
    match a {
        E::X => Axis::X,
        E::Y => Axis::Y,
        E::Z => Axis::Z,
    }
}

/// `x` as Create counts it: 0 for one that isn't finite, else no further than [`FIGURE_LIMIT`].
pub(crate) fn figure(x: f32) -> f32 {
    if x.is_finite() {
        x.clamp(-FIGURE_LIMIT, FIGURE_LIMIT)
    } else {
        0.0
    }
}

/// The engine's part for `p`. A figure that isn't finite counts as 0, stress as no less, and
/// each no further than [`FIGURE_LIMIT`]. A saved part loads as it was saved, and takes the
/// part its mod gives now once its network is loaded (`Kinetics::restore_addon_part`).
pub(crate) fn engine_part(p: KineticPart) -> create_engine::kinetics::Part {
    use create_engine::kinetics::{Cog as C, Part, SequenceContextSource, ShaftRotation as R};
    let finite = figure;
    Part {
        shafts: Dir::ALL
            .into_iter()
            .filter(|d| p.shafts[*d as usize])
            .fold(0, |mask, d| mask | d.bit()),
        cog: match p.cog {
            Cog::None => C::None,
            Cog::Small => C::Small,
            Cog::Large => C::Large,
        },
        rotation: match p.rotation {
            Rotation::Straight => R::Straight,
            Rotation::Gearbox => R::Gearbox,
            Rotation::Split(m) => R::Split(finite(m)),
            Rotation::Faces(ratios) => R::Faces(ratios.map(|row| row.map(finite))),
        },
        // `ChainDriveBlock.getConnectionAxis` is never the drive's own axis: a chain along it
        // is no chain.
        chain: p
            .chain
            .filter(|c| c.along != p.axis)
            .map(|c| create_engine::kinetics::Chain {
                along: engine_axis(c.along),
                positive: c.positive,
                negative: c.negative,
                // Speeds across a chain divide by it (`fromMod / toMod`).
                modifier: Some(finite(c.modifier)).filter(|m| *m > 0.0).unwrap_or(1.0),
            }),
        generated: finite(p.generated),
        capacity: finite(p.capacity).max(0.0),
        impact: finite(p.impact).max(0.0),
        context: match p.sequence {
            Some(_) => SequenceContextSource::Owned,
            None => SequenceContextSource::Inherited,
        },
        ..Part::shaft(engine_axis(p.axis))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::kinetics::{OVER, SPEEDS, THEORY};
    use crate::glue::world::{note_level_key, with_test_world, with_world};
    use crate::platform::prelude::ConfigServerHost;
    use crate::platform::testing::FakeHost;
    use crate::platform::{BackendMutRef, BackendRef, Compound, Host, Tag};
    use create_engine::Block;
    use create_engine::kinetics::{Axis, Part};
    use create_engine::parts::StateInfo;
    use create_engine::world::{CreateWorld, StateTable};

    const MOTOR: [i32; 3] = [0, 64, 0];
    const SHAFT: [i32; 3] = [1, 64, 0];
    const GEARBOX: [i32; 3] = [2, 64, 0];

    /// A server whose ticking is frozen (`/tick freeze`) or not; it answers nothing else.
    struct Clock {
        frozen: bool,
    }

    crate::platform::__mod_api_impl_host_areas!(Clock);
    crate::platform::__mod_api_impl_server_host_areas!(Clock, except(config));
    impl Host for Clock {
        fn backend(&self) -> Option<BackendRef<'_>> {
            None
        }
    }
    impl ServerHost for Clock {
        fn backend_mut(&mut self) -> Option<BackendMutRef<'_>> {
            None
        }
    }
    impl ConfigServerHost for Clock {
        fn tick_rate_is_frozen(&self) -> Option<bool> {
            Some(self.frozen)
        }
    }

    const RUNNING: Clock = Clock { frozen: false };
    const FROZEN: Clock = Clock { frozen: true };

    fn world() -> CreateWorld {
        CreateWorld::new(StateTable::new(
            10,
            std::iter::empty::<(&str, std::iter::Empty<(&str, &str)>)>(),
        ))
    }

    /// The overworld, as Create's level 0.
    fn overworld() -> LevelRef {
        let level = FakeHost::new().level.level();
        note_level_key(level.dimension(), 0);
        level
    }

    /// A motor at 16 RPM turning a shaft that turns a gearbox, each applying `impact` per RPM
    /// against the motor's capacity of 4 per RPM.
    fn network(impact: f32) {
        with_world(|w| {
            let k = &mut w.dims[0].kinetics;
            k.set(
                MOTOR,
                Part {
                    generated: 16.0,
                    capacity: 4.0,
                    ..Part::shaft(Axis::X)
                },
            );
            k.set(
                SHAFT,
                Part {
                    impact,
                    ..Part::shaft(Axis::X)
                },
            );
            k.set(
                GEARBOX,
                Part {
                    impact,
                    ..Part::gearbox(Axis::Y)
                },
            );
            k.solve(&mut Vec::new());
        });
    }

    #[test]
    fn a_turning_network_reads_its_speed_and_stress() {
        with_test_world(world(), || {
            network(1.0);
            let level = overworld();
            assert_eq!(speed(&RUNNING, level, SHAFT), Some(16.0));
            assert_eq!(theoretical_speed(level, SHAFT), Some(16.0));
            assert_eq!(
                stress(level, SHAFT),
                Some(Stress {
                    applied: 32.0,
                    capacity: 64.0,
                    overstressed: false,
                })
            );
        });
    }

    #[test]
    fn an_overstressed_network_stands_still_at_its_theoretical_speed() {
        with_test_world(world(), || {
            network(3.0);
            let level = overworld();
            assert_eq!(speed(&RUNNING, level, SHAFT), Some(0.0));
            assert_eq!(theoretical_speed(level, SHAFT), Some(16.0));
            assert!(stress(level, SHAFT).is_some_and(|s| s.overstressed));
        });
    }

    #[test]
    fn a_frozen_game_stands_still_at_its_theoretical_speed() {
        with_test_world(world(), || {
            network(1.0);
            let level = overworld();
            assert_eq!(speed(&FROZEN, level, SHAFT), Some(0.0));
            assert_eq!(
                face_speed(&FROZEN, level, GEARBOX, Direction::East),
                Some(0.0)
            );
            assert_eq!(
                face_speed(&FROZEN, level, GEARBOX, Direction::Up),
                None,
                "frozen or not, no shaft"
            );
            assert_eq!(theoretical_speed(level, SHAFT), Some(16.0));
            assert!(stress(level, SHAFT).is_some_and(|s| !s.overstressed));
        });
    }

    #[test]
    fn a_gearbox_reverses_the_faces_away_from_its_source() {
        with_test_world(world(), || {
            network(0.0);
            let level = overworld();
            let at = |face| face_speed(&RUNNING, level, GEARBOX, face);
            let source = at(Direction::West).unwrap();
            assert_eq!(source.abs(), 16.0);
            assert_eq!(at(Direction::East), Some(-source));
        });
    }

    #[test]
    fn a_face_without_a_shaft_end_reads_nothing() {
        with_test_world(world(), || {
            network(0.0);
            let level = overworld();
            for face in [
                Direction::Up,
                Direction::Down,
                Direction::North,
                Direction::South,
            ] {
                assert_eq!(face_speed(&RUNNING, level, SHAFT, face), None, "{face:?}");
            }
            for face in [Direction::Up, Direction::Down] {
                assert_eq!(face_speed(&RUNNING, level, GEARBOX, face), None, "{face:?}");
            }
        });
    }

    #[test]
    fn a_position_without_a_kinetic_part_or_level_reads_nothing() {
        with_test_world(world(), || {
            network(1.0);
            let level = overworld();
            assert_eq!(speed(&RUNNING, level, [9, 64, 9]), None);
            assert_eq!(stress(level, [9, 64, 9]), None);
            assert_eq!(read_dim(7, |k| k.speed(SHAFT)), None);
        });
    }

    #[test]
    fn a_read_inside_a_write_reads_nothing() {
        with_test_world(world(), || {
            network(1.0);
            let level = overworld();
            assert_eq!(with_world(|_| speed(&RUNNING, level, SHAFT)), Some(None));
        });
    }

    #[test]
    fn an_addon_part_starts_where_create_starts_its_shafts_and_large_cogs() {
        use super::Axis as A;
        use create_engine::Block;
        for pos in [[0, 64, 0], [1, 64, 0], [3, -7, 12], [-5, 70, -2]] {
            for (a, e) in [(A::X, Axis::X), (A::Y, Axis::Y), (A::Z, Axis::Z)] {
                let create = |b| create_engine::client::rotation_offset(b, e, pos);
                assert_eq!(
                    client::rotation_offset(pos, a, Cog::None),
                    create(Block::Shaft)
                );
                assert_eq!(
                    client::rotation_offset(pos, a, Cog::Small),
                    create(Block::Cogwheel)
                );
                assert_eq!(
                    client::rotation_offset(pos, a, Cog::Large),
                    create(Block::LargeCogwheel)
                );
            }
        }
    }

    #[test]
    fn a_client_turns_each_shaft_end_as_the_server_does() {
        use crate::platform::Tag;
        use create_engine::kinetics::{Dir, Part, ShaftRotation};
        let from = |source: Option<Dir>| {
            Compound::from([(
                "create:source_face".into(),
                Tag::Int(source.map_or(-1, Dir::index)),
            )])
        };
        let gearbox = Part::gearbox(create_engine::kinetics::Axis::Y);
        let shift = Part {
            rotation: ShaftRotation::Split(-1.0),
            ..Part::shaft(create_engine::kinetics::Axis::X)
        };
        for part in [gearbox, shift, Part::half(Dir::East)] {
            for source in [None, Some(Dir::East), Some(Dir::North), Some(Dir::West)] {
                for face in Dir::ALL {
                    // The server's `face_speed`: its speed with the part's ratio on that face.
                    let server = (part.shafts & face.bit() != 0)
                        .then(|| 16.0 * part.rotation.modifier(source, face));
                    assert_eq!(
                        client::on_face(None, part, &from(source), [16.0, 0.0], face),
                        server,
                        "{part:?} from {source:?} on {face:?}"
                    );
                }
            }
        }
        // A gearbox driven from the east (`GearboxRenderer`): the far end turns back, and of its
        // sides the one facing the same way along its axis (south, positive) too.
        let at = |face| client::on_face(None, gearbox, &from(Some(Dir::East)), [16.0, 0.0], face);
        assert_eq!(at(Dir::East), Some(16.0));
        assert_eq!(at(Dir::West), Some(-16.0));
        assert_eq!(at(Dir::North), Some(16.0));
        assert_eq!(at(Dir::South), Some(-16.0));
        assert_eq!(at(Dir::Up), None, "no shaft end along its axis");
        // Nothing sent of its source yet: every end turns as the part does.
        assert_eq!(
            client::on_face(None, shift, &Compound::new(), [16.0, 0.0], Dir::West),
            Some(16.0)
        );
        // A running sequenced gearshift: `Speeds[1]` carries its output face's speed, while the
        // part built from default settings is `Split(0.0)`.
        let seq_state = state(&[("axis", "x"), ("vertical", "false")]);
        let (seq_part, _) = client::kinetic_data(Block::SequencedGearshift, &seq_state, || {
            Some(Compound::new())
        })
        .unwrap();
        let seq = |source, speeds, face| {
            client::on_face(
                Some(Block::SequencedGearshift),
                seq_part,
                &from(source),
                speeds,
                face,
            )
        };
        assert_eq!(seq(Some(Dir::East), [16.0, -32.0], Dir::East), Some(16.0));
        assert_eq!(seq(Some(Dir::East), [16.0, -32.0], Dir::West), Some(-32.0));
        assert_eq!(seq(Some(Dir::West), [16.0, -32.0], Dir::West), Some(16.0));
        assert_eq!(seq(Some(Dir::West), [16.0, -32.0], Dir::East), Some(-32.0));
        assert_eq!(seq(Some(Dir::East), [16.0, 0.0], Dir::West), Some(0.0));
        assert_eq!(seq(Some(Dir::East), [0.0, 0.0], Dir::West), Some(0.0));
        assert_eq!(seq(Some(Dir::East), [16.0, -32.0], Dir::Up), None);
        assert_eq!(seq(None, [16.0, -32.0], Dir::West), Some(16.0));
        let vert_state = state(&[("axis", "x"), ("vertical", "true")]);
        let (vert_part, _) = client::kinetic_data(Block::SequencedGearshift, &vert_state, || {
            Some(Compound::new())
        })
        .unwrap();
        assert_eq!(
            client::on_face(
                Some(Block::SequencedGearshift),
                vert_part,
                &from(Some(Dir::Down)),
                [16.0, 32.0],
                Dir::Up,
            ),
            Some(32.0)
        );
        assert_eq!(
            client::on_face(
                Some(Block::SequencedGearshift),
                vert_part,
                &from(Some(Dir::Down)),
                [16.0, 32.0],
                Dir::East,
            ),
            None
        );
    }

    #[test]
    fn an_addon_part_syncs_only_creates_speed_keys() {
        use crate::glue::kinetics::absent;
        use crate::platform::Tag;
        let data = Compound::from([
            ("rpm".into(), Tag::Int(64)),
            ("Theory".into(), Tag::Float(16f32.to_bits())),
            ("Over".into(), Tag::Byte(1)),
            ("Gen".into(), Tag::Float(64f32.to_bits())),
            ("Freezes".into(), Tag::Int(3)),
            ("KineticState".into(), Tag::Compound(Compound::new())),
        ]);
        let synced = synced_keys(&data);
        assert_eq!(synced.len(), 6);
        assert_eq!(synced.get(&"Theory".into()), data.get(&"Theory".into()));
        assert_eq!(synced.get(&"Over".into()), Some(&Tag::Byte(1)));
        assert_eq!(synced.get(&"Speeds".into()), Some(&absent()));
        assert_eq!(synced.get(&"create:source_face".into()), Some(&absent()));
        assert_eq!(synced.get(&"Gen".into()), data.get(&"Gen".into()));
        assert_eq!(synced.get(&"Freezes".into()), Some(&Tag::Int(3)));
        assert_eq!(
            synced_keys(&Compound::new()).get(&"Freezes".into()),
            Some(&absent())
        );
    }

    #[test]
    fn an_addons_parts_are_the_engines_own() {
        use super::Axis as A;
        let same = |part: KineticPart, engine: Part| {
            assert_eq!(engine_part(part), engine);
        };
        same(KineticPart::shaft(A::X), Part::shaft(Axis::X));
        same(KineticPart::half(Direction::East), Part::half(Dir::East));
        same(KineticPart::gearbox(A::Y), Part::gearbox(Axis::Y));
        same(
            KineticPart::shaft(A::Z).with_cog(Cog::Large),
            Part::cog(Axis::Z, true),
        );
        same(
            KineticPart::shaft(A::Z).with_rotation(Rotation::Split(-1.0)),
            Part::split_shaft(Axis::Z, -1.0),
        );
        let mut ratios = [[0.0; 6]; 6];
        ratios[Dir::East as usize][Dir::Up as usize] = 0.5;
        same(
            KineticPart::shaft(A::Y).with_rotation(Rotation::Faces(ratios)),
            Part {
                rotation: create_engine::kinetics::ShaftRotation::Faces(ratios),
                ..Part::shaft(Axis::Y)
            },
        );
        same(
            KineticPart::shaft(A::X).with_chain(Chain::new(A::Z, true, false).with_modifier(1.5)),
            Part {
                chain: Some(create_engine::kinetics::Chain {
                    along: Axis::Z,
                    positive: true,
                    negative: false,
                    modifier: 1.5,
                }),
                ..Part::shaft(Axis::X)
            },
        );
        let half = KineticPart::half(Direction::Up);
        assert!(half.has_shaft(Direction::Up) && !half.has_shaft(Direction::Down));
        assert_eq!(half.axis, A::Y);
    }

    #[test]
    fn a_face_table_is_built_from_every_source_and_output_pair() {
        use super::Axis as A;
        let rotation = Rotation::faces(|from, to| {
            if from == Direction::East && to == Direction::Up {
                2.0
            } else {
                0.5
            }
        });
        let part = engine_part(KineticPart::shaft(A::Y).with_rotation(rotation));
        let source = Some(Dir::East);
        assert_eq!(part.rotation.modifier(source, Dir::Up), 2.0);
        assert_eq!(part.rotation.modifier(source, Dir::West), 0.5);
        // The face the rotation comes from passes 1, whatever the table says for it.
        assert_eq!(part.rotation.modifier(source, Dir::East), 1.0);
        assert_eq!(part.rotation.modifier(Some(Dir::Down), Dir::Up), 0.5);
    }

    #[test]
    fn figures_that_are_not_finite_or_negative_stress_count_as_nothing() {
        use super::Axis as A;
        let part = engine_part(
            KineticPart::shaft(A::X)
                .generating(f32::NAN, -4.0)
                .with_impact(f32::INFINITY)
                .with_rotation(Rotation::Split(f32::NAN)),
        );
        assert_eq!(
            (part.generated, part.capacity, part.impact),
            (0.0, 0.0, 0.0)
        );
        assert_eq!(
            part.rotation,
            create_engine::kinetics::ShaftRotation::Split(0.0)
        );
        // A face table clamps each entry the same way; the source face still passes 1.
        let faces =
            engine_part(KineticPart::shaft(A::X).with_rotation(Rotation::faces(|_, _| f32::NAN)));
        assert_eq!(
            faces.rotation,
            create_engine::kinetics::ShaftRotation::Faces([[0.0; 6]; 6])
        );
        assert_eq!(faces.rotation.modifier(Some(Dir::East), Dir::East), 1.0);
    }

    #[test]
    fn a_chain_modifier_not_above_zero_counts_as_one() {
        use super::Axis as A;
        for (given, taken) in [
            (0.0, 1.0),
            (-2.0, 1.0),
            (f32::NAN, 1.0),
            (f32::NEG_INFINITY, 1.0),
            (f32::INFINITY, 1.0),
            (1.5, 1.5),
            (2e6, FIGURE_LIMIT),
        ] {
            let part = engine_part(
                KineticPart::shaft(A::X)
                    .with_chain(Chain::new(A::Z, true, false).with_modifier(given)),
            );
            assert_eq!(part.chain.map(|c| c.modifier), Some(taken), "{given}");
        }
    }

    /// `ChainDriveBlock.getConnectionAxis` is always one of the two axes other than the drive's
    /// own: a chain along the part's own axis can't be Create's, and the part is no chain drive.
    #[test]
    fn a_chain_along_the_part_s_own_axis_is_dropped() {
        use super::Axis as A;
        for axis in [A::X, A::Y, A::Z] {
            for along in [A::X, A::Y, A::Z] {
                let part =
                    engine_part(KineticPart::shaft(axis).with_chain(Chain::new(along, true, true)));
                assert_eq!(
                    part.chain.is_some(),
                    along != axis,
                    "{axis:?} along {along:?}"
                );
            }
        }
        // `Chain::new` is a plain chain.
        let chain = Chain::new(A::Y, false, true);
        assert_eq!(
            (chain.along, chain.positive, chain.negative, chain.modifier),
            (A::Y, false, true, 1.0)
        );
    }

    #[test]
    fn huge_figures_count_as_the_limit() {
        use super::Axis as A;
        let part = engine_part(
            KineticPart::shaft(A::X)
                .generating(-f32::MAX, f32::MAX)
                .with_impact(1e30)
                .with_rotation(Rotation::Split(f32::MAX)),
        );
        assert_eq!(
            (part.generated, part.capacity, part.impact),
            (-FIGURE_LIMIT, FIGURE_LIMIT, FIGURE_LIMIT)
        );
        assert_eq!(
            part.rotation,
            create_engine::kinetics::ShaftRotation::Split(FIGURE_LIMIT)
        );
        // A network of a thousand such parts at the speed limit still sums to a finite load.
        let load = 1000.0 * FIGURE_LIMIT * 256.0;
        assert!(load.is_finite());
    }

    #[test]
    fn only_a_namespaced_block_outside_create_and_minecraft_can_be_registered() {
        for ok in ["mymod:motor", "my_mod-2:blocks/motor.v2", "a:b"] {
            assert_eq!(claimable(ok), Ok(()), "{ok}");
        }
        for invalid in [
            "motor",
            ":motor",
            "mymod:",
            "MyMod:motor",
            "mymod:Motor",
            "my mod:motor",
            "mymod:motor:2",
            "my/mod:motor",
            "",
        ] {
            assert_eq!(
                claimable(invalid),
                Err(RegisterPartError::InvalidId {
                    block: invalid.into()
                }),
                "{invalid}"
            );
        }
        for reserved in ["create:shaft", "minecraft:furnace", "create:anything_new"] {
            assert_eq!(
                claimable(reserved),
                Err(RegisterPartError::ReservedNamespace {
                    block: reserved.into()
                }),
                "{reserved}"
            );
        }
        let message = claimable("create:shaft").unwrap_err().to_string();
        assert!(message.contains("create:shaft"), "{message}");
    }

    const ADDON_MOTOR: [i32; 3] = [-1, 64, 0];

    /// Another mod's motor at 16 RPM beside a Create shaft it turns, its block entity loaded
    /// with `data` (`block_entity_on_load`), then solved.
    fn addon_motor_loaded(data: &Compound) {
        addon_motor_loaded_at(16.0, data);
    }

    /// [`addon_motor_loaded`], its mod giving `rpm` now.
    fn addon_motor_loaded_at(rpm: f32, data: &Compound) {
        with_world(|w| {
            let motor = KineticPart::half(Direction::East).generating(rpm, 4.0);
            w.set_addon_part(0, ADDON_MOTOR, Some(engine_part(motor)));
            crate::glue::kinetics::restore_addon_state(w, 0, ADDON_MOTOR, data);
            w.dims[0].kinetics.set(
                MOTOR,
                Part {
                    impact: 1.0,
                    ..Part::shaft(Axis::X)
                },
            );
            w.dims[0].kinetics.solve(&mut Vec::new());
        });
    }

    #[test]
    fn an_addon_part_saves_creates_keys_its_mod_dropped_or_left_stale() {
        use crate::platform::Tag;
        let tag = with_test_world(world(), || {
            addon_motor_loaded(&Compound::new());
            // The mod rewrote its data: its own key, Create's gone or stale.
            let mut tag = Compound::from([
                ("rpm".into(), Tag::Int(16)),
                ("Theory".into(), Tag::Float(99f32.to_bits())),
                ("Speeds".into(), Tag::String("stale".into())),
            ]);
            crate::glue::kinetics::write_addon_fields(0, ADDON_MOTOR, &mut tag);
            tag
        });
        assert_eq!(tag.get(&"rpm".into()), Some(&Tag::Int(16)));
        assert_eq!(
            tag.get(&"Theory".into()),
            Some(&Tag::Float(16f32.to_bits()))
        );
        assert_eq!(
            tag.get(&"Speeds".into()),
            Some(&Tag::List(vec![
                Tag::Float(16f32.to_bits()),
                Tag::Float(0f32.to_bits())
            ]))
        );
        assert_eq!(tag.get(&"Gen".into()), Some(&Tag::Float(16f32.to_bits())));
        assert!(matches!(
            tag.get(&"KineticState".into()),
            Some(Tag::Compound(_))
        ));
        // Loaded again from what was saved.
        with_test_world(world(), || {
            addon_motor_loaded(&tag);
            assert_eq!(read_dim(0, |k| k.speed(MOTOR)), Some(16.0));
        });
        // A generator turned by a faster motor saves its own generated speed in `Gen`, not the
        // faster speed it turns at.
        let driven_gen = with_test_world(world(), || {
            with_world(|w| {
                let slow = KineticPart::half(Direction::East).generating(16.0, 4.0);
                let fast = Part {
                    generated: 64.0,
                    capacity: 8.0,
                    ..Part::half(Dir::West)
                };
                w.set_addon_part(0, ADDON_MOTOR, Some(engine_part(slow)));
                w.dims[0].kinetics.set(MOTOR, fast);
                w.dims[0].kinetics.solve(&mut Vec::new());
            });
            let mut tag = Compound::new();
            crate::glue::kinetics::write_addon_fields(0, ADDON_MOTOR, &mut tag);
            tag
        });
        assert_eq!(
            driven_gen.get(&"Theory".into()),
            Some(&Tag::Float(64f32.to_bits()))
        );
        assert_eq!(
            driven_gen.get(&"Gen".into()),
            Some(&Tag::Float(16f32.to_bits()))
        );
    }

    #[test]
    fn an_addon_saved_with_no_part_drops_creates_saved_keys_and_rejoins_cleanly() {
        use crate::platform::Tag;
        const LOAD: [i32; 3] = [1, 64, 0];
        let motor = || engine_part(KineticPart::half(Direction::East).generating(16.0, 8.0));
        let load = || engine_part(KineticPart::shaft(super::Axis::X).with_impact(6.0));
        // 1. Motor + shaft + addon load running together, then saved.
        let (motor_tag, shaft_saved, load_tag) = with_test_world(world(), || {
            with_world(|w| {
                w.set_addon_part(0, ADDON_MOTOR, Some(motor()));
                w.dims[0].kinetics.set(MOTOR, Part::shaft(Axis::X));
                w.set_addon_part(0, LOAD, Some(load()));
                w.dims[0].kinetics.solve(&mut Vec::new());
            });
            let mut motor_tag = Compound::from([("own".into(), Tag::Int(1))]);
            let mut load_tag = Compound::from([("own".into(), Tag::Int(2))]);
            crate::glue::kinetics::write_addon_fields(0, ADDON_MOTOR, &mut motor_tag);
            crate::glue::kinetics::write_addon_fields(0, LOAD, &mut load_tag);
            let shaft_saved = read_dim(0, |k| k.saved_state(MOTOR)).unwrap();
            // 2. The load's callback returns None before a save: its stale saved keys are dropped,
            // while its own data stays.
            with_world(|w| {
                w.set_addon_part(0, LOAD, None);
                w.dims[0].kinetics.solve(&mut Vec::new());
            });
            crate::glue::kinetics::write_addon_fields(0, LOAD, &mut load_tag);
            assert_eq!(load_tag.get(&"own".into()), Some(&Tag::Int(2)));
            assert!(!load_tag.contains_key(&"KineticState".into()));
            assert!(!load_tag.contains_key(&"create:part".into()));
            assert!(!load_tag.contains_key(&"Gen".into()));
            // Save motor and shaft after the load left.
            crate::glue::kinetics::write_addon_fields(0, ADDON_MOTOR, &mut motor_tag);
            let shaft_saved = read_dim(0, |k| k.saved_state(MOTOR)).unwrap_or(shaft_saved);
            (motor_tag, shaft_saved, load_tag)
        });
        // 3. On the next load the load's callback returns a part again, loading BEFORE the motor.
        with_test_world(world(), || {
            with_world(|w| {
                w.set_addon_part(0, LOAD, Some(load()));
                crate::glue::kinetics::restore_addon_state(w, 0, LOAD, &load_tag);
                w.dims[0].kinetics.set(MOTOR, Part::shaft(Axis::X));
                w.restore_kinetic_state(0, MOTOR, shaft_saved);
                w.set_addon_part(0, ADDON_MOTOR, Some(motor()));
                crate::glue::kinetics::restore_addon_state(w, 0, ADDON_MOTOR, &motor_tag);
                for _ in 0..4 {
                    w.dims[0].kinetics.solve(&mut Vec::new());
                }
            });
            assert_eq!(read_dim(0, |k| k.speed(LOAD)), Some(16.0));
            assert_eq!(
                read_dim(0, |k| k.network(LOAD)),
                Some((16.0, 96.0, 128.0, false))
            );
            assert_eq!(
                read_dim(0, |k| k.network_totals(ADDON_MOTOR)),
                Some((96.0, 128.0))
            );
        });
    }

    #[test]
    fn an_addon_motor_loads_at_the_speed_its_mod_gives_now() {
        let saved = with_test_world(world(), || {
            addon_motor_loaded(&Compound::new());
            let mut tag = Compound::new();
            crate::glue::kinetics::write_addon_fields(0, ADDON_MOTOR, &mut tag);
            tag
        });
        for rpm in [64.0, 8.0, -16.0] {
            with_test_world(world(), || {
                addon_motor_loaded_at(rpm, &saved);
                with_world(|w| {
                    for _ in 0..4 {
                        w.dims[0].kinetics.solve(&mut Vec::new());
                    }
                });
                assert_eq!(read_dim(0, |k| k.speed(ADDON_MOTOR)), Some(rpm), "{rpm}");
                assert_eq!(read_dim(0, |k| k.speed(MOTOR)), Some(rpm), "{rpm}");
            });
        }
    }

    /// `KineticBlockEntity.write` keeps the sequence: a part saved in the middle of its turn, and
    /// what it turns, come back with it, one saved at rest with none, and a part from a save
    /// made before it owned its sequence goes on turning.
    #[test]
    fn a_part_saved_in_the_middle_of_its_turn_keeps_its_sequence() {
        let turning = KineticPart::half(Direction::East)
            .generating(16.0, 4.0)
            .with_sequence(Some(Sequence::angle(90.0, 16.0)));
        let (context, relative) = engine_sequence(Sequence::angle(90.0, 16.0));
        let limits = || {
            read_dim(0, |k| {
                Some([ADDON_MOTOR, MOTOR].map(|p| k.sequence_limit(p, false)))
            })
        };
        let load = |sequence, tag: &Compound, shaft| {
            with_world(|w| {
                w.set_addon_part(0, ADDON_MOTOR, Some(engine_part(turning)));
                w.dims[0]
                    .kinetics
                    .set_sequence_context(ADDON_MOTOR, sequence);
                crate::glue::kinetics::restore_addon_state(w, 0, ADDON_MOTOR, tag);
                w.dims[0].kinetics.set(MOTOR, Part::shaft(Axis::X));
                if let Some(shaft) = shaft {
                    w.restore_kinetic_state(0, MOTOR, shaft);
                }
            });
        };
        let solve = || with_world(|w| w.dims[0].kinetics.solve(&mut Vec::new()));
        for (sequence, limit) in [(Some((context, relative)), Some(90.0)), (None, None)] {
            let (tag, shaft) = with_test_world(world(), || {
                load(sequence, &Compound::new(), None);
                solve();
                assert_eq!(limits(), Some([limit; 2]));
                let mut tag = Compound::new();
                crate::glue::kinetics::write_addon_fields(0, ADDON_MOTOR, &mut tag);
                (tag, read_dim(0, |k| k.saved_state(MOTOR)).unwrap())
            });
            let mut before = tag.clone();
            let Some(crate::platform::Tag::Compound(part)) = before.get_mut(&"create:part".into())
            else {
                panic!("no saved part: {before:?}");
            };
            assert!(part.remove(&"OwnSequence".into()).is_some());
            for tag in [tag, before] {
                with_test_world(world(), || {
                    load(None, &tag, Some(shaft));
                    for _ in 0..4 {
                        solve();
                        assert_eq!(limits(), Some([limit; 2]));
                        assert_eq!(read_dim(0, |k| k.speed(MOTOR)), Some(16.0));
                    }
                });
            }
        }
    }

    #[test]
    fn an_addon_motor_loading_at_a_new_speed_counts_its_network_once() {
        // The motor and the part it turns saved, then loaded in either order with the motor at
        // the speed its mod gives now, and saved again: each time the network counts the
        // motor's capacity and the load's stress at the speed they turn at, once.
        let save = || {
            let mut tag = Compound::new();
            crate::glue::kinetics::write_addon_fields(0, ADDON_MOTOR, &mut tag);
            (tag, read_dim(0, |k| k.saved_state(MOTOR)).unwrap())
        };
        for motor_first in [true, false] {
            let mut saved = with_test_world(world(), || {
                addon_motor_loaded(&Compound::new());
                save()
            });
            for rpm in [-16.0, 64.0, 8.0, 8.0, 16.0] {
                saved = with_test_world(world(), || {
                    with_world(|w| {
                        let load = || Part {
                            impact: 1.0,
                            ..Part::shaft(Axis::X)
                        };
                        if !motor_first {
                            w.dims[0].kinetics.set(MOTOR, load());
                            w.restore_kinetic_state(0, MOTOR, saved.1);
                        }
                        let motor = KineticPart::half(Direction::East).generating(rpm, 4.0);
                        w.set_addon_part(0, ADDON_MOTOR, Some(engine_part(motor)));
                        crate::glue::kinetics::restore_addon_state(w, 0, ADDON_MOTOR, &saved.0);
                        if motor_first {
                            w.dims[0].kinetics.set(MOTOR, load());
                            w.restore_kinetic_state(0, MOTOR, saved.1);
                        }
                        for _ in 0..4 {
                            w.dims[0].kinetics.solve(&mut Vec::new());
                        }
                    });
                    let at = format!("{rpm} RPM, motor first {motor_first}");
                    let figures = read_dim(0, |k| k.network(MOTOR));
                    let right = (rpm, rpm.abs(), 4.0 * rpm.abs(), false);
                    assert_eq!(figures, Some(right), "{at}");
                    let totals = read_dim(0, |k| k.network_totals(ADDON_MOTOR));
                    assert_eq!(totals, Some((rpm.abs(), 4.0 * rpm.abs())), "{at}");
                    save()
                });
            }
        }
    }

    #[test]
    fn an_addon_part_loaded_without_creates_keys_or_with_unreadable_ones_turns_again() {
        use crate::platform::Tag;
        let unreadable = [
            Compound::new(),
            Compound::from([("KineticState".into(), Tag::Int(3))]),
            Compound::from([(
                "KineticState".into(),
                Tag::Compound(Compound::from([("0".into(), Tag::String("?".into()))])),
            )]),
        ];
        for data in unreadable {
            with_test_world(world(), || {
                addon_motor_loaded(&data);
                assert_eq!(read_dim(0, |k| k.speed(ADDON_MOTOR)), Some(16.0));
                assert_eq!(read_dim(0, |k| k.speed(MOTOR)), Some(16.0));
            });
        }
    }

    #[test]
    fn an_addon_motor_drives_create_and_reads_as_create_does() {
        with_test_world(world(), || {
            with_world(|w| {
                let motor = KineticPart::half(Direction::East)
                    .generating(16.0, 4.0)
                    .with_impact(0.0);
                w.set_addon_part(0, ADDON_MOTOR, Some(engine_part(motor)));
                w.dims[0].kinetics.set(
                    MOTOR,
                    Part {
                        impact: 1.0,
                        ..Part::shaft(Axis::X)
                    },
                );
                w.dims[0].kinetics.solve(&mut Vec::new());
            });
            assert_eq!(read_dim(0, |k| k.speed(ADDON_MOTOR)), Some(16.0));
            assert_eq!(read_dim(0, |k| k.speed(MOTOR)), Some(16.0));
            assert_eq!(
                read_dim(0, |k| stress_of(k, ADDON_MOTOR)),
                Some(Stress {
                    applied: 16.0,
                    capacity: 64.0,
                    overstressed: false,
                })
            );
        });
    }

    #[test]
    fn an_addon_face_table_turns_creates_shafts_at_its_ratios() {
        use super::Axis as A;
        let (east, up) = ([2, 64, 0], [1, 64 + 1, 0]);
        with_test_world(world(), || {
            with_world(|w| {
                // A six-way gearbox: half speed out of the face opposite its source, twice out
                // of the other four.
                let mut six_way =
                    KineticPart::shaft(A::X).with_rotation(Rotation::faces(|from, to| {
                        if from.opposite() == to { 0.5 } else { 2.0 }
                    }));
                six_way.shafts = [true; 6];
                w.set_addon_part(0, SHAFT, Some(engine_part(six_way)));
                let k = &mut w.dims[0].kinetics;
                k.set(
                    MOTOR,
                    Part {
                        generated: 16.0,
                        capacity: 64.0,
                        ..Part::shaft(Axis::X)
                    },
                );
                k.set(east, Part::shaft(Axis::X));
                k.set(up, Part::shaft(Axis::Y));
                k.solve(&mut Vec::new());
            });
            let level = overworld();
            let face = |d| face_speed(&RUNNING, level, SHAFT, d);
            assert_eq!(face(Direction::West), Some(16.0), "its source");
            assert_eq!(face(Direction::East), Some(8.0));
            assert_eq!(face(Direction::Up), Some(32.0));
            assert_eq!(speed(&RUNNING, level, east), Some(8.0));
            assert_eq!(speed(&RUNNING, level, up), Some(32.0));
        });
    }

    #[test]
    fn nothing_is_read_without_a_world() {
        let level = FakeHost::new().level.level();
        assert_eq!(speed(&RUNNING, level, SHAFT), None);
        assert_eq!(theoretical_speed(level, SHAFT), None);
    }

    fn state(props: &[(&str, &str)]) -> StateInfo {
        StateInfo::read(props.iter().copied())
    }

    fn synced(speed: f32, over: bool) -> Compound {
        Compound::from([
            (
                SPEEDS.into(),
                Tag::List(vec![
                    Tag::Float(speed.to_bits()),
                    Tag::Float(0f32.to_bits()),
                ]),
            ),
            (THEORY.into(), Tag::Float(16f32.to_bits())),
            (OVER.into(), Tag::Byte(i8::from(over))),
        ])
    }

    #[test]
    fn a_client_reads_every_belt_segment() {
        // A belt's middle has no pulley and no shaft, but it is a kinetic block entity still.
        for part in ["start", "middle", "end", "pulley"] {
            let belt = state(&[
                ("facing", "east"),
                ("slope", "horizontal"),
                ("part", part),
                ("casing", "false"),
            ]);
            let data = client::kinetic_data(Block::Belt, &belt, || Some(synced(16.0, false)));
            assert_eq!(data.map(|(_, d)| d), Some(synced(16.0, false)), "{part}");
        }
    }

    #[test]
    fn a_client_reads_nothing_off_a_kinetic_block_or_before_its_data() {
        let shaft = state(&[("axis", "x")]);
        assert_eq!(
            client::kinetic_data(Block::Shaft, &shaft, || None::<Compound>),
            None,
            "nothing sent yet"
        );
        assert_eq!(
            client::kinetic_data(Block::Shaft, &StateInfo::default(), || Some(synced(
                16.0, false
            ))),
            None,
            "a shaft's state without an axis is no part"
        );
    }

    #[test]
    fn a_client_reads_what_was_sent() {
        let data = synced(0.0, true);
        assert_eq!(crate::glue::kinetics::theory_of(&data), (16.0, true));
        assert_eq!(
            crate::glue::kinetics::displayed_speeds(&synced(16.0, false), true),
            [0.0; 2],
            "frozen"
        );
    }

    #[test]
    fn with_propagation_enforces_slots_offsets_ratios_and_channels() {
        use super::Axis as A;
        let settle = |k: &mut Kinetics| {
            let mut events = Vec::new();
            for _ in 0..3 {
                k.advance();
                k.solve(&mut events);
            }
            assert!(
                !events
                    .iter()
                    .any(|e| matches!(e, create_engine::kinetics::Event::Break { .. }))
            );
        };

        // 8-slot limit: 9th declaration is ignored.
        with_test_world(world(), || {
            let level = overworld();
            with_world(|w| {
                let mut hub = KineticPart::shaft(A::Z).generating(16.0, 16.0);
                for x in 1..=9 {
                    hub = hub.with_propagation("test:bus", [x, 0, 0], 1.0);
                }
                w.set_addon_part(0, [0, 64, 0], Some(engine_part(hub)));
                w.dims[0]
                    .kinetics
                    .set_propagation([0, 64, 0], hub.propagation.into_iter().flatten());
                for x in 1..=9 {
                    let spoke =
                        KineticPart::shaft(A::Z).with_propagation("test:bus", [-x, 0, 0], 1.0);
                    w.set_addon_part(0, [x, 64, 0], Some(engine_part(spoke)));
                    w.dims[0]
                        .kinetics
                        .set_propagation([x, 64, 0], spoke.propagation.into_iter().flatten());
                }
                settle(&mut w.dims[0].kinetics);
            });
            for x in 1..=8 {
                assert_eq!(theoretical_speed(level, [x, 64, 0]), Some(16.0), "slot {x}");
            }
            assert_eq!(
                theoretical_speed(level, [9, 64, 0]),
                Some(0.0),
                "9th slot ignored"
            );
        });

        // Duplicate offsets: first valid declaration wins; invalid preceding one does not block valid one.
        with_test_world(world(), || {
            let level = overworld();
            with_world(|w| {
                let drv = KineticPart::shaft(A::Z)
                    .generating(16.0, 8.0)
                    .with_propagation("test:dup", [3, 0, 0], 0.0)
                    .with_propagation("test:dup", [3, 0, 0], 5.0)
                    .with_propagation("test:dup", [3, 0, 0], -5.0);
                let recv = KineticPart::shaft(A::Z).with_propagation("test:dup", [-3, 0, 0], 0.2);
                w.set_addon_part(0, [0, 64, 0], Some(engine_part(drv)));
                w.dims[0]
                    .kinetics
                    .set_propagation([0, 64, 0], drv.propagation.into_iter().flatten());
                w.set_addon_part(0, [3, 64, 0], Some(engine_part(recv)));
                w.dims[0]
                    .kinetics
                    .set_propagation([3, 64, 0], recv.propagation.into_iter().flatten());
                settle(&mut w.dims[0].kinetics);
            });
            assert_eq!(theoretical_speed(level, [3, 64, 0]), Some(80.0));
        });

        // Offset bounds (±64 accepted, ±65 rejected) and ratio bounds (1e-6 / 1e6 accepted).
        with_test_world(world(), || {
            let level = overworld();
            with_world(|w| {
                let drv_min = KineticPart::shaft(A::Z)
                    .generating(100.0, 8.0)
                    .with_propagation("test:bounds", [64, -64, 64], 1e-6)
                    .with_propagation("test:bounds", [65, 0, 0], 1.0)
                    .with_propagation("test:bounds", [-65, 0, 0], 1.0)
                    .with_propagation("test:bounds", [0, -65, 0], 1.0)
                    .with_propagation("test:bounds", [0, 0, -65], 1.0);
                let drv_max = KineticPart::shaft(A::Z)
                    .generating(0.0001, 8.0)
                    .with_propagation("test:bounds", [-64, 64, -64], 1e6);
                let recv_min =
                    KineticPart::shaft(A::Z).with_propagation("test:bounds", [-64, 64, -64], 1e6);
                let recv_max =
                    KineticPart::shaft(A::Z).with_propagation("test:bounds", [64, -64, 64], 1e-6);
                for (pos, part) in [
                    ([0, 64, 0], drv_min),
                    ([64, 0, 64], recv_min),
                    ([0, 200, 0], drv_max),
                    ([-64, 264, -64], recv_max),
                    (
                        [65, 64, 0],
                        KineticPart::shaft(A::Z).with_propagation("test:bounds", [-65, 0, 0], 1.0),
                    ),
                    (
                        [-65, 64, 0],
                        KineticPart::shaft(A::Z).with_propagation("test:bounds", [65, 0, 0], 1.0),
                    ),
                    (
                        [0, -1, 0],
                        KineticPart::shaft(A::Z).with_propagation("test:bounds", [0, 65, 0], 1.0),
                    ),
                    (
                        [0, 64, -65],
                        KineticPart::shaft(A::Z).with_propagation("test:bounds", [0, 0, 65], 1.0),
                    ),
                ] {
                    w.set_addon_part(0, pos, Some(engine_part(part)));
                    w.dims[0]
                        .kinetics
                        .set_propagation(pos, part.propagation.into_iter().flatten());
                }
                settle(&mut w.dims[0].kinetics);
            });
            assert_eq!(theoretical_speed(level, [64, 0, 64]), Some(100.0 * 1e-6));
            assert_eq!(theoretical_speed(level, [-64, 264, -64]), Some(100.0));
            assert_eq!(theoretical_speed(level, [65, 64, 0]), Some(0.0));
            assert_eq!(theoretical_speed(level, [-65, 64, 0]), Some(0.0));
            assert_eq!(theoretical_speed(level, [0, -1, 0]), Some(0.0));
            assert_eq!(theoretical_speed(level, [0, 64, -65]), Some(0.0));
        });

        // Rejected declarations: -0.0, NaN, ±inf, empty channel.
        for (channel, ratio) in [
            ("test:bad", -0.0_f32),
            ("test:bad", f32::NAN),
            ("test:bad", f32::INFINITY),
            ("test:bad", f32::NEG_INFINITY),
            ("", 1.0),
        ] {
            with_test_world(world(), || {
                let level = overworld();
                with_world(|w| {
                    let drv = KineticPart::shaft(A::Z)
                        .generating(16.0, 8.0)
                        .with_propagation(channel, [3, 0, 0], ratio);
                    let recv = KineticPart::shaft(A::Z).with_propagation(channel, [-3, 0, 0], 1.0);
                    w.set_addon_part(0, [0, 64, 0], Some(engine_part(drv)));
                    w.dims[0]
                        .kinetics
                        .set_propagation([0, 64, 0], drv.propagation.into_iter().flatten());
                    w.set_addon_part(0, [3, 64, 0], Some(engine_part(recv)));
                    w.dims[0]
                        .kinetics
                        .set_propagation([3, 64, 0], recv.propagation.into_iter().flatten());
                    settle(&mut w.dims[0].kinetics);
                });
                assert_eq!(
                    theoretical_speed(level, [3, 64, 0]),
                    Some(0.0),
                    "{channel:?} {ratio}"
                );
            });
        }
    }

    #[test]
    fn client_spin_phase_uses_exact_angle_and_sanitizes_non_finite() {
        use crate::platform::{
            BlockEntityDrawContext, BlockState, CubeFace, FluidBoxOptions, FluidStack,
            ItemDisplayContext, ItemStack, ModelError, ModelPart, ModelRef, RenderTypeRef,
            TerrainModelOptions, Text, TextFormError,
        };

        #[derive(Default)]
        struct Spins(Vec<([f32; 3], [f32; 3], f32, f32)>);

        impl BlockEntityDrawContext for Spins {
            fn push(&mut self) {}
            fn pop(&mut self) {}
            fn translate(&mut self, _: [f32; 3]) {}
            fn rotate_about(&mut self, _: [f32; 3], _: f32, _: [f32; 3]) {}
            fn scale(&mut self, _: [f32; 3]) {}
            fn keep(&mut self) {}
            fn partial(&self) -> f32 {
                0.0
            }
            fn game_time(&self) -> i64 {
                0
            }
            fn animation_time(&self) -> f64 {
                0.0
            }
            fn light(&self) -> u32 {
                0
            }
            fn set_light(&mut self, _: u32) {}
            fn level_light(&mut self) {}
            fn unlit(&mut self, _: bool) {}
            fn quad(&mut self, _: &str, _: [[f32; 3]; 4], _: [f32; 4], _: u32) -> bool {
                true
            }
            fn textured_quad(
                &mut self,
                _: RenderTypeRef,
                _: [[f32; 3]; 4],
                _: [[f32; 2]; 4],
                _: u32,
            ) -> bool {
                true
            }
            fn cube(
                &mut self,
                _: [f32; 3],
                _: [f32; 3],
                _: [Option<CubeFace<'_>>; 6],
                _: u32,
            ) -> bool {
                true
            }
            fn block(&mut self, _: BlockState) -> bool {
                true
            }
            fn item(
                &mut self,
                _: &ItemStack,
                _: ItemDisplayContext,
                _: Option<f32>,
                _: i32,
            ) -> bool {
                true
            }
            fn spin(&mut self, axis: [f32; 3], pivot: [f32; 3], rate: f32, phase: f32) {
                self.0.push((axis, pivot, rate, phase));
            }
            fn still(&mut self) {}
            fn model(&mut self, _: ModelRef, _: u32) -> Result<(), ModelError> {
                Ok(())
            }
            fn terrain_model(
                &mut self,
                _: ModelRef,
                _: TerrainModelOptions<'_>,
            ) -> Result<(), ModelError> {
                Ok(())
            }
            fn text(
                &mut self,
                _: &Text,
                _: [f32; 2],
                _: u32,
                _: bool,
                _: Option<u32>,
            ) -> Result<f32, TextFormError> {
                Ok(0.0)
            }
            fn text_width(&self, _: &Text) -> f32 {
                0.0
            }
            fn model_part(&mut self, _: &ModelPart, _: &str, _: u32) -> bool {
                true
            }
            fn fluid_box(&mut self, _: &FluidStack, _: [f32; 6], _: FluidBoxOptions) {}
        }

        let mut spins = Spins::default();
        client::spin(&mut spins, [0, 64, 0], super::Axis::X, Cog::None, 32.0);
        client::spin_phase(&mut spins, super::Axis::X, 32.0, 180.0 + 22.5);
        client::spin_phase(&mut spins, super::Axis::Y, f32::NAN, f32::INFINITY);
        client::spin_phase(&mut spins, super::Axis::Z, -16.0, 45.0);
        assert_eq!(
            spins.0,
            vec![
                ([1.0, 0.0, 0.0], [0.5; 3], 32.0 * 0.3, 22.5),
                ([1.0, 0.0, 0.0], [0.5; 3], 32.0 * 0.3, 202.5),
                ([0.0, 1.0, 0.0], [0.5; 3], 0.0, 0.0),
                ([0.0, 0.0, 1.0], [0.5; 3], -16.0 * 0.3, 45.0),
            ]
        );
    }
}
