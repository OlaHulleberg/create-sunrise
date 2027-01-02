//! Rotation networks, after Create's `RotationPropagator`, `KineticNetwork` and `KineticBlockEntity`.
//!
//! Per-node sources and network identities follow Create's block entity propagation.

mod extra;
pub use extra::{Ignored, Propagation};
mod gearshift;
mod legacy_load;
mod networks;
use legacy_load::LoadOrigin;
#[cfg(test)]
mod away;
mod propagation;
mod scheduling;
mod state;
use networks::TorquePropagator;
use state::KineticState;
pub use state::{SavedKineticState, SavedNetwork};

use crate::block_entity_order::{BlockEntityOrder, View};
use crate::pos::{saturating_add as add, saturating_sub as sub};

/// Maps whose order is the same in every run: Java's walk theirs by identity hash.
type HashMap<K, V> = std::collections::HashMap<K, V, SameOrder>;
type HashSet<T> = std::collections::HashSet<T, SameOrder>;
type SameOrder = std::hash::BuildHasherDefault<std::hash::DefaultHasher>;

/// What a server's settings say of every network (`CKinetics`).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rules {
    /// `maxRotationSpeed`
    max_speed: f32,
    /// `disableStress` (`StressImpact.isEnabled`)
    no_stress: bool,
    /// `kineticValidationFrequency`
    validation: u64,
}

impl From<&crate::config::Server> for Rules {
    fn from(s: &crate::config::Server) -> Rules {
        Rules {
            max_speed: s.max_rotation_speed as f32,
            no_stress: s.disable_stress,
            validation: s.kinetic_validation_frequency as u64,
        }
    }
}

impl Default for Rules {
    fn default() -> Rules {
        Rules::from(&crate::config::Server::default())
    }
}

impl Rules {
    /// `overStressed = capacity < stress && StressImpact.isEnabled()`.
    fn overstressed(&self, capacity: f32, stress: f32) -> bool {
        capacity < stress && !self.no_stress
    }
}

/// `RotationPropagator.MAX_FLICKER_SCORE`: a part whose flicker score is past this breaks when
/// speed next reaches it.
pub const MAX_FLICKER_SCORE: i32 = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    pub fn of(v: [i32; 3], axis: Axis) -> i32 {
        match axis {
            Axis::X => v[0],
            Axis::Y => v[1],
            Axis::Z => v[2],
        }
    }
}

/// Vanilla's `Direction`, in its data order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dir {
    Down,
    Up,
    North,
    South,
    West,
    East,
}

impl Dir {
    pub const ALL: [Dir; 6] = [
        Dir::Down,
        Dir::Up,
        Dir::North,
        Dir::South,
        Dir::West,
        Dir::East,
    ];

    pub fn offset(self) -> [i32; 3] {
        match self {
            Dir::Down => [0, -1, 0],
            Dir::Up => [0, 1, 0],
            Dir::North => [0, 0, -1],
            Dir::South => [0, 0, 1],
            Dir::West => [-1, 0, 0],
            Dir::East => [1, 0, 0],
        }
    }
    pub fn axis(self) -> Axis {
        match self {
            Dir::Down | Dir::Up => Axis::Y,
            Dir::North | Dir::South => Axis::Z,
            Dir::West | Dir::East => Axis::X,
        }
    }
    pub fn positive(self) -> bool {
        matches!(self, Dir::Up | Dir::South | Dir::East)
    }
    pub fn opposite(self) -> Dir {
        match self {
            Dir::Down => Dir::Up,
            Dir::Up => Dir::Down,
            Dir::North => Dir::South,
            Dir::South => Dir::North,
            Dir::West => Dir::East,
            Dir::East => Dir::West,
        }
    }
    pub fn bit(self) -> u8 {
        1 << self as u8
    }
    /// The place in [`Dir::ALL`], vanilla's data order, as saves and wire messages hold it.
    pub fn index(self) -> i32 {
        self as i32
    }
    /// The direction at `i` in [`Dir::ALL`]; none for any other number.
    pub fn from_index(i: i32) -> Option<Dir> {
        usize::try_from(i)
            .ok()
            .and_then(|i| Dir::ALL.get(i).copied())
    }
    pub fn from_offset(o: [i32; 3]) -> Option<Dir> {
        Dir::ALL.into_iter().find(|d| d.offset() == o)
    }
    /// `Direction.getNearest`: the direction closest to `o` (the greatest dot product), the
    /// first in [`Dir::ALL`] of equals, whatever the distance; north for no offset.
    pub fn nearest(o: [i32; 3]) -> Dir {
        let mut nearest = (Dir::North, 0);
        for d in Dir::ALL {
            let dot: i64 = d
                .offset()
                .into_iter()
                .zip(o)
                .map(|(a, b)| i64::from(a) * i64::from(b))
                .sum();
            if dot > nearest.1 {
                nearest = (d, dot);
            }
        }
        nearest.0
    }
    pub fn from_axis(axis: Axis, positive: bool) -> Dir {
        match (axis, positive) {
            (Axis::X, true) => Dir::East,
            (Axis::X, false) => Dir::West,
            (Axis::Y, true) => Dir::Up,
            (Axis::Y, false) => Dir::Down,
            (Axis::Z, true) => Dir::South,
            (Axis::Z, false) => Dir::North,
        }
    }
}

/// Create's `KineticBlockEntity.convertToDirection`: a setting (a motor's RPM) as speed along the
/// axis of the face it turns, negated for a face on the axis' negative side.
pub fn convert_to_direction(speed: f32, facing: Dir) -> f32 {
    if facing.positive() { speed } else { -speed }
}

/// Create's `convertToAngular`: RPM as degrees per tick.
pub fn convert_to_angular(rpm: f32) -> f32 {
    rpm * 360.0 / 60.0 / 20.0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cog {
    None,
    Small,
    Large,
}

/// Create's DirectionalShaftHalvesBlockEntity shaft modifiers; speed stays in the source frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ShaftRotation {
    Straight,
    Gearbox,
    Split(f32),
    /// A ratio for each pair of faces, `ratios[from][to]`, by [`Dir`] index: what a block
    /// whose `getRotationSpeedModifier(from, to)` follows no Create pattern needs (a six-way
    /// gearbox's axis speeds, a cross connector). The source face always passes 1.
    Faces([[f32; 6]; 6]),
}
impl ShaftRotation {
    /// RotationPropagator.getAxisModifier: no source yet means modifier one.
    pub fn modifier(self, source: Option<Dir>, face: Dir) -> f32 {
        let Some(source) = source else { return 1.0 };
        match self {
            Self::Straight => 1.0,
            Self::Split(m) => {
                if face == source {
                    1.0
                } else {
                    m
                }
            }
            Self::Gearbox => {
                if face.axis() == source.axis() {
                    if face == source { 1.0 } else { -1.0 }
                } else if face.positive() == source.positive() {
                    -1.0
                } else {
                    1.0
                }
            }
            Self::Faces(ratios) => {
                if face == source {
                    1.0
                } else {
                    ratios[source as usize][face as usize]
                }
            }
        }
    }
}

/// One kinetic part as the solver sees it: what it connects to and what it adds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    /// Generator initialization entry point used when a saved entity returns.
    pub initialization: GeneratorInitialization,
    /// KineticBlockEntity subclass notification after setSpeed.
    pub speed_changed: SpeedChanged,
    /// The rotation axis.
    pub axis: Axis,
    /// Faces with a shaft end (`Dir::bit`), Create's `hasShaftTowards`.
    pub shafts: u8,
    /// Source-relative shaft behaviour (`RotationPropagator.getAxisModifier`).
    pub rotation: ShaftRotation,
    pub cog: Cog,
    /// RPM this part generates, signed along its axis (0 for none).
    pub generated: f32,
    /// Stress capacity per RPM of generated speed (SU).
    pub capacity: f32,
    /// Stress impact per RPM (SU).
    pub impact: f32,
    /// A belt segment's controller (its chain's start): segments of one belt turn together
    /// (`BeltBlockEntity.propagateRotationTo`).
    pub belt: Option<[i32; 3]>,
    /// Shafts that are a belt segment's pulley, which `BeltBlock.hasShaftTowards` finds through
    /// the level's block entity (`hasPulley`): a removed segment has none.
    pub pulley: bool,
    /// A sloped belt segment reaches its neighbours on the slope, across an edge
    /// (`BeltBlockEntity.canPropagateDiagonally`).
    pub diagonal: bool,
    /// An encased chain drive's chain to its neighbours (`ChainDriveBlock`).
    pub chain: Option<Chain>,
    /// A speed set across to another part instead of a ratio: a rotation speed controller's.
    pub couple: Option<Couple>,
    /// Whether copySequenceContextFrom inherits or is overridden with a no-op.
    /// The context value itself lives only in KineticState.seq (and its saved record).
    pub context: SequenceContextSource,
    /// A gantry shaft or carriage, which a powered shaft and the carriage on it join across
    /// (`GantryShaftBlockEntity.isCustomConnection`, `propagateRotationTo`).
    pub gantry: Option<Gantry>,
}

/// Server-side onSpeedChanged callback owned by the kinetic entity subclass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeedChanged {
    Base,
    /// StressGaugeBlockEntity refreshes its cached network size and clears networkDirty.
    StressGauge,
    /// SequencedGearshiftBlockEntity re-times or ends its running instruction.
    Sequencer,
}

/// CreativeMotorBlockEntity.initialize updates generation on every load; hand cranks
/// inherit KineticBlockEntity.initialize and only change generation on use/expiry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeneratorInitialization {
    EveryLoad,
    Placement,
}

/// The gantry's side of a part: a gantry shaft's facing and power, or a carriage's facing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gantry {
    Shaft { facing: Dir, powered: bool },
    Carriage { facing: Dir },
}

/// `GantryCarriageBlockEntity.getGantryPinionModifier`: the speed a powered gantry shaft facing
/// `shaft` and the carriage facing `pinion` on it turn each other at.
pub fn gantry_pinion_modifier(shaft: Dir, pinion: Dir) -> f32 {
    let direction = if shaft.positive() { 1.0 } else { -1.0 };
    let reversed = match shaft.axis() {
        Axis::Y => matches!(pinion, Dir::North | Dir::East),
        Axis::X => matches!(pinion, Dir::Down | Dir::South),
        Axis::Z => matches!(pinion, Dir::Up | Dir::West),
    };
    if reversed { -direction } else { direction }
}

/// `SequencedGearshiftBlockEntity.SequenceContext` as its holder sets it: turn so many degrees
/// (`TURN_ANGLE`) or metres (`TURN_DISTANCE`). `run` tells one start of it from the next, as
/// Create's holder detaches and attaches its network again for each.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Context {
    pub distance: bool,
    pub value: f32,
    pub run: u32,
}

impl Context {
    /// `SequenceContext.fromGearshift`: a turn of `value` by a holder turning at `speed`, and its
    /// `relativeValue`.
    pub fn from_gearshift(distance: bool, value: f32, speed: f32) -> (Context, f32) {
        let context = Context {
            distance,
            value,
            run: 0,
        };
        (context, if speed == 0.0 { 0.0 } else { value / speed })
    }
}

/// `KineticBlockEntity.copySequenceContextFrom` normally inherits the source's context.
/// Valve handles and sequenced gearshifts override it with a no-op and own even an absent
/// context (`HandCrankBlockEntity.tick`, `SequencedGearshiftBlockEntity.run`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SequenceContextSource {
    Inherited,
    Owned,
}

/// The chain of an encased chain drive or adjustable chain gearshift: the axis it runs along
/// (`getConnectionAxis`), whether it goes on toward the positive (`START`, `MIDDLE`) and the
/// negative (`MIDDLE`, `END`) side, and the speed it gives the chain
/// (`ChainGearshiftBlockEntity.getModifier`, 1 for a plain drive).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chain {
    pub along: Axis,
    pub positive: bool,
    pub negative: bool,
    pub modifier: f32,
}

/// A part that sets another's speed, whichever turns first driving the other
/// (`RotationPropagator.getConveyedSpeed`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Couple {
    /// A rotation speed controller's target (RPM): the large cog on a horizontal axis across it,
    /// above it, turns at it while the controller turns, and the controller at it while only
    /// the cog does (`SpeedControllerBlockEntity.getDesiredOutputSpeed`).
    Controller(f32),
}

impl Part {
    /// A part on `axis` with shafts at both ends of it.
    pub fn shaft(axis: Axis) -> Part {
        Part {
            initialization: GeneratorInitialization::Placement,
            speed_changed: SpeedChanged::Base,
            axis,
            shafts: Dir::from_axis(axis, true).bit() | Dir::from_axis(axis, false).bit(),
            rotation: ShaftRotation::Straight,
            cog: Cog::None,
            generated: 0.0,
            capacity: 0.0,
            impact: 0.0,
            belt: None,
            pulley: false,
            diagonal: false,
            chain: None,
            couple: None,
            context: SequenceContextSource::Inherited,
            gantry: None,
        }
    }
    pub fn cog(axis: Axis, large: bool) -> Part {
        Part {
            cog: if large { Cog::Large } else { Cog::Small },
            ..Part::shaft(axis)
        }
    }
    /// GearboxBlockEntity: four shaft faces around the axis, relative to getSourceFacing.
    pub fn gearbox(axis: Axis) -> Part {
        Part {
            shafts: Dir::ALL
                .into_iter()
                .filter(|d| d.axis() != axis)
                .fold(0, |mask, d| mask | d.bit()),
            rotation: ShaftRotation::Gearbox,
            ..Part::shaft(axis)
        }
    }
    /// One SplitShaftBlockEntity, with the output modifier relative to its source.
    pub fn split_shaft(axis: Axis, modifier: f32) -> Part {
        Part {
            rotation: ShaftRotation::Split(modifier),
            ..Part::shaft(axis)
        }
    }
    /// A shaft end on one face only (a motor's output).
    pub fn half(face: Dir) -> Part {
        Part {
            shafts: face.bit(),
            ..Part::shaft(face.axis())
        }
    }
}

/// Create's `getRotationSpeedModifier(from, to)` for two parts, `diff` = to - from.
pub fn ratio(a: &Part, b: &Part, diff: [i32; 3]) -> f32 {
    // BeltBlockEntity.propagateRotationTo: a belt's segments, side by side, unless their
    // shafts already meet.
    if a.belt.is_some() && a.belt == b.belt {
        let via_axes = Dir::from_offset(diff)
            .is_some_and(|d| a.shafts & d.bit() != 0 && b.shafts & d.opposite().bit() != 0);
        if !via_axes {
            return 1.0;
        }
    }
    if let Some(d) = Dir::from_offset(diff)
        && a.shafts & d.bit() != 0
        && b.shafts & d.opposite().bit() != 0
    {
        return 1.0;
    }
    // A powered gantry shaft and the carriage on its side facing away from it, either way
    // (`GantryShaftBlockEntity.propagateRotationTo`, `GantryCarriageBlockEntity
    // .propagateRotationTo`); an unpowered one conveys nothing to it.
    if let (Some(d), Some(x), Some(y)) = (Dir::from_offset(diff), a.gantry, b.gantry) {
        match (x, y) {
            (Gantry::Shaft { facing, powered }, Gantry::Carriage { facing: c })
            | (Gantry::Carriage { facing: c }, Gantry::Shaft { facing, powered })
                if (if matches!(x, Gantry::Shaft { .. }) {
                    d
                } else {
                    d.opposite()
                }) == c =>
            {
                return if powered {
                    gantry_pinion_modifier(facing, c)
                } else {
                    0.0
                };
            }
            _ => {}
        }
    }
    // Attached encased chain drives: ChainDriveBlock.areBlocksConnected, at
    // `ChainDriveBlock.getRotationSpeedModifier` (from's modifier over to's).
    if let (Some(d), Some(x), Some(y)) = (Dir::from_offset(diff), a.chain, b.chain) {
        let connected = x.along == y.along
            && d.axis() == x.along
            && if d.positive() { x.positive } else { x.negative };
        return if connected {
            x.modifier / y.modifier
        } else {
            0.0
        };
    }
    let axes = [Axis::X, Axis::Y, Axis::Z];
    // Large <-> large on crossed axes, diagonally.
    if a.cog == Cog::Large && b.cog == Cog::Large && a.axis != b.axis {
        let fits = axes.iter().all(|&x| {
            let c = Axis::of(diff, x);
            if x == a.axis || x == b.axis {
                c != 0
            } else {
                c == 0
            }
        });
        if fits {
            let s = Axis::of(diff, a.axis) > 0;
            let t = Axis::of(diff, b.axis) > 0;
            return if s ^ t { -1.0 } else { 1.0 };
        }
    }
    let large_to_small = |l: &Part, s: &Part| {
        l.axis == s.axis
            && Axis::of(diff, l.axis) == 0
            && axes
                .iter()
                .filter(|&&x| x != l.axis)
                .all(|&x| Axis::of(diff, x).abs() == 1)
    };
    if a.cog == Cog::Large && b.cog == Cog::Small && large_to_small(a, b) {
        return -2.0;
    }
    if b.cog == Cog::Large && a.cog == Cog::Small && large_to_small(b, a) {
        return -0.5;
    }
    if a.cog == Cog::Small && b.cog == Cog::Small {
        let manhattan: i32 = diff.iter().map(|c| c.abs()).sum();
        if let Some(d) = Dir::from_offset(diff)
            && manhattan == 1
            && d.axis() != a.axis
            && a.axis == b.axis
        {
            return -1.0;
        }
    }
    0.0
}

/// Positions a part may connect to: the six faces, and for small cogs and sloped belts the
/// edge diagonals across their axis (Create's `getPotentialNeighbourLocations` and
/// `addPropagationLocations`; a large cog's diagonals are its small neighbours' too).
fn neighbour_offsets(p: &Part) -> impl Iterator<Item = [i32; 3]> {
    let faces = Dir::ALL.into_iter().map(Dir::offset);
    let axis = p.axis;
    let across = p.diagonal;
    let diagonals = (p.cog != Cog::None || across)
        .then(|| {
            (-1..=1).flat_map(move |x| {
                (-1..=1).flat_map(move |y| {
                    (-1..=1)
                        .map(move |z| [x, y, z])
                        .filter(|o| o.iter().map(|c| c * c).sum::<i32>() == 2)
                        .filter(move |o| !across || Axis::of(*o, axis) == 0)
                })
            })
        })
        .into_iter()
        .flatten();
    faces.chain(diagonals)
}

/// What a solve changed, for the game to apply: speeds to show and act on, blocks to break.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A part's speed (0 when stopped or overstressed) and whether its network is overstressed.
    Speed {
        pos: [i32; 3],
        speed: f32,
        overstressed: bool,
        /// The speed its network turns it at, overstressed or not (`getTheoreticalSpeed`).
        theoretical: f32,
    },
    /// Create destroys this block: a conflicting direction, a loop that disagrees, or too fast.
    Break { pos: [i32; 3] },
}

#[derive(Clone, Debug)]
struct Node {
    pos: [i32; 3],
    entity: u64,
    part: Part,
    /// Incarnation for queued block entity work.
    stamp: u64,
    state: KineticState,
    live: bool,
    /// Placed, replaced or cleared since the last solve, and so with no speed of its own until
    /// that solve attaches and reports it ([`Kinetics::unsolved`]). A speed the propagation or
    /// a generator sets is the part's at once.
    fresh: bool,
    report_queued: bool,
    load_origin: LoadOrigin,
    /// Another mod's part as its mod gives it now, waiting to replace `part` until its loaded
    /// network is settled ([`Kinetics::change_addon_part`]).
    waiting: Option<Part>,
    /// Propagation links waiting to apply atomically with `waiting` ([`Kinetics::set_propagation`]).
    waiting_links: Option<Vec<Propagation>>,
    /// Another mod's part placed without saved kinetic state: if a saved part is loading in the
    /// same tick, wait until after the walk so it joins an initialized network.
    addon_unsaved: bool,
}

impl Node {
    /// KineticBlockEntity.calculateStressApplied, including its cached save value.
    fn calculate_stress_applied(&mut self) -> f32 {
        self.state.last_stress = self.part.impact;
        self.state.last_stress
    }

    /// KineticBlockEntity.calculateAddedStressCapacity (also callable when not a source).
    fn calculate_added_stress_capacity(&mut self) -> f32 {
        self.state.last_capacity = self.part.capacity;
        self.state.last_capacity
    }
}

/// The kinetic parts of one dimension.
#[derive(Default)]
pub struct Kinetics {
    rules: Rules,
    nodes: Vec<Node>,
    free: Vec<u32>,
    /// The node of each position's kinetic block entity.
    at: HashMap<[i32; 3], u32>,
    /// Kinetic entities in level registration order, indexed independently of recycled node slots.
    order: BlockEntityOrder,
    /// While the level walks its block entities ([`Kinetics::level_walks`]): those registered
    /// since it began, the only ones the solve still ticks.
    late: Option<Vec<[i32; 3]>>,
    /// The walk itself is under way: an entity registered now waits for the next pass, as
    /// `Level.addBlockEntityTicker` puts it among the pending tickers.
    in_walk: bool,
    /// Parts joined to parts beyond their neighbours at ratio 1 (chain conveyors' chains,
    /// `ChainConveyorBlockEntity.propagateRotationTo`): both sides list each other.
    far: HashMap<[i32; 3], Vec<[i32; 3]>>,
    extra: extra::Connections,
    /// Wake-up work only; update_speed on each entity owns attachment and order owns traversal.
    dirty: Vec<u32>,
    legacy_loads: Vec<(u32, u64)>,
    legacy_loading: bool,
    /// Parts read whose speeds were not held against their neighbours' yet
    /// ([`Kinetics::join_moments`]).
    came: Vec<(u32, u64)>,
    /// Parts to hold against what turns them once that attached again.
    look_again: Vec<(u32, u64)>,
    /// Where parts stand that turn by one of a column that isn't loaded, by that column.
    awaiting: HashMap<(i32, i32), HashSet<[i32; 3]>>,
    /// What the parts that left with their columns turn by, none for one that stands.
    away: HashMap<[i32; 3], Option<[i32; 3]>>,
    /// What the parts in `awaiting` were last saved with as [`SavedKineticState::through`], and
    /// whether that is to be looked at.
    through: HashMap<[i32; 3], Option<[i32; 3]>>,
    left: bool,
    /// The walk of [`Kinetics::let_go_of_rings`] that saw each node last.
    walks: (u32, Vec<u32>),
    /// Parts in a ring whose motor's column isn't loaded.
    rings: Vec<(u32, u64)>,
    /// Parts read since the last walk ended, and the networks they were read in: those are looked
    /// at then ([`Kinetics::settle_returning`]). Each has one of the parts, whether its totals
    /// are due and whether a part shows others than it has.
    returning: Vec<(u32, u64)>,
    returned: HashMap<i64, ((u32, u64), bool, bool)>,
    /// Networks with a share of parts that aren't loaded, or whose parts show other totals
    /// than it has, each with a part of it that joins a column that isn't loaded.
    open: HashMap<i64, ((u32, u64), bool)>,
    /// Networks that are to tell their members their totals, until they have.
    telling: Vec<i64>,
    /// A column came since `open` was looked at.
    columns_came: bool,
    changed: Vec<u32>,
    saved_dirty: std::collections::HashSet<[i32; 3]>,
    /// What the parts' block entities hold, as far as it is known: as read or last written.
    noted: HashMap<[i32; 3], SavedKineticState>,
    pending_events: Vec<Event>,
    /// Synchronous KineticBlockEntity.onSpeedChanged callbacks, separate from reports: the part,
    /// its `prevSpeed` and its `getSpeed()` after.
    speed_notifications: Vec<([i32; 3], f32, f32)>,
    /// Sequenced gearshifts' sequences (`SequencedGearshiftBlockEntity`).
    sequencers: HashMap<[i32; 3], crate::sequencer::Sequencer>,
    /// Their block states as `run` set them, for the host to show.
    sequencer_writes: Vec<([i32; 3], u8)>,
    networks: TorquePropagator,
    scheduler: scheduling::TickScheduler,
    reactivation_due: Vec<(u32, u64)>,
    /// Entities whose validation countdown ran out, kept awake until their own tick validates.
    validation_due: Vec<(u32, u64)>,
    /// Columns known to be loaded (`Level.isLoaded`): reported by `column_loaded` (the chunk
    /// load hook) until `column_unloaded`.
    loaded_columns: HashSet<(i32, i32)>,
    /// Positions whose parts left since the last `take_removed`.
    removed: Vec<[i32; 3]>,
    stamp: u64,
    /// Positions whose network's figures someone reads (gauges), and those of them a solve
    /// looked at since the last `take_touched`.
    watched: HashSet<[i32; 3]>,
    touched: Vec<[i32; 3]>,
    /// The ticks counted (`advance`), for the parts' flicker scores.
    now: u64,
    /// From `advance` to the end of the solve: the block entities are taking their turns.
    walking: bool,
    /// Monotonic base-tick pass, including phases run before solve.
    base_pass: u64,
    /// The entities whose base tick the host interrupted after `initialize`.
    begun: Vec<u32>,
    /// The entity whose subclass tick runs before its `super.tick()` ([`Kinetics::hold_turn`]):
    /// its slot stays its own until [`Kinetics::finish_held_turn`], removed or not.
    held: Option<u32>,
    /// Other mods' parts with a change [`Node::waiting`], by entity stamp.
    waiting: Vec<(u32, u64)>,
    /// Unsaved addon parts whose first tick waited for saved parts to finish initializing.
    deferred_addons: Vec<(u32, u64)>,
    /// Other mods' parts whose generated speed changed since the last
    /// [`Kinetics::take_addon_generated`], for their clients (`getGeneratedSpeed`).
    addon_generated: Vec<[i32; 3]>,
    /// A saved part loaded since the last solve's walk: it may not have had its first tick yet.
    loading: bool,
}

/// Create's BlockPos.asLong, used by GeneratingKineticBlockEntity.createNetworkId.
pub fn network_id(pos: [i32; 3]) -> i64 {
    ((pos[0] as i64 & 0x3ffffff) << 38)
        | ((pos[2] as i64 & 0x3ffffff) << 12)
        | (pos[1] as i64 & 0xfff)
}

/// The position of [`network_id`] (`BlockPos.of`).
fn network_pos(id: i64) -> [i32; 3] {
    let (x, z, y) = (id >> 38, id << 26 >> 38, id << 52 >> 52);
    [x as i32, y as i32, z as i32]
}

/// The networks a solve looked at, for tests and benchmarks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SolveStats {
    pub components: u32,
    pub nodes: u32,
}

impl Kinetics {
    /// `maxRotationSpeed`.
    pub fn max_speed(&self) -> f32 {
        self.rules.max_speed
    }

    /// A server's settings: whether stress counts is seen at once, the rest as parts next turn.
    pub fn configure(&mut self, settings: &crate::config::Server) {
        let had_stress = !std::mem::replace(&mut self.rules, settings.into()).no_stress;
        if had_stress != self.rules.no_stress {
            return;
        }
        for id in 0..self.nodes.len() as u32 {
            let n = &self.nodes[id as usize];
            if n.live && n.state.net.is_some() {
                let (capacity, stress, size) =
                    (n.state.capacity, n.state.stress, n.state.network_size);
                self.update_from_network(id, capacity, stress, size);
            }
        }
    }

    fn resolve_source(&self, source: Option<[i32; 3]>) -> Option<u32> {
        self.at.get(&source?).copied()
    }

    /// An engine-owned field of a kinetic block entity changed (Java write/sendData).
    pub fn mark_saved_changed(&mut self, pos: [i32; 3]) {
        self.saved_dirty.insert(pos);
    }

    /// Positions whose persistent kinetic fields changed, without scanning idle parts.
    pub fn take_saved_changes(&mut self) -> std::collections::HashSet<[i32; 3]> {
        std::mem::take(&mut self.saved_dirty)
    }

    /// Whether the block entity at `pos` holds what the part there would write.
    pub(crate) fn is_held(&self, pos: [i32; 3]) -> bool {
        (self.noted.get(&pos)).is_some_and(|held| self.saved_state(pos).as_ref() == Some(held))
    }

    /// The block entity at `pos` was written what the part there has now.
    pub(crate) fn note_held(&mut self, pos: [i32; 3]) {
        if let Some(now) = self.saved_state(pos) {
            self.noted.insert(pos, now);
        }
    }

    /// The block entity at `pos` holds something else than was read from it or written to it.
    pub(crate) fn forget_held(&mut self, pos: [i32; 3]) {
        self.noted.remove(&pos);
    }

    /// KineticBlockEntity.write: a portable snapshot, independent of graph slot identities.
    pub fn saved_state(&self, pos: [i32; 3]) -> Option<SavedKineticState> {
        let id = *self.at.get(&pos)?;
        let n = self.nodes.get(id as usize)?;
        if n.load_origin == LoadOrigin::Legacy {
            return None;
        }
        // Read and gone again before it ticked, it waits only if it did when it was read.
        let state = &n.state;
        let as_read = n.load_origin == LoadOrigin::Saved && state.lifecycle.is_new();
        let at_rest = as_read && state.saved_at_rest && state.theoretical == 0.0;
        Some(SavedKineticState {
            speed: n.state.theoretical,
            sequence: n.state.seq,
            source: n.state.source,
            network: n.state.net.map(|id| SavedNetwork {
                id,
                stress: n.state.stress,
                capacity: n.state.capacity,
                size: n.state.network_size,
                added_stress: n.state.last_stress,
                added_capacity: n.state.last_capacity,
            }),
            needs_speed_update: n.state.update_speed && (!at_rest || state.saved_waiting),
            through: self.through(id),
        })
    }

    /// KineticBlockEntity.read, before the first tick. Source positions may
    /// refer to entities whose columns have not loaded yet.
    pub fn restore_state(&mut self, pos: [i32; 3], saved: SavedKineticState) -> bool {
        let Some(&id) = self.at.get(&pos) else {
            return false;
        };
        if !self.nodes[id as usize].state.lifecycle.is_new() {
            return false;
        }
        let n = &mut self.nodes[id as usize];
        n.load_origin = LoadOrigin::Saved;
        n.addon_unsaved = false;
        n.state.theoretical = saved.speed;
        n.state.seq = saved.sequence;
        n.state.source = saved.source;
        let nonneg = |v: f32| if v.is_finite() { v.max(0.0) } else { 0.0 };
        if let Some(net) = saved.network {
            let stress = nonneg(net.stress);
            let capacity = nonneg(net.capacity);
            n.state.net = Some(net.id);
            n.state.stress = stress;
            n.state.capacity = capacity;
            n.state.network_size = net.size;
            n.state.last_stress = nonneg(net.added_stress);
            n.state.last_capacity = nonneg(net.added_capacity);
            n.state.overstressed = self.rules.overstressed(capacity, stress);
        }
        let n = &mut self.nodes[id as usize];
        n.state.speed = if n.state.overstressed {
            0.0
        } else {
            saved.speed
        };
        // read deliberately leaves the constructor's updateSpeed=true, as Create does.
        n.state.update_speed = true;
        n.state.saved_waiting = saved.needs_speed_update;
        n.state.unread = saved.network.is_some();
        n.state.saved_at_rest = saved.speed == 0.0 && saved.source.is_none();
        let stamp = n.stamp;
        self.networks.back(n.state.net, pos);
        if self.legacy_loading {
            self.legacy_loads.push((id, stamp));
        }
        self.loading = true;
        self.came.push((id, stamp));
        self.came_back((pos[0] >> 4, pos[2] >> 4));
        if let (Some(source), Some(through)) = (saved.source, saved.through)
            && !self.at.contains_key(&source)
            && !self.is_column_loaded(source[0] >> 4, source[2] >> 4)
        {
            self.away.entry(source).or_insert(through);
            self.through.insert(pos, through);
        }
        if let Some(source) = saved.source {
            self.note_restored_connection(id, pos, stamp, source, false);
        }
        self.mark_changed(id);
        self.noted.insert(pos, saved);
        true
    }

    /// Explicit assignment to KineticBlockEntity.sequenceContext by activate/run/tick.
    /// read restores the same field through restore_state; part settings never replace it.
    pub fn set_sequence_context(&mut self, pos: [i32; 3], sequence: Option<(Context, f32)>) {
        let Some(&id) = self.at.get(&pos) else {
            return;
        };
        if self.nodes[id as usize].state.seq != sequence {
            self.nodes[id as usize].state.seq = sequence;
            self.mark_changed(id);
        }
    }

    /// Effects of synchronous RotationPropagator calls (including destroyBlock).
    /// Hosts apply these before publishing an accepted interaction, without ticking.
    pub fn take_pending_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.pending_events)
    }

    /// Whether a part broke since the host last took the pending events.
    pub fn has_pending_breaks(&self) -> bool {
        self.pending_events
            .iter()
            .any(|e| matches!(e, Event::Break { .. }))
    }

    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.nodes.len() - self.free.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn has_dirty(&self) -> bool {
        !self.legacy_loads.is_empty()
            || !self.dirty.is_empty()
            || !self.look_again.is_empty()
            || !self.came.is_empty()
            || self.columns_came && !self.open.is_empty()
            || !self.reactivation_due.is_empty()
            || !self.validation_due.is_empty()
            || !self.pending_events.is_empty()
            || !self.changed.is_empty()
            || !self.waiting.is_empty()
            || !self.deferred_addons.is_empty()
            || self.networks.has_dirty()
    }

    /// A column loaded: its positions now answer `Level.isLoaded` (`validateKinetics`).
    pub fn column_loaded(&mut self, cx: i32, cz: i32) {
        if self.loaded_columns.insert((cx, cz)) {
            self.came.append(&mut self.rings);
            self.columns_came = true;
            self.came_back((cx, cz));
        }
    }

    /// `Level.isLoaded` of a position in the column.
    pub fn is_column_loaded(&self, cx: i32, cz: i32) -> bool {
        self.loaded_columns.contains(&(cx, cz))
    }

    /// A column left the level: its positions no longer answer `Level.isLoaded`.
    pub fn column_unloaded(&mut self, cx: i32, cz: i32) {
        self.loaded_columns.remove(&(cx, cz));
        self.left |= !self.awaiting.is_empty();
        self.extra
            .axes
            .retain(|pos, _| (pos[0] >> 4, pos[2] >> 4) != (cx, cz));
    }

    /// A tick begins: each entity's flicker tally falls by one at its turn
    /// (`KineticBlockEntity.tick`), and the parts whose validation countdown ran out validate
    /// in their own tick.
    pub fn advance(&mut self) {
        self.now += 1;
        self.walking = true;
        self.save_through();
        self.came.append(&mut self.look_again);
        // What left since the last tick turned as fast as the rest does now.
        self.settle_unloaded();
        while let Some(due) = self.scheduler.take_reactivation(self.now) {
            self.reactivation_due.extend(due);
        }
        while let Some(due) = self.scheduler.take_due(self.now) {
            for (id, stamp) in due {
                if !self.nodes[id as usize].live || self.nodes[id as usize].stamp != stamp {
                    continue;
                }
                self.scheduler
                    .validate_later(self.now + self.rules.validation, id, stamp);
                // `validateKinetics` runs inside the entity's own tick (`tick_base`), after
                // the entities registered before it. A part not yet migrated from a legacy
                // save does not tick.
                if self.nodes[id as usize].load_origin != LoadOrigin::Legacy {
                    self.nodes[id as usize].state.validate_pending = true;
                    self.validation_due.push((id, stamp));
                }
            }
        }
    }

    /// KineticBlockEntity.validateKinetics, including its sourceless-generator rule.
    fn validate_kinetics(&mut self, id: u32) {
        let source = self.nodes[id as usize].state.source;
        if let Some(location) = source {
            if self.nodes[id as usize].state.net.is_none() {
                self.remove_source(id);
                return;
            }
            let missing = match self.resolve_source(source) {
                Some(i) => {
                    !self.nodes[i as usize].live || self.nodes[i as usize].state.theoretical == 0.0
                }
                // No kinetic block entity at `source`, once its column is loaded.
                None => {
                    if !self
                        .loaded_columns
                        .contains(&(location[0] >> 4, location[2] >> 4))
                    {
                        return;
                    }
                    true
                }
            };
            // Create's `removeSource` leaves the part at rest, so its `detachKinetics` does nothing
            // and the rest of the line stops part by part, each at its own validation.
            if missing {
                self.let_go(id);
            }
        } else if self.nodes[id as usize].part.generated == 0.0
            && self.nodes[id as usize].state.theoretical != 0.0
        {
            // `speed = 0`: no onSpeedChanged, so no flicker and no callbacks.
            self.set_speed(id, 0.0);
        }
    }

    /// Whether the part at `pos` has no speed of its own yet: placed, replaced or cleared, it
    /// reads 0 until a solve attaches and reports it. The speed a change gave it is known at
    /// once, so what a speed change told of it can act on it. False where there is no part.
    pub fn unsolved(&self, pos: [i32; 3]) -> bool {
        self.at
            .get(&pos)
            .is_some_and(|&id| self.nodes[id as usize].fresh)
    }

    /// The flicker score of the part at `pos` (`getFlickerScore`).
    pub fn flicker_score(&self, pos: [i32; 3]) -> i32 {
        self.at
            .get(&pos)
            .map(|&id| self.flicker_score_of(id))
            .unwrap_or(0)
    }

    /// The last tick whose `KineticBlockEntity.tick` this entity has had: its turn in this
    /// tick's walk decays its tally after validation and before the network update.
    fn flicker_through(&self, id: u32) -> u64 {
        if self.walking
            && !self.nodes[id as usize]
                .state
                .lifecycle
                .ran(self.base_pass + 1)
        {
            self.now.saturating_sub(1)
        } else {
            self.now
        }
    }

    /// `KineticBlockEntity.getFlickerScore`.
    fn flicker_score_of(&self, id: u32) -> i32 {
        self.nodes[id as usize]
            .state
            .flicker(self.flicker_through(id))
    }

    /// `flickerTally = getFlickerScore() + gain`.
    fn add_flicker(&mut self, id: u32, gain: i32) {
        let through = self.flicker_through(id);
        let n = &mut self.nodes[id as usize];
        n.state.flicker = n.state.flicker(through) + gain;
        n.state.flicker_at = through;
    }

    /// Adds or replaces the part at `pos`.
    pub fn set(&mut self, pos: [i32; 3], part: Part) {
        let part = self.entity_part(pos, part);
        self.stamp += 1;
        if let Some(&existing) = self.at.get(&pos) {
            if self.nodes[existing as usize].part == part {
                return;
            }
            if self.prepare_legacy_part_change(existing, part) {
                return;
            }
            let old = self.nodes[existing as usize].part;
            let mut events = Vec::new();
            // Scroll settings invoke updateGeneratedRotation immediately. Connection changes
            // detach the old state before installing the new state (GearshiftBlock).
            if old.generated != part.generated {
                self.nodes[existing as usize].part = part;
                self.update_generated_rotation(existing, &mut events);
            } else if matches!(part.couple, Some(Couple::Controller(_)))
                && old.couple != part.couple
            {
                // SpeedControllerBlockEntity.updateTargetRotation is the value callback,
                // not a deferred block-state connection change.
                self.nodes[existing as usize].part = part;
                self.leave_network(existing);
                self.handle_removed(existing, &mut events);
                self.remove_source(existing);
                self.nodes[existing as usize].state.update_speed = false;
                self.propagate_new_source(existing, &mut events);
            } else {
                self.handle_removed(existing, &mut events);
                self.remove_source(existing);
                self.nodes[existing as usize].part = part;
                self.nodes[existing as usize].state.update_speed = true;
                // Detached, it has no speed until its next tick attaches it again.
                self.nodes[existing as usize].fresh = true;
            }
            self.pending_events.extend(events);
            // A value change keeps the entity, so its stamp and every ticket keyed by it stay:
            // `validationCountdown` and the generator's reactivation are untouched in Java.
            self.mark_changed(existing);
            self.dirty.push(existing);
            return;
        }
        let node = Node {
            pos,
            entity: self.stamp,
            part,
            stamp: self.stamp,
            state: KineticState::default(),
            live: true,
            fresh: true,
            report_queued: false,
            load_origin: LoadOrigin::Placement,
            waiting: None,
            waiting_links: None,
            addon_unsaved: false,
        };
        let id = match self.free.pop() {
            Some(id) => {
                self.nodes[id as usize] = node;
                id
            }
            None => {
                self.nodes.push(node);
                (self.nodes.len() - 1) as u32
            }
        };
        self.at.insert(pos, id);
        self.away.remove(&pos);
        self.probe_forwarders(pos);
        if let Some(late) = &mut self.late
            && !self.in_walk
            && self.order.registration_order(pos).is_none()
        {
            late.push(pos);
        }
        self.order.register(pos, None);
        self.mark_changed(id);
        self.dirty.push(id);
    }

    /// Another mod's part at `pos` changed while its block entity stays, as a block entity of
    /// Create's changes: a new shape (axis, shaft ends, cog, rotation) is a state switch
    /// (`KineticBlockEntity.switchToBlockState`: the old connections detach, it attaches with
    /// the new ones on its next tick, and one that generates, before or now, reactivates then);
    /// a new generated speed alone applies at once (`updateGeneratedRotation`); new stress
    /// figures alone update its network in place (`updateCapacityFor`, `updateStressFor`),
    /// with no detach and so no flicker. A part not there yet is placed.
    ///
    /// A change waits ([`Node::waiting`]) while its network may still hold saved parts that
    /// haven't had their first tick: the part itself was loaded and hasn't ticked, or a saved
    /// part loaded since the last solve's walk. Their first tick (`initialize`, `addSilently`)
    /// takes their saved share out of the network's figures, which a change reaching them
    /// first would leave counted twice. The solve applies it after its walk, in order with any
    /// change made after it.
    pub fn change_addon_part(&mut self, pos: [i32; 3], part: Part) {
        let Some(&id) = self.at.get(&pos) else {
            if part.generated != 0.0 || part.capacity != 0.0 {
                self.addon_generated.push(pos);
            }
            self.set(pos, part);
            if let Some(&id) = self.at.get(&pos) {
                self.nodes[id as usize].addon_unsaved = true;
            }
            return;
        };
        let n = &self.nodes[id as usize];
        let unsettled = n.state.lifecycle.is_new() && n.load_origin != LoadOrigin::Placement;
        if n.waiting.is_some() || unsettled || self.loading {
            self.wait(id, part);
            return;
        }
        self.apply_addon_part(id, part);
    }

    /// Another mod's part at `pos`, just loaded with its saved kinetic state
    /// ([`Kinetics::restore_state`]), joins its network as it was saved: the part its save
    /// holds (`saved`), with the stress figures its network counted for it. A save without the
    /// part keeps the part its mod gives now, turning at its saved speed if nothing drove it.
    /// The part its mod gives now waits for the network's loaded parts' first tick
    /// ([`Kinetics::change_addon_part`]): changed at once, it would leave their figures counted
    /// on top of the saved ones, or its own as it was saved.
    pub fn restore_addon_part(&mut self, pos: [i32; 3], saved: Option<Part>) {
        let Some(&id) = self.at.get(&pos) else {
            return;
        };
        let n = &mut self.nodes[id as usize];
        if n.load_origin != LoadOrigin::Saved || !n.state.lifecycle.is_new() {
            return;
        }
        let now = n.waiting.unwrap_or(n.part);
        let source = n.state.source;
        let stamp = n.stamp;
        let mut part = saved.unwrap_or(n.part);
        if saved.is_none() && n.state.source.is_none() {
            part.generated = n.state.theoretical;
        }
        if n.state.net.is_some() {
            part.capacity = n.state.last_capacity;
            part.impact = n.state.last_stress;
        }
        n.part = part;
        if part != now {
            self.wait(id, now);
        }
        if let Some(source) = source {
            self.note_restored_connection(id, pos, stamp, source, true);
        }
    }

    fn note_restored_connection(
        &mut self,
        id: u32,
        pos: [i32; 3],
        stamp: u64,
        source: [i32; 3],
        addon: bool,
    ) {
        let offset = sub(source, pos);
        let extra_active =
            !self.extra.links.is_empty() || !self.extra.axes.is_empty() || self.extra.forwarding;
        let forwarder_offset = Dir::ALL
            .iter()
            .any(|face| face.offset().map(|value| 2 * value) == offset);
        let should_track = if forwarder_offset {
            true
        } else if let Some(dir) = Dir::from_offset(offset) {
            extra_active
                || match self.resolve_source(Some(source)) {
                    Some(src) => !self.adjacent_normal(id, src, offset),
                    None => addon || !self.can_connect_along(id, dir),
                }
        } else {
            addon || extra_active || !self.can_connect_non_cardinal(id, source, offset)
        };
        if should_track {
            self.extra.track(id, stamp);
        }
    }

    fn adjacent_normal(&self, id: u32, src_id: u32, offset: [i32; 3]) -> bool {
        let a = &self.nodes[id as usize].part;
        let b = &self.nodes[src_id as usize].part;
        ratio(a, b, offset) != 0.0
            || ratio(b, a, sub([0, 0, 0], offset)) != 0.0
            || (offset == [0, 1, 0] && controls(a, b))
            || (offset == [0, -1, 0] && controls(b, a))
    }

    fn can_connect_along(&self, id: u32, dir: Dir) -> bool {
        let p = &self.nodes[id as usize].part;
        p.shafts & dir.bit() != 0
            || p.cog != Cog::None
            || p.chain.is_some()
            || p.belt.is_some()
            || p.gantry.is_some()
            || p.couple.is_some()
    }

    fn can_connect_non_cardinal(&self, id: u32, source: [i32; 3], offset: [i32; 3]) -> bool {
        let n = &self.nodes[id as usize];
        let diag = offset.iter().all(|c| c.abs() <= 1);
        (diag && (n.part.cog != Cog::None || n.part.belt.is_some()))
            || self.far.get(&n.pos).is_some_and(|ps| ps.contains(&source))
    }

    fn wait(&mut self, id: u32, part: Part) {
        let n = &mut self.nodes[id as usize];
        if n.waiting.replace(part).is_none() {
            self.waiting.push((id, n.stamp));
        }
    }

    /// The solve's walk is over: every saved part loaded before it had its first tick, if its
    /// column ticks. The changes waiting on parts that ticked apply now.
    fn apply_waiting(&mut self) {
        self.loading = false;
        if self.waiting.is_empty() {
            return;
        }
        for (id, stamp) in std::mem::take(&mut self.waiting) {
            let n = &self.nodes[id as usize];
            if !n.live || n.stamp != stamp || (n.waiting.is_none() && n.waiting_links.is_none()) {
                continue;
            }
            if n.state.lifecycle.is_new() {
                self.waiting.push((id, stamp));
                continue;
            }
            let part = self.nodes[id as usize].waiting.take();
            let links = self.nodes[id as usize].waiting_links.take();
            self.apply_addon_part_with_links(id, part, links);
        }
    }

    fn apply_addon_part(&mut self, id: u32, part: Part) {
        self.apply_addon_part_with_links(id, Some(part), None);
    }

    fn apply_addon_part_with_links(
        &mut self,
        id: u32,
        part: Option<Part>,
        links: Option<Vec<Propagation>>,
    ) {
        let pos = self.nodes[id as usize].pos;
        let old = self.nodes[id as usize].part;
        let part = part.unwrap_or(old);
        if self.prepare_legacy_part_change(id, part) {
            return;
        }
        if old == part {
            if let Some(links) = links {
                self.apply_propagation(pos, links);
            }
            return;
        }
        if old.generated != part.generated || (old.capacity == 0.0 && part.capacity != 0.0) {
            self.addon_generated.push(pos);
        }
        if old.context == SequenceContextSource::Owned
            && part.context == SequenceContextSource::Inherited
        {
            // Its own sequence is gone: `copySequenceContextFrom` its source, if it has one.
            let source = self.resolve_source(self.nodes[id as usize].state.source);
            self.nodes[id as usize].state.seq =
                source.and_then(|source| self.nodes[source as usize].state.seq);
        }
        let figures = |p: Part| Part {
            generated: 0.0,
            capacity: 0.0,
            impact: 0.0,
            context: SequenceContextSource::Inherited,
            ..p
        };
        let mut events = Vec::new();
        if figures(old) != figures(part) {
            let generating = old.generated != 0.0 || part.generated != 0.0;
            self.switch_block_state(pos, false, generating);
            self.nodes[id as usize].part = part;
            // Detached, it has no speed until its next tick attaches it again.
            self.nodes[id as usize].fresh = true;
            if let Some(links) = links {
                self.apply_propagation(pos, links);
            }
        } else if old.generated != part.generated {
            self.nodes[id as usize].part = part;
            if let Some(links) = links {
                self.apply_propagation(pos, links);
            }
            self.update_generated_rotation(id, &mut events);
        } else {
            self.nodes[id as usize].part = part;
            if let Some(links) = links {
                self.apply_propagation(pos, links);
            }
            self.update_network_figures(id);
        }
        self.pending_events.extend(events);
        self.mark_changed(id);
        self.dirty.push(id);
    }

    /// Other mods' parts whose generated speed changed since the last call: placed generating,
    /// or changed, including a change that waited ([`Kinetics::change_addon_part`]).
    pub fn take_addon_generated(&mut self) -> Vec<[i32; 3]> {
        std::mem::take(&mut self.addon_generated)
    }

    /// The part at `pos` as the solver has it now.
    pub fn part(&self, pos: [i32; 3]) -> Option<Part> {
        Some(self.nodes[*self.at.get(&pos)? as usize].part)
    }

    /// Block entity `read`: install its deserialized configuration without detach,
    /// source removal, notifications or initialization. Kinetic caches remain the
    /// values read by KineticBlockEntity.read until the entity's first tick.
    pub(crate) fn read_part(&mut self, pos: [i32; 3], part: Part) {
        let part = self.entity_part(pos, part);
        if let Some(&id) = self.at.get(&pos) {
            self.nodes[id as usize].part = part;
        }
    }

    /// `updateGeneratedRotation` of a generator without a source that lost its speed.
    pub(crate) fn generate_again(&mut self, pos: [i32; 3]) {
        let Some(&id) = self.at.get(&pos) else {
            return;
        };
        let n = &self.nodes[id as usize];
        if n.state.source.is_some() || n.state.theoretical == n.part.generated {
            return;
        }
        let mut events = Vec::new();
        self.update_generated_rotation(id, &mut events);
        self.pending_events.extend(events);
        self.mark_changed(id);
        self.dirty.push(id);
    }

    /// `KineticBlock.onPlace` / `updateIndirectNeighbourShapes`: retain the entity,
    /// changing its state-derived part without invoking updateGeneratedRotation. A write that
    /// keeps its kinetic information (`preventSpeedUpdate`, or `UPDATE_KNOWN_SHAPE`) changes
    /// nothing else: no speed is sent and no `onSpeedChanged` follows.
    pub fn change_block_state(&mut self, pos: [i32; 3], part: Part, retain: bool) {
        let part = self.entity_part(pos, part);
        let Some(&id) = self.at.get(&pos) else {
            self.set(pos, part);
            return;
        };
        self.nodes[id as usize].part = part;
        if !retain {
            self.clear_kinetic_information(id);
        }
    }

    /// `KineticBlock.updateIndirectNeighbourShapes` after a state write that is not kinetically
    /// equivalent: `clearKineticInformation` (no detach, no network removal), then
    /// `updateSpeed = true`: it has no speed until its next tick attaches it again.
    fn clear_kinetic_information(&mut self, id: u32) {
        let n = &mut self.nodes[id as usize];
        n.state.speed = 0.0;
        n.state.theoretical = 0.0;
        n.state.source = None;
        n.state.net = None;
        n.state.overstressed = false;
        n.state.stress = 0.0;
        n.state.capacity = 0.0;
        n.state.last_stress = 0.0;
        n.state.last_capacity = 0.0;
        n.state.update_speed = true;
        n.fresh = true;
        self.mark_changed(id);
        self.dirty.push(id);
    }

    /// `ChainGearshiftBlockEntity.neighbourChanged`: defer the analog change until its tick.
    pub fn chain_signal_changed(&mut self, pos: [i32; 3], modifier: f32) {
        if let Some(&id) = self.at.get(&pos) {
            self.nodes[id as usize].state.chain_signal = Some(modifier);
            self.dirty.push(id);
        }
    }

    /// `KineticBlockEntity.detachKinetics`: `RotationPropagator.handleRemoved` for the part at
    /// `pos` — what it drives loses its source, while the part itself keeps its speed and
    /// source until it is attached again (`BeltBlock.initBelt`'s `attachKinetics`).
    pub fn detach_kinetics(&mut self, pos: [i32; 3]) {
        let Some(&id) = self.at.get(&pos) else {
            return;
        };
        let mut events = Vec::new();
        self.handle_removed(id, &mut events);
        self.pending_events.extend(events);
    }

    /// `GearshiftBlock.detachKinetics` (with `reAttachNextTick`): remove downstream rotation,
    /// retaining the entity's own source and network. Only `RotationPropagator.handleRemoved`
    /// runs: `updateSpeed` stays as it was, and the power change's state write is kinetically
    /// equivalent (`KineticBlock.onPlace` sets `preventSpeedUpdate`), so it clears nothing
    /// either. The re-attach is a scheduled block tick
    /// (`worldIn.scheduleTick(pos, this, 1, TickPriority.EXTREMELY_HIGH)`, run as
    /// `GearshiftBlock.tick`) — owed before the entities' own ticks next solve
    /// (`reattach_transmission`). A reload needs no flag for it: `KineticBlockEntity.read`
    /// leaves the constructor's `updateSpeed`, so every loaded entity attaches on its first
    /// tick.
    pub fn detach_transmission(&mut self, pos: [i32; 3]) {
        let Some(&id) = self.at.get(&pos) else {
            return;
        };
        let mut events = Vec::new();
        self.handle_removed(id, &mut events);
        self.dirty.push(id);
        self.pending_events.extend(events);
    }

    /// `GearshiftBlock.tick`, the scheduled re-attach after `detach_transmission`:
    /// `RotationPropagator.handleAdded` on whatever entity the position now holds. Scheduled
    /// ticks run before the level's block entity ticks, so the transmission re-attaches
    /// before any entity's own base tick (issue #95: after a reload, the re-attach joins the
    /// still-fresh entities to the network before the first of them initializes it).
    pub(crate) fn reattach_transmission(&mut self, pos: [i32; 3], events: &mut Vec<Event>) {
        let Some(&id) = self.at.get(&pos) else {
            return;
        };
        if !self.nodes[id as usize].live {
            return;
        }
        // The level's tick has begun: what came is read as a whole.
        self.join_came(true);
        self.propagate_new_source(id, events);
    }

    /// `KineticBlockEntity.switchToBlockState`: detach before setting a non-equivalent
    /// state; a `GeneratingKineticBlockEntity` (`generating`) reactivates on its next tick,
    /// even for an equivalent rotation.
    pub fn switch_block_state(&mut self, pos: [i32; 3], equivalent: bool, generating: bool) {
        let Some(&id) = self.at.get(&pos) else {
            return;
        };
        let mut events = Vec::new();
        if !equivalent {
            self.leave_network(id);
            self.handle_removed(id, &mut events);
            self.remove_source(id);
            self.nodes[id as usize].state.update_speed = true;
        }
        let n = &mut self.nodes[id as usize];
        if generating {
            n.state.reactivate_source = true;
            self.scheduler.reactivate_later(self.now, id, n.stamp);
        }
        self.dirty.push(id);
        self.pending_events.extend(events);
    }

    /// The entities in the order their base ticks run.
    #[cfg(test)]
    pub(crate) fn order(&self) -> Vec<[i32; 3]> {
        let mut walk = self.order.walk(View::All);
        std::iter::from_fn(|| walk.next(&self.order)).collect()
    }

    /// Whether a part is at `pos`.
    pub fn has_part(&self, pos: [i32; 3]) -> bool {
        self.at.contains_key(&pos)
    }

    /// SmartBlockEntity.onChunkUnloaded/setRemoved: invalidate the world identity,
    /// retaining network references until calculateStress/calculateCapacity prune them.
    pub fn unload(&mut self, pos: [i32; 3]) {
        self.noted.remove(&pos);
        let Some(id) = self.at.remove(&pos) else {
            return;
        };
        self.await_return(id);
        let net = self.nodes[id as usize].state.net;
        self.networks.unload(net, id, &self.nodes);
        self.extra.links.remove(&pos);
        self.extra.untrack(id, self.nodes[id as usize].stamp);
        self.order.remove(pos);
        self.networks.clear_entity_dirty(id, &self.nodes);
        self.nodes[id as usize].waiting = None;
        self.nodes[id as usize].waiting_links = None;
        self.nodes[id as usize].live = false;
        self.free.push(id);
        self.removed.push(pos);
    }

    /// Removes the part at `pos`; its neighbours re-solve.
    pub fn remove(&mut self, pos: [i32; 3]) {
        self.noted.remove(&pos);
        let Some(id) = self.at.remove(&pos) else {
            return;
        };
        self.order.remove(pos);
        // destroyBlock makes the position absent before block entity removal callbacks.
        // Existing propagation frames retain their old entity's speed, as Java references do.
        let net = self.nodes[id as usize].state.net;
        self.networks.remove(net, id, &mut self.nodes);
        self.networks.clear_entity_dirty(id, &self.nodes);
        self.nodes[id as usize].live = false;
        let mut breaks = Vec::new();
        self.handle_removed(id, &mut breaks);
        self.leave_network_of(id);
        self.extra.links.remove(&pos);
        self.extra.untrack(id, self.nodes[id as usize].stamp);
        self.nodes[id as usize].waiting = None;
        self.nodes[id as usize].waiting_links = None;
        self.pending_events.extend(breaks);
        for p in self.far.get(&pos).into_iter().flatten() {
            if let Some(&n) = self.at.get(p) {
                self.dirty.push(n);
            }
        }
        let part = self.nodes[id as usize].part;
        for o in neighbour_offsets(&part) {
            if let Some(&n) = self.at.get(&add(pos, o)) {
                self.dirty.push(n);
            }
        }
        self.gone_for_away(id);
        self.nodes[id as usize].live = false;
        if self.nodes[id as usize].part.pulley {
            self.nodes[id as usize].part.shafts = 0;
        }
        if self.held != Some(id) {
            self.free.push(id);
        }
        self.removed.push(pos);
    }

    /// The part at `pos` went. If nothing had read it yet, what turns by it in a column read before
    /// stops now, as [`Kinetics::remove`] stops it; what is read later finds its source gone.
    pub fn gone_unread(&mut self, pos: [i32; 3]) {
        if self.at.contains_key(&pos) {
            return;
        }
        let mut events = Vec::new();
        for i in 0..27 {
            let next = add(pos, [i % 3 - 1, i / 3 % 3 - 1, i / 9 - 1]);
            if let Some(&id) = self.at.get(&next)
                && self.nodes[id as usize].state.source == Some(pos)
            {
                self.propagate_missing_source(id, &mut events);
            }
        }
        self.pending_events.extend(events);
    }

    /// A subclass tick begins at `pos` before its `super.tick()` (`BeltBlockEntity.tick`'s
    /// `initBelt`): the level ticks the entity it holds, whatever that work does to the block.
    pub fn hold_turn(&mut self, pos: [i32; 3]) {
        self.held = self.at.get(&pos).copied();
    }

    /// The rest of `KineticBlockEntity.tick` for the entity [`Kinetics::hold_turn`] held, when
    /// the work before `super.tick()` removed it: Java goes on ticking the removed entity. Its
    /// attach can still join it to a network, and a first tick's `initialize` reads it back
    /// into its network (`addSilently`) as a member the next recalculation prunes. An entity
    /// still in the level takes its turn as usual.
    pub fn finish_held_turn(&mut self) {
        let Some(id) = self.held.take() else {
            return;
        };
        if self.nodes[id as usize].live {
            return;
        }
        let mut events = Vec::new();
        if self.begin_tick(id, &mut events) {
            self.finish_base(id, self.now, &mut events);
        }
        self.pending_events.extend(events);
        self.free.push(id);
    }

    /// The positions whose parts left since the last call (for the game to hide them).
    pub fn take_removed(&mut self) -> Vec<[i32; 3]> {
        std::mem::take(&mut self.removed)
    }

    /// Watches (or stops watching) `pos`: each solve of its network lists it in `take_touched`.
    pub fn watch(&mut self, pos: [i32; 3], on: bool) {
        if on {
            self.watched.insert(pos);
        } else {
            self.watched.remove(&pos);
        }
    }

    /// The watched positions whose network solved since the last call, moved into `out`.
    pub fn take_touched(&mut self, out: &mut Vec<[i32; 3]>) {
        out.append(&mut self.touched);
    }

    /// Every part: position, shown speed and whether its network is overstressed.
    pub fn parts(&self) -> impl Iterator<Item = ([i32; 3], f32, bool)> + '_ {
        self.nodes
            .iter()
            .filter(|n| n.live)
            .map(|n| (n.pos, n.state.speed, n.state.overstressed))
    }

    /// `SequenceContext.getEffectiveValue` of the context the part at `pos` took, when it is a
    /// turn by distance (`distance`) or by angle: what it may turn before it stops
    /// (`sequencedAngleLimit`, `sequencedOffsetLimit`), scaled by its speed against its holder's.
    pub fn sequence_limit(&self, pos: [i32; 3], distance: bool) -> Option<f32> {
        let n = &self.nodes[*self.at.get(&pos)? as usize];
        let (c, relative) = n.state.seq?;
        (c.distance == distance).then(|| (relative * n.state.theoretical).abs())
    }

    /// KineticBlockEntity.calculateStressApplied: return base impact and cache it for
    /// write. Network admission and goggles/tooltips call this even for consumers.
    /// Like Java, the calculation alone does not mark the entity for saving.
    pub fn calculate_stress_applied(&mut self, pos: [i32; 3]) -> Option<f32> {
        let id = *self.at.get(&pos)?;
        Some(self.nodes.get_mut(id as usize)?.calculate_stress_applied())
    }

    /// KineticBlockEntity.calculateAddedStressCapacity: return base capacity and cache
    /// it for write, independently of generated speed or network membership. Generator
    /// goggles/tooltips call this for externally driven generators too.
    pub fn calculate_added_stress_capacity(&mut self, pos: [i32; 3]) -> Option<f32> {
        let id = *self.at.get(&pos)?;
        Some(
            self.nodes
                .get_mut(id as usize)?
                .calculate_added_stress_capacity(),
        )
    }

    /// A part's theoretical speed, its network's stress and capacity, and whether it is
    /// overstressed, as of the last solve (what a stressometer reads).
    pub fn network(&self, pos: [i32; 3]) -> Option<(f32, f32, f32, bool)> {
        let n = &self.nodes[*self.at.get(&pos)? as usize];
        Some((
            n.state.theoretical,
            n.state.stress,
            n.state.capacity,
            n.state.overstressed,
        ))
    }

    /// Create's `KineticBlockEntity.network` and `KineticNetwork.getSize` for a part.
    /// Returns the source's position-based network id and member count, including unloaded
    /// members restored from saves. Returns `None` for an absent part or one without a network.
    /// Reads the existing TorquePropagator without creating a network or copying its state.
    pub fn network_membership(&self, pos: [i32; 3]) -> Option<(i64, u32)> {
        let id = *self.at.get(&pos)?;
        let net = self.nodes[id as usize].state.net?;
        Some((net, self.networks.figures(Some(net)).2))
    }

    /// A part's network stress and capacity, summed over the network's sources and members as
    /// `KineticNetwork.calculateStress` and `calculateCapacity` do at their next run, without
    /// changing the registry.
    pub fn network_totals(&self, pos: [i32; 3]) -> Option<(f32, f32)> {
        let id = *self.at.get(&pos)?;
        let net = self.nodes[id as usize].state.net;
        Some(self.networks.totals(net, &self.nodes))
    }

    /// The members of a part's network that `KineticNetwork.calculateStress` would prune, those
    /// no longer the level's block entity, counted without changing the registry.
    pub fn network_stale_members(&self, pos: [i32; 3]) -> Option<u32> {
        let net = self.nodes[*self.at.get(&pos)? as usize].state.net?;
        Some(self.networks.stale_members(net, &self.nodes))
    }

    /// The speed a part generates (`getGeneratedSpeed`), 0 for one that does not.
    pub fn generated(&self, pos: [i32; 3]) -> Option<f32> {
        Some(self.nodes[*self.at.get(&pos)? as usize].part.generated)
    }

    pub fn speed(&self, pos: [i32; 3]) -> Option<f32> {
        Some(self.nodes[*self.at.get(&pos)? as usize].state.speed)
    }

    /// The speed the part's network turns it at, shown or not (`getTheoreticalSpeed`), and
    /// whether that network is overstressed.
    pub fn theoretical(&self, pos: [i32; 3]) -> Option<(f32, bool)> {
        let n = &self.nodes[*self.at.get(&pos)? as usize];
        Some((n.state.theoretical, n.state.overstressed))
    }

    /// Whether a generator other than the part at `pos` turns its network, through
    /// shafts, cogs and couplings: what `KineticBlockEntity.hasSource` says of a generator that
    /// another source drives. A search of the network: asked only when a generator's own
    /// direction disagrees with its network's.
    pub fn driven_elsewhere(&self, pos: [i32; 3]) -> bool {
        self.at
            .get(&pos)
            .is_some_and(|&id| self.nodes[id as usize].state.source.is_some())
    }

    /// DirectionalShaftHalvesBlockEntity.getSourceFacing: the face nearest the source, however
    /// far it is and whether or not what joins them (a forwarder, a link) is known yet.
    pub fn source_facing(&self, pos: [i32; 3]) -> Option<Dir> {
        let n = &self.nodes[*self.at.get(&pos)? as usize];
        Some(Dir::nearest(sub(n.state.source?, pos)))
    }

    /// The speed of the shaft end on `face`, using the entity's source-relative modifier
    /// (`RotationPropagator.getAxisModifier`). `None` for a face with no shaft end, where Create
    /// asks `hasShaftTowards` first and passes nothing.
    pub fn face_speed(&self, pos: [i32; 3], face: Dir) -> Option<f32> {
        let n = &self.nodes[*self.at.get(&pos)? as usize];
        if n.part.shafts & face.bit() == 0 {
            return None;
        }
        Some(n.state.speed * n.part.rotation.modifier(self.source_facing(pos), face))
    }

    /// The nodes connected to `id`, with the ratio from it to each.
    fn edges(&self, id: u32, out: &mut Vec<(u32, f32)>) {
        out.clear();
        let n = &self.nodes[id as usize];
        let (pos, part) = (n.pos, n.part);
        for o in neighbour_offsets(&part) {
            let Some(&m) = self.at.get(&add(pos, o)) else {
                continue;
            };
            let other = &self.nodes[m as usize].part;
            let mut r = ratio(&part, other, o);
            if r == 0.0 {
                // Create checks both ways (`isConnected(a, b) || isConnected(b, a)`).
                let back = ratio(other, &part, sub([0, 0, 0], o));
                if back != 0.0 {
                    r = 1.0 / back;
                }
            }
            if r != 0.0 {
                out.push((m, r));
            }
        }
        self.extra_edges(pos, out);
        if let Some(far) = self.far.get(&pos) {
            for p in far {
                let joined = self.far.get(p).is_some_and(|b| b.contains(&pos));
                if let Some(&m) = self.at.get(p)
                    && joined
                {
                    out.push((m, 1.0));
                }
            }
        }
    }

    /// The parts at `pos` and at each of `to` turn together (ratio 1) where both list each
    /// other; the networks of all of them solve again.
    pub fn set_far(&mut self, pos: [i32; 3], to: Vec<[i32; 3]>) {
        let mut events = Vec::new();
        let id = self.at.get(&pos).copied();
        // One just read turned by these chains when it was saved.
        let id = id.filter(|&id| !self.nodes[id as usize].state.unread);
        if let Some(id) = id {
            self.handle_removed(id, &mut events);
        }
        self.pending_events.extend(events);
        if let Some(id) = id.filter(|&id| self.nodes[id as usize].live) {
            self.remove_source(id);
        }
        let old = self.far.remove(&pos).unwrap_or_default();
        for p in old.iter().chain(&to).chain(std::iter::once(&pos)) {
            if let Some(&id) = self.at.get(p) {
                self.nodes[id as usize].state.update_speed = true;
                self.dirty.push(id);
            }
        }
        if !to.is_empty() {
            self.far.insert(pos, to);
        }
    }

    /// The parts `id` sets the speed of, or that set its speed (`Couple`), as couplings from the
    /// part that holds the setting; `pull` gets the parts on the other side, to solve with it.
    fn couplings(&self, id: u32, out: &mut Vec<Coupling>, pull: &mut Vec<u32>) {
        let n = &self.nodes[id as usize];
        let at = |p: [i32; 3]| self.at.get(&p).copied();
        if let Some(Couple::Controller(target)) = n.part.couple
            && let Some(cog) = at(add(n.pos, [0, 1, 0]))
            && controls(&n.part, &self.nodes[cog as usize].part)
        {
            out.push(Coupling {
                from: id,
                to: cog,
                kind: Couple::Controller(target),
            });
            pull.push(cog);
        }
        // The other side: the controller below a large cog.
        if n.part.cog == Cog::Large
            && n.part.axis != Axis::Y
            && let Some(c) = at(add(n.pos, [0, -1, 0]))
            && controls(&self.nodes[c as usize].part, &n.part)
        {
            pull.push(c);
        }
    }

    /// KineticBlockEntity.sendData: enqueue a part once when its observable state changes.
    fn mark_changed(&mut self, id: u32) {
        let n = &mut self.nodes[id as usize];
        self.saved_dirty.insert(n.pos);
        if !n.report_queued {
            n.report_queued = true;
            self.changed.push(id);
        }
    }

    /// KineticBlockEntity.updateFromNetwork: sync figures and notify on overstress changes.
    fn update_from_network(&mut self, id: u32, capacity: f32, stress: f32, size: u32) {
        self.networks.clear_entity_dirty(id, &self.nodes);
        let n = &mut self.nodes[id as usize];
        self.saved_dirty.insert(n.pos);
        n.state.network_size = size;
        n.state.capacity = capacity;
        n.state.stress = stress;
        let over = self.rules.overstressed(capacity, stress);
        if over != n.state.overstressed {
            let previous = n.state.speed;
            let shown = if over { 0.0 } else { n.state.theoretical };
            self.add_flicker(id, flicker_gain(previous, shown));
            let n = &mut self.nodes[id as usize];
            n.state.overstressed = over;
            n.state.speed = shown;
            self.speed_notifications.push((n.pos, previous, shown));
            self.mark_changed(id);
            self.on_speed_changed(id, previous);
        }
    }

    /// KineticNetwork.sync calls updateFromNetwork for each member of that network.
    fn sync_network(&mut self, sync: Option<networks::NetworkSync>) {
        if let Some(sync) = sync {
            for id in sync.members {
                self.update_from_network(id, sync.capacity, sync.stress, sync.size);
            }
        }
    }

    /// KineticNetwork.remove resets the departing member's cached figures.
    fn leave_network(&mut self, id: u32) {
        let old = self.nodes[id as usize].state.net;
        // KineticNetwork.remove only calls updateFromNetwork for an enrolled member.
        let enrolled = self.networks.is_member(old, id, &self.nodes);
        self.networks.remove(old, id, &mut self.nodes);
        if enrolled {
            self.update_from_network(id, 0.0, 0.0, 0);
        }
    }

    /// KineticBlockEntity.setNetwork leaves the old network before enrolling in the new one.
    fn set_network(&mut self, id: u32, net: Option<i64>) {
        let old = self.nodes[id as usize].state.net;
        if old == net {
            return;
        }
        self.leave_network(id);
        self.nodes[id as usize].state.net = net;
        self.saved_dirty.insert(self.nodes[id as usize].pos);
        if net.is_some() {
            // KineticNetwork.add owns the initial sync and networkDirty transition.
            if self
                .networks
                .get_or_create_network_for(net)
                .add(id, &mut self.nodes)
            {
                let (stress, capacity, size) = self.networks.figures(net);
                self.update_from_network(id, capacity, stress, size);
                self.networks.mark_entity_dirty(id, &self.nodes);
            }
        }
    }

    /// KineticBlockEntity.initialize: enroll this entity only on its first tick.
    fn initialize_network(&mut self, id: u32) {
        let state = self.nodes[id as usize].state.clone();
        if let Some(net) = state.net {
            let network = self.networks.get_or_create_network_for(Some(net));
            let syncs = network.init_from_te(
                state.capacity,
                state.stress,
                state.network_size,
                &self.nodes,
            );
            for sync in syncs {
                self.sync_network(Some(sync));
            }
            let network = self.networks.get_or_create_network_for(Some(net));
            if state.unread {
                let (capacity, stress) = (state.last_capacity, state.last_stress);
                network.add_silently(id, &mut self.nodes, capacity, stress);
            } else {
                network.add(id, &mut self.nodes);
            }
            self.nodes[id as usize].state.unread = false;
            self.networks.touch(Some(net));
            // One that took its source's speed ([`Kinetics::join_moments`]) may leave the totals as
            // they are, and then nobody tells it of them.
            if self.networks.take_entity_dirty(id, &self.nodes) {
                let (stress, capacity, size) = self.networks.figures(Some(net));
                self.update_from_network(id, capacity, stress, size);
                self.networks.mark_entity_dirty(id, &self.nodes);
            }
        }
    }

    /// A part read that leaves its network, or turns at another speed, before it joined it: what it
    /// had there as it was saved goes from the network's figures.
    fn leave_unread(&mut self, id: u32) {
        let n = &mut self.nodes[id as usize];
        if !std::mem::take(&mut n.state.unread) || n.state.net.is_none() {
            return;
        }
        let state = &n.state;
        let (pos, net, speed) = (n.pos, state.net, state.theoretical.abs());
        let capacity = state.last_capacity * n.part.generated.abs();
        let stress = state.last_stress * speed;
        self.networks
            .get_or_create_network_for(net)
            .leave_unread(pos, capacity, stress);
    }

    /// Deliver onSpeedChanged before a subclass continues its tick: the part, `prevSpeed` and
    /// `getSpeed()` after.
    pub(crate) fn take_speed_notifications(&mut self) -> Vec<([i32; 3], f32, f32)> {
        std::mem::take(&mut self.speed_notifications)
    }

    /// SmartBlockEntity initializes new entities before the first subclass tick.
    pub fn tick_base_through(&mut self, pos: [i32; 3]) {
        if !self
            .at
            .get(&pos)
            .is_some_and(|&id| self.nodes[id as usize].state.lifecycle.is_new())
        {
            return;
        }
        // SmartBlockEntity.tick initializes earlier registered entities before this
        // handle's HandCrankBlockEntity.tick can expire its use.
        let mut pending = self.order.walk_through(View::All, pos);
        let mut events = Vec::new();
        while let Some(pos) = pending.next(&self.order) {
            if let Some(&id) = self.at.get(&pos)
                && self.nodes[id as usize].state.lifecycle.is_new()
            {
                self.tick_base(id, self.now, &mut events);
            }
        }
        self.pending_events.extend(events);
    }

    /// KineticBlockEntity.tick on this live entity's registration turn, after
    /// [`Kinetics::advance`] began the tick. The world supplies the shared entity order,
    /// including non-kinetic pipes. Whether it ran now (not already in this pass).
    pub fn tick_registered_base(&mut self, pos: [i32; 3]) -> bool {
        let mut events = Vec::new();
        let mut ran = false;
        if let Some(&id) = self.at.get(&pos) {
            ran |= self.tick_base(id, self.now, &mut events);
        }
        self.pending_events.extend(events);
        ran
    }

    /// The level walks its block entities in this pass, each with its base tick
    /// ([`Kinetics::tick_registered_base`]): the solve then ticks only those registered after.
    pub fn level_walks(&mut self) {
        self.late.get_or_insert_with(Vec::new);
        self.in_walk = true;
    }

    /// The level's walk of its block entities is over: what registers from now on ticks in
    /// the solve of this pass.
    pub fn level_walked(&mut self) {
        self.in_walk = false;
    }

    /// A turn whose `KineticBlockEntity.tick` does not run: the entity's subclass returned
    /// before its `super.tick()`. It ticks again in the next pass.
    pub fn skip_registered_base(&mut self, pos: [i32; 3]) {
        if let Some(&id) = self.at.get(&pos) {
            let through = self.now.saturating_sub(1);
            let n = &mut self.nodes[id as usize];
            if n.live && !n.state.lifecycle.is_new() {
                n.state.flicker = n.state.flicker(through);
                n.state.flicker_at = self.now;
                n.state.lifecycle = state::Lifecycle::Ticked(self.base_pass + 1);
            }
        }
    }

    /// KineticBlockEntity.tick up to `SmartBlockEntity.tick`'s lazy tick: `attachKinetics` and
    /// `initialize`, for the live entity at `pos` if it has not ticked in this pass.
    /// Whether one began: [`Kinetics::finish_registered_base`] then ends its tick.
    pub fn begin_registered_base(&mut self, pos: [i32; 3]) -> bool {
        let mut events = Vec::new();
        let mut began = false;
        if let Some(&id) = self.at.get(&pos)
            && self.begin_base(id, &mut events)
        {
            self.begun.push(id);
            began = true;
        }
        self.pending_events.extend(events);
        began
    }

    /// The node of the part at `pos`.
    pub(crate) fn node_at(&self, pos: [i32; 3]) -> Option<u32> {
        self.at.get(&pos).copied()
    }

    /// `KineticBlockEntity.tick` of the part `id` at `pos` when it changes nothing there or in
    /// another, which is done with here. False, and nothing done, when it may.
    pub(crate) fn tick_idle(&mut self, id: u32, pos: [i32; 3]) -> bool {
        let waits = !self.came.is_empty()
            || self.networks.has_dirty() && self.networks.is_entity_dirty(id, &self.nodes)
            || !self.speed_notifications.is_empty();
        let n = &mut self.nodes[id as usize];
        if waits
            || !n.live
            || n.pos != pos
            || n.load_origin == LoadOrigin::Legacy
            || n.addon_unsaved
            || n.state.lifecycle.is_new()
            || n.state.update_speed
            || n.state.validate_pending
            || n.state.reactivate_source
            || n.state.chain_signal.is_some()
        {
            return false;
        }
        n.state.lifecycle = state::Lifecycle::Ticked(self.base_pass + 1);
        true
    }

    /// The rest of the base ticks [`Kinetics::begin_registered_base`] began.
    pub fn finish_registered_base(&mut self) {
        let mut events = Vec::new();
        for id in std::mem::take(&mut self.begun) {
            if self.nodes[id as usize].live {
                self.finish_base(id, self.now, &mut events);
            }
        }
        self.pending_events.extend(events);
    }

    fn tick_base(&mut self, id: u32, tick: u64, events: &mut Vec<Event>) -> bool {
        if !self.begin_base(id, events) {
            return false;
        }
        self.finish_base(id, tick, events);
        true
    }

    fn begin_base(&mut self, id: u32, events: &mut Vec<Event>) -> bool {
        self.nodes[id as usize].live && self.begin_tick(id, events)
    }

    fn begin_tick(&mut self, id: u32, events: &mut Vec<Event>) -> bool {
        if self.nodes[id as usize]
            .state
            .lifecycle
            .ran(self.base_pass + 1)
        {
            return false;
        }
        if self.nodes[id as usize].load_origin == LoadOrigin::Legacy {
            return false;
        }
        if self.nodes[id as usize].addon_unsaved {
            if self.loading {
                let stamp = self.nodes[id as usize].stamp;
                self.deferred_addons.push((id, stamp));
                return false;
            }
            self.nodes[id as usize].addon_unsaved = false;
        }
        self.join_came(true);
        if self.nodes[id as usize].state.update_speed {
            self.attach_kinetics(id, events);
        }
        // SmartBlockEntity.tick invokes KineticBlockEntity.initialize after attachKinetics,
        // before the generator's own initialize callback - even when the attach just
        // destroyed this entity (`world.destroyBlock` inside `propagateNewSource` removed it
        // from its network): a first-tick entity's initialize then runs `addSilently` on it
        // and reads it back into the network, where the next recalculation prunes the
        // member the world no longer holds (issue #101).
        if self.nodes[id as usize].state.lifecycle.is_new() {
            self.initialize_network(id);
        }
        true
    }

    fn finish_base(&mut self, id: u32, tick: u64, events: &mut Vec<Event>) {
        let n = &self.nodes[id as usize];
        if n.state.lifecycle.is_new()
            && (n.load_origin == LoadOrigin::Placement
                // Saved while it was to start again on its next tick. A valve handle turns by itself.
                || n.state.saved_at_rest
                    && n.part.context == SequenceContextSource::Inherited
                || n.part.initialization == GeneratorInitialization::EveryLoad)
            && (n.state.source.is_none() || n.part.generated > n.state.theoretical)
        {
            self.update_generated_rotation(id, events);
        }
        // KineticBlockEntity.tick validates on its first callback (the Java constructor
        // leaves validationCountdown at zero) and whenever the countdown ran out since,
        // here in the entity's own turn: after attach and initialize, before the network
        // update. Reuse Lifecycle so tick_base_through and solve cannot repeat
        // initialization in this pass.
        if self.nodes[id as usize].state.lifecycle.is_new()
            || self.nodes[id as usize].state.validate_pending
        {
            self.nodes[id as usize].state.validate_pending = false;
            self.validate_kinetics(id);
        }
        if self.nodes[id as usize].state.lifecycle.is_new() {
            self.scheduler.validate_later(
                tick + self.rules.validation,
                id,
                self.nodes[id as usize].stamp,
            );
        }
        // The flicker tally's decay (`getFlickerScore() - 1`) comes with this turn's mark.
        self.nodes[id as usize].state.lifecycle = state::Lifecycle::Ticked(self.base_pass + 1);
        if self.networks.has_dirty() && self.networks.take_entity_dirty(id, &self.nodes) {
            let net = self.nodes[id as usize].state.net;
            let sync = self.networks.update_network(net, &self.nodes);
            if let Some(ref sync) = sync {
                for &member in &sync.members {
                    let n = &self.nodes[member as usize];
                    if self.watched.contains(&n.pos) {
                        self.touched.push(n.pos);
                    }
                }
            }
            self.sync_network(sync);
        }
        // GeneratingKineticBlockEntity.tick follows the base callback, including
        // its networkDirty update, before the registration walk visits the next entity.
        if self.nodes[id as usize].state.reactivate_source {
            self.update_generated_rotation(id, events);
            self.nodes[id as usize].state.reactivate_source = false;
        }
        // ChainGearshiftBlockEntity.tick runs the base tick before analogSignalChanged.
        if let Some(modifier) = self.nodes[id as usize].state.chain_signal.take() {
            self.saved_dirty.insert(self.nodes[id as usize].pos);
            self.handle_removed(id, events);
            self.remove_source(id);
            if let Some(chain) = &mut self.nodes[id as usize].part.chain {
                chain.modifier = modifier;
            }
            self.propagate_new_source(id, events);
        }
    }

    /// BeltBlock.initBelt invokes attachKinetics immediately for each chain member.
    pub(crate) fn attach_belt(&mut self, pos: [i32; 3]) {
        if let Some(&id) = self.at.get(&pos) {
            let mut events = Vec::new();
            self.attach_kinetics(id, &mut events);
            self.pending_events.extend(events);
        }
    }

    /// Runs queued block entity attachments and generator updates, then syncs network stress.
    pub fn solve(&mut self, events: &mut Vec<Event>) -> SolveStats {
        self.solve_with(events, false, |_, _, _| {})
    }

    /// KineticBlockEntity.tick for every registered entity in level order that has not ticked in
    /// this pass, with `subclass_tick` between two entities: after the earlier one's base tick
    /// and before the later one's. A
    /// block entity ticks as one, so a sequenced gearshift's instruction
    /// (`SequencedGearshiftBlockEntity.tick`) runs right after its own `super.tick()` and before
    /// any entity registered after it has ticked, while its `attachKinetics` still runs first.
    /// `ticking` runs that walk even when nothing was queued: a subclass that ticks every tick
    /// (a running instruction) needs it.
    pub fn solve_with(
        &mut self,
        events: &mut Vec<Event>,
        ticking: bool,
        mut subclass_tick: impl FnMut(&mut Self, [i32; 3], &mut Vec<Event>),
    ) -> SolveStats {
        if !ticking && !self.has_dirty() {
            self.late = None;
            self.walking = false;
            self.loading = false;
            self.base_pass += 1;
            return SolveStats::default();
        }
        self.migrate_saves_without_kinetic_state();
        events.append(&mut self.pending_events);
        self.dirty.clear();
        // KineticBlockEntity.tick runs for registered entities in level order. The
        // indexed walk allocates nothing, excludes later registrations and skips removals.
        // Dirtied members earlier in this order wait until their next base tick.
        let mut turn = |k: &mut Self, pos: [i32; 3], events: &mut Vec<Event>| {
            let mut ran = false;
            if let Some(&id) = k.at.get(&pos) {
                ran |= k.tick_base(id, k.now, events);
            }
            if ran {
                subclass_tick(k, pos, events);
            }
        };
        if let Some(late) = self.late.take() {
            for pos in late {
                turn(self, pos, events);
            }
        } else {
            let mut pending = self.order.walk(View::All);
            while let Some(pos) = pending.next(&self.order) {
                turn(self, pos, events);
            }
        }
        self.apply_waiting();
        self.check_restored_connections(events);
        self.settle_returning();
        for (id, stamp) in std::mem::take(&mut self.deferred_addons) {
            let n = &self.nodes[id as usize];
            if !n.live || n.stamp != stamp {
                continue;
            }
            let pos = n.pos;
            turn(self, pos, events);
        }
        // Keep only outstanding tickets, without allocating or visiting other nodes.
        // A source dirtied after tick_base_through must keep the next pass active:
        // its Lifecycle guard correctly prevents another callback in this pass.
        self.reactivation_due.retain(|&(id, stamp)| {
            let n = &self.nodes[id as usize];
            n.live && n.stamp == stamp && n.state.reactivate_source
        });
        self.validation_due.retain(|&(id, stamp)| {
            let n = &self.nodes[id as usize];
            n.live && n.stamp == stamp && n.state.validate_pending
        });
        // An entity that owes `attachKinetics` since its turn (a state write in a later
        // entity's tick cleared it) keeps the next pass active.
        self.dirty.retain(|&id| {
            let n = &self.nodes[id as usize];
            n.live && n.state.update_speed
        });
        let mut stats = SolveStats::default();
        self.walking = false;
        self.base_pass += 1;
        let mut touched_nets = HashSet::default();
        let mut changed = std::mem::take(&mut self.changed);
        for &id in &changed {
            let n = &mut self.nodes[id as usize];
            if !n.live || !n.report_queued {
                continue;
            }
            n.report_queued = false;
            n.fresh = false;
            events.push(Event::Speed {
                pos: n.pos,
                speed: n.state.speed,
                theoretical: n.state.theoretical,
                overstressed: n.state.overstressed,
            });
            if n.state.net.is_some() {
                touched_nets.insert(n.state.net);
            } else {
                stats.nodes += 1;
                // KineticBlockEntity.removeSource calls onSpeedChanged after setNetwork(null).
                // Gauges must read the stopped part even though no network can enumerate it.
                if self.watched.contains(&n.pos) {
                    self.touched.push(n.pos);
                }
            }
        }
        changed.clear();
        self.changed = changed;
        for &net in &touched_nets {
            for id in self.networks.members(net, &self.nodes) {
                let n = &self.nodes[id as usize];
                stats.nodes += 1;
                if self.watched.contains(&n.pos) {
                    self.touched.push(n.pos);
                }
            }
        }
        stats.components = touched_nets.len() as u32;
        events.append(&mut self.pending_events);
        stats
    }

    /// `edges`, in the order Create visits neighbours: the six faces, the diagonals with x
    /// fastest, then far parts.
    fn java_order(&self, id: u32) -> Vec<(u32, f32)> {
        let mut out = Vec::new();
        self.edges(id, &mut out);
        let pos = self.nodes[id as usize].pos;
        let key = |m: u32| {
            let o = sub(self.nodes[m as usize].pos, pos);
            match Dir::from_offset(o) {
                Some(d) => d as i32,
                None if o.iter().all(|c| c.abs() <= 1) => {
                    6 + (o[2] + 1) * 9 + (o[1] + 1) * 3 + (o[0] + 1)
                }
                None => 100,
            }
        };
        out.sort_by_key(|&(m, _)| key(m));
        out
    }
}

/// What `KineticBlockEntity.onSpeedChanged` adds to a part's flicker tally when its speed goes
/// from `before` to `after`: 5 when it starts, stops or turns round.
fn flicker_gain(before: f32, after: f32) -> i32 {
    let from_or_to_zero = (before == 0.0) != (after == 0.0);
    let swap = !from_or_to_zero && before != 0.0 && before.signum() != after.signum();
    if from_or_to_zero || swap { 5 } else { 0 }
}

/// A coupling found while solving: `from` holds the setting (the controller), `to` the part it
/// sets.
#[derive(Clone, Copy, Debug)]
struct Coupling {
    from: u32,
    to: u32,
    kind: Couple,
}

/// `RotationPropagator.isLargeCogToSpeedController`: a large cog on a horizontal axis right above
/// a speed controller, across the controller's axis.
fn controls(controller: &Part, cog: &Part) -> bool {
    matches!(controller.couple, Some(Couple::Controller(_)))
        && cog.cog == Cog::Large
        && cog.axis != Axis::Y
        && cog.axis != controller.axis
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_direction_index_round_trips_and_other_numbers_are_none() {
        for (i, d) in Dir::ALL.into_iter().enumerate() {
            assert_eq!(d.index(), i as i32);
            assert_eq!(Dir::from_index(d.index()), Some(d));
        }
        for i in [-1, 6, i32::MIN, i32::MAX] {
            assert_eq!(Dir::from_index(i), None);
        }
    }

    #[test]
    fn a_face_table_ratio_reads_each_source_and_output_pair() {
        let mut ratios = [[0.0; 6]; 6];
        ratios[Dir::East as usize][Dir::West as usize] = 0.5;
        ratios[Dir::East as usize][Dir::Up as usize] = 2.0;
        let r = ShaftRotation::Faces(ratios);
        // No source yet, and the face it came from, always pass 1.
        assert_eq!(r.modifier(None, Dir::West), 1.0);
        assert_eq!(r.modifier(Some(Dir::East), Dir::East), 1.0);
        assert_eq!(r.modifier(Some(Dir::East), Dir::West), 0.5);
        assert_eq!(r.modifier(Some(Dir::East), Dir::Up), 2.0);
        assert_eq!(r.modifier(Some(Dir::East), Dir::Down), 0.0);
        assert_eq!(r.modifier(Some(Dir::Up), Dir::West), 0.0);
    }

    #[test]
    fn a_face_table_can_say_what_a_gearbox_says() {
        let mut ratios = [[0.0; 6]; 6];
        for from in Dir::ALL {
            for to in Dir::ALL {
                ratios[from as usize][to as usize] =
                    ShaftRotation::Gearbox.modifier(Some(from), to);
            }
        }
        let faces = ShaftRotation::Faces(ratios);
        for from in Dir::ALL {
            for to in Dir::ALL {
                assert_eq!(
                    faces.modifier(Some(from), to),
                    ShaftRotation::Gearbox.modifier(Some(from), to),
                    "{from:?} {to:?}"
                );
            }
        }
    }

    #[test]
    fn a_face_table_ratio_scales_the_speed_past_it() {
        let mut k = Kinetics::new();
        k.set([0, 0, 0], motor(Dir::East, 64.0));
        // From the shaft on its west, it halves the speed it passes east.
        let mut ratios = [[1.0; 6]; 6];
        ratios[Dir::West as usize][Dir::East as usize] = 0.5;
        k.set(
            [1, 0, 0],
            Part {
                rotation: ShaftRotation::Faces(ratios),
                ..Part::shaft(Axis::X)
            },
        );
        k.set([2, 0, 0], Part::shaft(Axis::X));
        solve(&mut k);
        // Entering from the west, the part turns as the motor does, and passes half on east.
        assert_eq!(k.speed([1, 0, 0]), Some(64.0));
        assert_eq!(k.face_speed([1, 0, 0], Dir::East), Some(32.0));
        assert_eq!(k.speed([2, 0, 0]), Some(32.0));
        // The table is per direction: driven from the east, it doubles instead.
        let mut k = Kinetics::new();
        let mut ratios = [[1.0; 6]; 6];
        ratios[Dir::East as usize][Dir::West as usize] = 2.0;
        k.set([2, 0, 0], motor(Dir::West, 64.0));
        k.set(
            [1, 0, 0],
            Part {
                rotation: ShaftRotation::Faces(ratios),
                ..Part::shaft(Axis::X)
            },
        );
        k.set([0, 0, 0], Part::shaft(Axis::X));
        solve(&mut k);
        // A motor facing west turns at -64 along x, so the doubled side is -128.
        assert_eq!(k.face_speed([1, 0, 0], Dir::West), Some(-128.0));
        assert_eq!(k.speed([0, 0, 0]), Some(-128.0));
        // A zero is no connection that way: nothing past it turns.
        let mut k = Kinetics::new();
        let mut ratios = [[1.0; 6]; 6];
        ratios[Dir::West as usize][Dir::East as usize] = 0.0;
        k.set([0, 0, 0], motor(Dir::East, 64.0));
        k.set(
            [1, 0, 0],
            Part {
                rotation: ShaftRotation::Faces(ratios),
                ..Part::shaft(Axis::X)
            },
        );
        k.set([2, 0, 0], Part::shaft(Axis::X));
        solve(&mut k);
        assert_eq!(k.face_speed([1, 0, 0], Dir::East), Some(0.0));
        assert_eq!(k.speed([2, 0, 0]), Some(0.0));
    }

    #[test]
    fn live_base_turn_attaches_deferred_kinetic_entities() {
        let mut k = Kinetics::new();
        let drive = [1, 0, 0];
        let pump = [2, 0, 0];
        k.set([0, 0, 0], motor(Dir::East, 64.));
        k.set(drive, Part::shaft(Axis::X));
        k.set(pump, Part::shaft(Axis::X));
        solve(&mut k);
        k.advance();
        // onPlace on a retained entity defers attachKinetics until its turn.
        k.change_block_state(drive, Part::shaft(Axis::X), false);
        assert_eq!(k.speed(drive), Some(0.));
        k.tick_registered_base(drive);
        k.tick_registered_base(pump);
        assert_eq!(k.speed(drive), Some(64.));
        assert_eq!(k.speed(pump), Some(64.));
    }

    #[test]
    fn source_changed_after_base_callback_waits_for_next_pass() {
        let mut k = Kinetics::new();
        let pos = [0, 0, 0];
        k.set(pos, motor(Dir::East, 16.0));
        k.tick_base_through(pos);
        assert_eq!(k.speed(pos), Some(16.0));
        // KineticBlockEntity.switchToBlockState schedules generator reactivation.
        // Its base callback already ran, so Java waits until the next entity tick.
        k.switch_block_state(pos, false, true);
        k.advance();
        solve(&mut k);
        assert_eq!(k.speed(pos), Some(0.0));
        k.advance();
        solve(&mut k);
        assert_eq!(k.speed(pos), Some(16.0));
    }

    #[test]
    fn network_dirty_membership_is_cancelled_before_slot_reuse() {
        let mut k = Kinetics::new();
        let pos = [0, 0, 0];
        k.set(pos, motor(Dir::East, 16.0));
        solve(&mut k);
        let id = k.at[&pos];
        let net = k.nodes[id as usize].state.net;
        assert!(!k.networks.has_dirty());
        k.networks.mark_entity_dirty(id, &k.nodes);
        assert!(k.networks.has_dirty());
        let (stress, capacity, size) = k.networks.figures(net);
        k.update_from_network(id, capacity, stress, size);
        assert!(
            !k.networks.has_dirty(),
            "updateFromNetwork cancels the queued flag"
        );
        k.networks.mark_entity_dirty(id, &k.nodes);
        k.unload(pos);
        assert!(!k.networks.has_dirty(), "an unloaded entity cannot tick");
        k.set(pos, motor(Dir::East, 16.0));
        assert_eq!(k.at[&pos], id, "exercise a recycled node slot");
        k.networks.mark_dirty(net, &mut k.nodes);
        assert!(
            !k.networks.has_dirty(),
            "the old member must not dirty its replacement"
        );
        k.networks.mark_entity_dirty(id, &k.nodes);
        k.remove(pos);
        assert!(
            !k.networks.has_dirty(),
            "removal cancels the new entity's flag too"
        );
    }

    #[test]
    fn early_reload_keeps_caches_until_a_member_syncs_changed_totals() {
        // Create Java issue #59: motor/press reloaded at tick 1, then gauge
        // and valve admitted. At tick 3 the motor still caches stress 0, size 1;
        // the gauge caches 0, size 3. Tick 4 synchronizes stress 256 and size 4.
        let mut k = Kinetics::new();
        let motor = Part {
            initialization: GeneratorInitialization::EveryLoad,
            generated: 16.0,
            capacity: 16384.0,
            ..Part::half(Dir::East)
        };
        let press = Part {
            impact: 8.0,
            ..Part::shaft(Axis::X)
        };
        k.set([0, 8, 0], motor);
        solve(&mut k);
        k.set([1, 8, 0], press);
        let motor = Part {
            generated: 32.0,
            ..motor
        };
        k.set([0, 8, 0], motor);
        let saved = [
            k.saved_state([0, 8, 0]).unwrap(),
            k.saved_state([1, 8, 0]).unwrap(),
        ];
        for x in 0..2 {
            k.unload([x, 8, 0]);
        }
        for (x, part) in [motor, press].into_iter().enumerate() {
            k.set([x as i32, 8, 0], part);
            k.restore_state([x as i32, 8, 0], saved[x]);
        }
        solve(&mut k);
        k.set(
            [2, 8, 0],
            Part {
                speed_changed: SpeedChanged::StressGauge,
                ..Part::shaft(Axis::X)
            },
        );
        solve(&mut k);
        let cached = |k: &Kinetics, x| k.saved_state([x, 8, 0]).unwrap().network.unwrap();
        let m = cached(&k, 0);
        assert_eq!((m.stress, m.capacity, m.size), (0.0, 524288.0, 1));
        let g = cached(&k, 2);
        assert_eq!((g.stress, g.size), (0.0, 3));
        k.set([3, 8, 0], Part::half(Dir::West));
        solve(&mut k);
        for x in 0..4 {
            let m = cached(&k, x);
            assert_eq!((m.stress, m.capacity, m.size), (256.0, 524288.0, 4));
        }
    }

    #[test]
    fn gearbox_keeps_incoming_speed_in_each_source_face_frame() {
        // Observed Create gearbox-*.json: entity takes the motor's 16 RPM;
        // RotationPropagator.getAxisModifier sets each other face relative to it.
        for axis in [Axis::X, Axis::Y, Axis::Z] {
            for input in Dir::ALL.into_iter().filter(|d| d.axis() != axis) {
                let mut k = Kinetics::new();
                let pos = [0, 0, 0];
                k.set(pos, Part::gearbox(axis));
                k.set(
                    input.offset(),
                    motor(
                        input.opposite(),
                        convert_to_direction(16.0, input.opposite()),
                    ),
                );
                solve(&mut k);
                assert_eq!(k.speed(pos), Some(16.0));
                assert_eq!(k.saved_state(pos).unwrap().speed, 16.0);
                assert_eq!(k.face_speed(pos, input), Some(16.0));
                assert_eq!(k.face_speed(pos, input.opposite()), Some(-16.0));
                for along in [true, false] {
                    let face = Dir::from_axis(axis, along);
                    assert_eq!(k.face_speed(pos, face), None, "no shaft on {face:?}");
                }
            }
        }
    }

    #[test]
    fn a_shaft_has_no_speed_on_its_sides() {
        // `hasShaftTowards` comes before `getAxisModifier`: a shaft's sides pass nothing.
        let mut k = Kinetics::new();
        k.set([0, 0, 0], motor(Dir::East, 16.0));
        k.set([1, 0, 0], Part::shaft(Axis::X));
        solve(&mut k);
        assert!(k.face_speed([1, 0, 0], Dir::East).is_some());
        assert!(k.face_speed([1, 0, 0], Dir::West).is_some());
        for face in [Dir::Up, Dir::Down, Dir::North, Dir::South] {
            assert_eq!(k.face_speed([1, 0, 0], face), None, "{face:?}");
        }
    }

    #[test]
    fn split_shaft_keeps_one_incoming_speed_from_either_end() {
        // ClutchBlockEntity/GearshiftBlockEntity.getRotationSpeedModifier:
        // powered output 0/-1, source face 1; the saved entity speed stays 16.
        for axis in [Axis::X, Axis::Y, Axis::Z] {
            for positive in [false, true] {
                for modifier in [0.0, -1.0, 1.0] {
                    let input = Dir::from_axis(axis, positive);
                    let mut k = Kinetics::new();
                    k.set([0, 0, 0], Part::split_shaft(axis, modifier));
                    k.set(
                        input.offset(),
                        motor(
                            input.opposite(),
                            convert_to_direction(16.0, input.opposite()),
                        ),
                    );
                    k.set(input.opposite().offset(), Part::shaft(axis));
                    solve(&mut k);
                    assert_eq!(k.saved_state([0, 0, 0]).unwrap().speed, 16.0);
                    assert_eq!(k.face_speed([0, 0, 0], input), Some(16.0));
                    assert_eq!(k.speed(input.opposite().offset()), Some(16.0 * modifier));
                }
            }
        }
    }

    #[test]
    fn source_membership_follows_the_immediate_driver() {
        let mut k = Kinetics::new();
        k.set([0, 0, 0], motor(Dir::East, 16.0));
        k.set([1, 0, 0], Part::shaft(Axis::X));
        k.set([2, 0, 0], Part::shaft(Axis::X));
        solve(&mut k);
        let middle = k.at[&[1, 0, 0]];
        let end = k.at[&[2, 0, 0]];
        assert_eq!(
            k.nodes[end as usize].state.source,
            Some(k.nodes[middle as usize].pos)
        );
        assert_eq!(k.nodes[end as usize].state.net, Some(network_id([0, 0, 0])));
        assert_eq!(k.networks.figures(Some(network_id([0, 0, 0]))).2, 3);
        k.remove([1, 0, 0]);
        solve(&mut k);
        assert_eq!(k.nodes[end as usize].state.source, None);
        assert_eq!(k.speed([2, 0, 0]), Some(0.0));
        assert_eq!(k.networks.figures(Some(network_id([0, 0, 0]))).2, 1);
    }

    #[test]
    fn changing_a_part_in_place_keeps_its_validation_deadline() {
        // `KineticBlockEntity.validationCountdown` is not touched by a value change: the shaft
        // still validates 61 ticks after its first tick, not 61 after the change.
        let mut k = Kinetics::new();
        k.set([0, 0, 0], motor(Dir::East, 16.0));
        k.set([1, 0, 0], Part::shaft(Axis::X));
        solve(&mut k);
        for _ in 0..30 {
            k.advance();
        }
        k.set(
            [1, 0, 0],
            Part {
                impact: 1.0,
                ..Part::shaft(Axis::X)
            },
        );
        solve(&mut k);
        assert_eq!(k.speed([1, 0, 0]), Some(16.0));
        // Simulate the source disappearing without handleRemoved.
        let root = k.at[&[0, 0, 0]];
        k.nodes[root as usize].live = false;
        for _ in 0..30 {
            k.advance();
        }
        assert_eq!(k.speed([1, 0, 0]), Some(16.0));
        k.advance();
        assert!(k.has_dirty());
        solve(&mut k);
        assert_eq!(k.speed([1, 0, 0]), Some(0.0));
    }

    #[test]
    fn validation_clears_a_source_whose_block_entity_disappeared() {
        let mut k = Kinetics::new();
        k.set([0, 0, 0], motor(Dir::East, 16.0));
        k.set([1, 0, 0], Part::shaft(Axis::X));
        solve(&mut k);
        // Simulate a source disappearing without handleRemoved (e.g. external unload).
        let root = k.at[&[0, 0, 0]];
        k.nodes[root as usize].live = false;
        for _ in 0..60 {
            k.advance();
        }
        assert_eq!(k.speed([1, 0, 0]), Some(16.0));
        k.advance();
        assert!(k.has_dirty());
        solve(&mut k);
        assert_eq!(k.speed([1, 0, 0]), Some(0.0));
    }

    #[test]
    fn validation_clears_a_source_missing_from_a_loaded_column() {
        // KineticBlockEntity.validateKinetics: no kinetic block entity at `source` clears it
        // when the position is loaded, and waits while it is not (`Level.isLoaded`).
        let mut k = Kinetics::new();
        k.set([15, 0, 0], motor(Dir::East, 16.0));
        k.set([16, 0, 0], Part::shaft(Axis::X));
        k.set([17, 0, 0], Part::shaft(Axis::X));
        solve(&mut k);
        // The source's column unloads, and the entity it held is gone when it loads again.
        k.unload([15, 0, 0]);
        k.column_unloaded(0, 0);
        for _ in 0..61 {
            k.advance();
        }
        solve(&mut k);
        assert_eq!(k.speed([16, 0, 0]), Some(16.0), "unloaded: not checked");
        let source = k.saved_state([16, 0, 0]).unwrap().source;
        assert_eq!(source, Some([15, 0, 0]));
        k.column_loaded(0, 0);
        for _ in 0..61 {
            k.advance();
        }
        solve(&mut k);
        assert_eq!(k.saved_state([16, 0, 0]).unwrap().source, None);
        assert_eq!(k.speed([16, 0, 0]), Some(0.0));
        // removeSource left the shaft at rest, so detachKinetics had nothing to detach; the
        // shaft it drove clears its own source when its turn comes right after.
        assert_eq!(k.speed([17, 0, 0]), Some(0.0));
    }

    /// Shafts at x 14..18 on motor 13, each saved in its column's own moment: `turning` says
    /// which of the two columns was written before the motor stopped.
    fn torn(turning: [bool; 2], motor_there: bool) -> Kinetics {
        torn_in(turning, motor_there, [14, 15, 16, 17])
    }

    /// [`torn`], the shafts loaded in the order `xs`.
    fn torn_in(turning: [bool; 2], motor_there: bool, xs: [i32; 4]) -> Kinetics {
        let mut k = Kinetics::new();
        if motor_there {
            k.set([13, 0, 0], motor(Dir::East, 0.0));
            assert!(k.restore_state([13, 0, 0], SavedKineticState::default()));
        }
        for x in xs {
            k.set([x, 0, 0], Part::shaft(Axis::X));
            let on = turning[usize::from(x > 15)];
            let net = on.then(|| SavedNetwork {
                id: network_id([13, 0, 0]),
                stress: 0.0,
                capacity: 4096.0,
                size: 5,
                added_stress: 0.0,
                added_capacity: 0.0,
            });
            let saved = SavedKineticState {
                speed: if on { -4.0 } else { 0.0 },
                sequence: None,
                source: on.then_some([x - 1, 0, 0]),
                network: net,
                needs_speed_update: false,
                through: None,
            };
            assert!(k.restore_state([x, 0, 0], saved));
        }
        k
    }

    fn speeds(k: &Kinetics) -> Vec<f32> {
        (14..18).map(|x| k.speed([x, 0, 0]).unwrap()).collect()
    }

    /// The speeds once `k` ran long enough for the shafts to stop one after the other: each looks at
    /// its source every 61 ticks.
    fn settled(mut k: Kinetics) -> Vec<f32> {
        k.column_loaded(0, 0);
        k.column_loaded(1, 0);
        for _ in 0..310 {
            solve(&mut k);
            k.advance();
        }
        speeds(&k)
    }

    #[test]
    fn a_line_saved_before_its_source_stopped_stops() {
        for turning in [[false, true], [true, false], [true, true]] {
            for motor_there in [false, true] {
                for xs in [[14, 15, 16, 17], [17, 16, 15, 14]] {
                    let k = torn_in(turning, motor_there, xs);
                    assert_eq!(settled(k), [0.0; 4], "{turning:?} {motor_there} {xs:?}");
                }
            }
        }
    }

    /// Shafts at x 13..19 on the motor at 12, whose speed is `now`; those past the column border at
    /// 16 were written when it was `then`. Ticked in the order `xs`, the column that has none of
    /// `late` a few ticks before the other.
    fn halves(now: f32, then: f32, xs: &[i32], late: Option<i32>) -> (Kinetics, Vec<Event>) {
        let mut k = Kinetics::new();
        let mut events = Vec::new();
        for turn in 0..2 {
            for &x in xs {
                let column = x >> 4;
                if (late == Some(column)) != (turn == 1) {
                    continue;
                }
                let speed = if column == 0 { now } else { then };
                let part = if x == 12 {
                    motor(Dir::East, now)
                } else {
                    Part {
                        impact: 2.0,
                        ..Part::shaft(Axis::X)
                    }
                };
                k.set([x, 0, 0], part);
                let saved = SavedKineticState {
                    speed,
                    source: (x != 12).then_some([x - 1, 0, 0]),
                    network: Some(SavedNetwork {
                        id: network_id([12, 0, 0]),
                        stress: 12.0 * speed.abs(),
                        capacity: motor(Dir::East, now).capacity * speed.abs(),
                        size: 7,
                        added_stress: part.impact,
                        added_capacity: if x == 12 { part.capacity } else { 0.0 },
                    }),
                    ..SavedKineticState::default()
                };
                assert!(k.restore_state([x, 0, 0], saved));
                k.column_loaded(column, 0);
            }
            for _ in 0..3 {
                k.advance();
                k.solve(&mut events);
            }
        }
        for _ in 0..130 {
            k.advance();
            k.solve(&mut events);
        }
        (k, events)
    }

    /// One half of a line was written before its motor turned round or changed its speed, and the
    /// other after: nothing breaks, and all of it turns as the motor does.
    #[test]
    fn halves_of_a_line_from_two_moments_turn_with_their_motor() {
        let up: Vec<i32> = (12..19).collect();
        let down: Vec<i32> = up.iter().rev().copied().collect();
        let mixed = [16, 15, 18, 12, 17, 13, 14];
        for (now, then) in [(32.0, -32.0), (-32.0, 32.0), (64.0, 32.0), (32.0, 64.0)] {
            for xs in [&up[..], &down, &mixed] {
                for late in [None, Some(0), Some(1)] {
                    let (k, events) = halves(now, then, xs, late);
                    let why = format!("{now} {then} {xs:?} {late:?}");
                    let broke = events.iter().any(|e| matches!(e, Event::Break { .. }));
                    assert!(!broke, "{why}: {events:?}");
                    for x in 12..19 {
                        assert_eq!(k.speed([x, 0, 0]), Some(now), "{x}: {why}");
                    }
                    let figures = (12.0 * now.abs(), motor(Dir::East, now).capacity * now.abs());
                    assert_eq!(k.network_totals([12, 0, 0]), Some(figures), "{why}");
                    let (_, size) = k.network_membership([12, 0, 0]).unwrap();
                    assert_eq!(size, 7, "{why}");
                    assert_eq!(k.flicker_score([17, 0, 0]), 0, "{why}");
                }
            }
        }
    }

    /// A line from the motor at 2, whose far columns 1 and 2 are read back after it changed to
    /// `then`; `last` is at the far end.
    fn motor_changed_while_away(first: Part, then: Part, last: Part, order: [i32; 2]) -> Kinetics {
        let mut k = Kinetics::new();
        let run = |k: &mut Kinetics, ticks: u32| {
            for _ in 0..ticks {
                k.advance();
                k.solve(&mut Vec::new());
            }
        };
        (0..3).for_each(|c| k.column_loaded(c, 0));
        k.set([2, 0, 0], first);
        for x in 3..41 {
            k.set([x, 0, 0], Part::shaft(Axis::X));
        }
        run(&mut k, 5);
        k.set([41, 0, 0], last);
        run(&mut k, 130);
        let parts = |c: i32| (3..42).filter(move |x| x >> 4 == c);
        let saved: HashMap<i32, _> = (16..42)
            .map(|x| (x, k.saved_state([x, 0, 0]).unwrap()))
            .collect();
        for c in [1, 2] {
            parts(c).for_each(|x| k.unload([x, 0, 0]));
            k.column_unloaded(c, 0);
        }
        k.remove([2, 0, 0]);
        run(&mut k, 3);
        k.set([2, 0, 0], then);
        run(&mut k, 130);
        for c in order {
            k.column_loaded(c, 0);
            for x in parts(c) {
                let part = if x == 41 { last } else { Part::shaft(Axis::X) };
                k.set([x, 0, 0], part);
                assert!(k.restore_state([x, 0, 0], saved[&x]));
            }
            run(&mut k, 3);
        }
        run(&mut k, 130);
        k
    }

    /// What comes back to a line at another speed counts for its stress, and all of it stalls.
    #[test]
    fn a_load_that_comes_back_to_a_weaker_motor_stalls_it() {
        let load = Part {
            impact: 80.0,
            ..Part::shaft(Axis::X)
        };
        for order in [[1, 2], [2, 1]] {
            let k = motor_changed_while_away(
                motor(Dir::East, 64.0),
                motor(Dir::East, -8.0),
                load,
                order,
            );
            for x in 2..42 {
                assert_eq!(k.speed([x, 0, 0]), Some(0.0), "{x} {order:?}");
            }
            assert_eq!(k.network_totals([2, 0, 0]), Some((640.0, 512.0)));
        }
    }

    /// A second motor on a line that comes back slower or turned round does as when it is there.
    #[test]
    fn a_motor_that_comes_back_to_a_changed_line_takes_it_over_or_breaks() {
        for order in [[1, 2], [2, 1]] {
            let end = motor(Dir::West, -32.0);
            let with = |rpm| {
                motor_changed_while_away(motor(Dir::East, 64.0), motor(Dir::East, rpm), end, order)
            };
            let (slow, turned) = (with(8.0), with(-64.0));
            for x in 2..42 {
                assert_eq!(slow.speed([x, 0, 0]), Some(32.0), "{x} {order:?}");
            }
            assert_eq!(turned.speed([41, 0, 0]), None);
            assert_eq!(turned.speed([40, 0, 0]), Some(-64.0));
        }
    }

    /// Two parts of one column were written at once, so Create's rule holds for them.
    #[test]
    fn a_line_driven_two_ways_in_one_column_breaks_as_it_loads() {
        let mut k = Kinetics::new();
        for (x, speed) in [(1, 32.0), (2, -32.0)] {
            k.set([x, 0, 0], Part::shaft(Axis::X));
            let saved = SavedKineticState {
                speed,
                source: (x == 2).then_some([1, 0, 0]),
                ..SavedKineticState::default()
            };
            assert!(k.restore_state([x, 0, 0], saved));
        }
        k.column_loaded(0, 0);
        assert!(solve(&mut k).contains(&Event::Break { pos: [1, 0, 0] }));
    }

    #[test]
    fn two_shafts_saved_turning_each_other_stop() {
        let mut k = torn([true, true], false);
        k.nodes[k.at[&[15, 0, 0]] as usize].state.source = Some([16, 0, 0]);
        k.nodes[k.at[&[14, 0, 0]] as usize].state.source = Some([15, 0, 0]);
        assert_eq!(settled(k), [0.0; 4]);
    }

    /// What turns them may be in a column that isn't loaded.
    #[test]
    fn two_shafts_saved_turning_each_other_wait_for_their_motor_s_column() {
        let mut k = torn([true, true], false);
        k.nodes[k.at[&[15, 0, 0]] as usize].state.source = Some([16, 0, 0]);
        for n in &mut k.nodes {
            n.state.net = Some(network_id([40, 0, 0]));
        }
        for x in [14, 17] {
            k.remove([x, 0, 0]);
        }
        k.column_loaded(1, 0);
        solve(&mut k);
        assert_eq!(k.speed([15, 0, 0]), Some(-4.0));
        assert_eq!(k.speed([16, 0, 0]), Some(-4.0));
    }

    /// Saved as it was to attach again, a shaft keeps what it turns: that doesn't stop meanwhile.
    #[test]
    fn a_shaft_saved_before_it_attaches_keeps_what_it_turns() {
        let mut k = torn_in([true, true], false, [15, 14, 16, 17]);
        k.set([13, 0, 0], motor(Dir::East, -4.0));
        let net = k.saved_state([16, 0, 0]).unwrap().network;
        let turning = SavedKineticState {
            speed: -4.0,
            network: net,
            ..SavedKineticState::default()
        };
        assert!(k.restore_state([13, 0, 0], turning));
        let waiting = &mut k.nodes[k.at[&[15, 0, 0]] as usize].state;
        (waiting.source, waiting.net) = (None, None);
        (waiting.speed, waiting.theoretical) = (0.0, 0.0);
        waiting.saved_waiting = true;
        solve(&mut k);
        assert_eq!(speeds(&k), [-4.0; 4]);
        assert_eq!(k.flicker_score([16, 0, 0]), 0);
    }

    #[test]
    fn a_network_id_says_where_its_generator_is() {
        for p in [[0, 0, 0], [-1, -64, 1], [29_999_999, 319, -30_000_000]] {
            assert_eq!(network_pos(network_id(p)), p);
        }
    }

    /// The line's column comes in after its source's, and the other way round.
    #[test]
    fn a_stopped_line_is_seen_whichever_column_comes_first() {
        for late in [0, 1] {
            let all = torn([false, true], false);
            let saved = |p| SavedKineticState {
                needs_speed_update: false,
                through: None,
                ..all.saved_state(p).unwrap()
            };
            let mut k = Kinetics::new();
            for column in [1 - late, late] {
                for x in (14..18).filter(|x| x >> 4 == column) {
                    k.set([x, 0, 0], Part::shaft(Axis::X));
                    assert!(k.restore_state([x, 0, 0], saved([x, 0, 0])));
                }
                k.column_loaded(column, 0);
                for _ in 0..70 {
                    solve(&mut k);
                    k.advance();
                }
                if column == 1 && late == 0 {
                    assert_eq!(k.speed([16, 0, 0]), Some(-4.0), "its source isn't here yet");
                }
            }
            assert_eq!(speeds(&k), [0.0; 4], "{late}");
        }
    }

    /// Saved at rest beside a line that turns, a shaft whose motor runs turns with it again.
    #[test]
    fn a_line_saved_at_rest_turns_again_with_its_motor() {
        let mut k = torn([false, true], false);
        k.set([13, 0, 0], motor(Dir::East, -4.0));
        let net = k.saved_state([16, 0, 0]).unwrap().network;
        let saved = SavedKineticState {
            speed: -4.0,
            network: net,
            ..SavedKineticState::default()
        };
        assert!(k.restore_state([13, 0, 0], saved));
        assert_eq!(settled(k), [-4.0; 4]);
    }

    #[test]
    fn sourceless_validation_stops_the_part_without_a_flicker_bump() {
        // validateKinetics: a part with no source whose generated speed is 0 only sets
        // `speed = 0`: no onSpeedChanged, so no +5 on the tally and no callbacks.
        let mut k = Kinetics::new();
        let pos = [0, 0, 0];
        k.set(pos, motor(Dir::East, 16.0));
        solve(&mut k);
        // The generator's part stops generating without updateGeneratedRotation.
        k.read_part(pos, Part::half(Dir::East));
        for _ in 0..60 {
            k.advance();
        }
        assert_eq!(k.flicker_score(pos), 0);
        k.take_speed_notifications();
        k.advance();
        solve(&mut k);
        assert_eq!(k.speed(pos), Some(0.0));
        assert_eq!(k.flicker_score(pos), 0, "no +5 from the speed reset");
        assert!(k.take_speed_notifications().is_empty());
    }

    /// `propagateNewSource` calls `onSpeedChanged` whatever speed the new source gives.
    #[test]
    fn a_part_hears_of_another_source_at_the_same_speed() {
        let mut k = Kinetics::new();
        k.set([0, 8, 0], motor(Dir::East, 32.0));
        for x in [1, 3] {
            k.set([x, 8, 0], Part::shaft(Axis::X));
        }
        k.set([4, 8, 0], motor(Dir::West, -32.0));
        solve(&mut k);
        let net = |k: &Kinetics, x| k.nodes[k.at[&[x, 8, 0]] as usize].state.net;
        assert_ne!(net(&k, 1), net(&k, 3));
        k.take_speed_notifications();
        k.set([2, 8, 0], Part::shaft(Axis::X));
        solve(&mut k);
        assert_eq!(net(&k, 1), net(&k, 3), "one line took the other over");
        let told = k.take_speed_notifications();
        assert!(
            told.iter()
                .any(|(p, before, now)| *p != [2, 8, 0] && (*before, *now) == (32.0, 32.0)),
            "{told:?}"
        );
    }

    #[test]
    fn validation_runs_in_the_entitys_own_turn_after_an_earlier_attach() {
        // Create validates inside each entity's tick: the shaft attached earlier in the same
        // tick already turns when the one behind it checks its source. A batch before all
        // ticks saw it at rest and cleared the source (and flickered the tally).
        let mut k = Kinetics::new();
        k.set([0, 0, 0], motor(Dir::East, 16.0));
        k.set([1, 0, 0], Part::shaft(Axis::X));
        k.set([2, 0, 0], Part::shaft(Axis::X));
        solve(&mut k);
        for _ in 0..60 {
            k.advance();
        }
        // The middle shaft's block state is replaced: it re-attaches on its turn this tick.
        k.change_block_state([1, 0, 0], Part::shaft(Axis::X), false);
        assert_eq!(k.speed([1, 0, 0]), Some(0.0));
        k.advance();
        solve(&mut k);
        assert_eq!(k.speed([1, 0, 0]), Some(16.0));
        assert_eq!(k.speed([2, 0, 0]), Some(16.0));
        let source = k.saved_state([2, 0, 0]).unwrap().source;
        assert_eq!(source, Some([1, 0, 0]), "kept by validation");
        assert_eq!(k.flicker_score([2, 0, 0]), 0, "never stopped");
    }

    #[test]
    fn a_generator_reads_its_tally_before_its_own_change_adds_5() {
        // updateGeneratedRotation propagates (applyNewSpeed) before onSpeedChanged adds 5, so
        // the generator reads its tally without this change's +5 and survives from 124 up to
        // 128. The shaft it turns takes its own +5 in the propagation and breaks first, on
        // the tally its recursion reads (`propagateNewSource` checks `currentTE`).
        let generator = |rpm: f32| Part {
            generated: rpm,
            ..motor(Dir::East, 16.0)
        };
        let pos = [0, 0, 0];
        let mut k = Kinetics::new();
        k.set(pos, generator(16.0));
        k.set([1, 0, 0], Part::shaft(Axis::X));
        solve(&mut k);
        let mut broke = false;
        for t in 0..200 {
            let before = k.flicker_score(pos);
            k.set(pos, generator(if t % 2 == 0 { -16.0 } else { 16.0 }));
            k.advance();
            let e = solve(&mut k);
            if e.iter().any(|e| matches!(e, Event::Break { .. })) {
                assert!(e.contains(&Event::Break { pos: [1, 0, 0] }), "{e:?}");
                assert!(before <= 128, "the generator read {before}");
                broke = true;
                break;
            }
            assert_eq!(
                k.flicker_score(pos),
                before + 4,
                "onSpeedChanged adds 5 once, the turn takes 1"
            );
        }
        assert!(broke, "the reversing generator breaks");
    }

    #[test]
    fn the_flicker_tally_decays_at_the_entitys_turn() {
        let pos = [0, 0, 0];
        let mut k = Kinetics::new();
        k.set(pos, Part::shaft(Axis::X));
        k.advance();
        solve(&mut k);
        let id = k.at[&pos];
        k.advance();
        k.add_flicker(id, 5);
        assert_eq!(k.flicker_score(pos), 5, "before its turn");
        solve(&mut k);
        assert_eq!(k.flicker_score(pos), 4, "its turn took one");
        k.add_flicker(id, 5);
        assert_eq!(k.flicker_score(pos), 9, "after its turn");
        k.advance();
        assert_eq!(k.flicker_score(pos), 9, "read in the walk before its turn");
        solve(&mut k);
        assert_eq!(k.flicker_score(pos), 8);
    }

    #[test]
    fn a_skipped_turn_keeps_the_flicker_tally() {
        let pos = [0, 0, 0];
        let mut k = Kinetics::new();
        k.set(pos, Part::shaft(Axis::X));
        k.advance();
        solve(&mut k);
        let id = k.at[&pos];
        k.add_flicker(id, 5);
        k.advance();
        k.level_walks();
        k.skip_registered_base(pos);
        solve(&mut k);
        assert_eq!(k.flicker_score(pos), 5);
        k.advance();
        solve(&mut k);
        assert_eq!(k.flicker_score(pos), 4);
    }

    #[test]
    fn a_generator_update_before_its_first_tick_attaches_once() {
        // applyNewSpeed calls attachKinetics, which clears `updateSpeed`: the first tick does
        // not attach again and the entity saves `NeedsSpeedUpdate` as false.
        let pos = [0, 0, 0];
        let mut k = Kinetics::new();
        k.set(pos, motor(Dir::East, 16.0));
        assert!(k.saved_state(pos).unwrap().needs_speed_update);
        k.set(pos, motor(Dir::East, 32.0));
        assert_eq!(k.theoretical(pos), Some((32.0, false)));
        assert!(!k.saved_state(pos).unwrap().needs_speed_update);
    }

    #[test]
    fn overpowering_an_overstressed_member_reads_its_speed_before_it_leaves_the_network() {
        // propagateNewSource reads `prevSpeed = getSpeed()` before setSource. An overstressed
        // member shows 0, so leaving its network (updateFromNetwork adds 5 as it shows its
        // speed again) and then taking the faster generator's speed adds 5 once more.
        let (source, member, faster) = ([0, 0, 0], [1, 0, 0], [2, 0, 0]);
        let mut k = Kinetics::new();
        k.set(source, motor(Dir::East, 16.0));
        k.set(
            member,
            Part {
                impact: 80.0,
                ..Part::shaft(Axis::X)
            },
        );
        solve(&mut k);
        assert_eq!(k.theoretical(member), Some((16.0, true)));
        let flicker = k.flicker_score(member);
        k.set(
            faster,
            Part {
                capacity: 16384.0 / 64.0,
                ..motor(Dir::West, -64.0)
            },
        );
        let e = solve(&mut k);
        assert!(!e.iter().any(|e| matches!(e, Event::Break { .. })), "{e:?}");
        assert_eq!(k.theoretical(member), Some((64.0, false)));
        assert_eq!(k.flicker_score(member), flicker + 10);
    }

    #[test]
    fn handle_removed_skips_a_dependent_an_earlier_pass_gave_another_source() {
        // RotationPropagator.handleRemoved reads each neighbour's source in its own iteration.
        // Removing the generator at 0 leaves the shafts at -1 and 1 depending on it; they are
        // also joined by a chain. Clearing the first lets the live network at -2 drive it again,
        // and through the chain the second, which then no longer depends on the generator.
        let saved = |speed: f32, source: Option<[i32; 3]>, net: [i32; 3]| SavedKineticState {
            speed,
            sequence: None,
            source,
            network: Some(SavedNetwork {
                id: network_id(net),
                stress: 0.0,
                capacity: 0.0,
                size: 1,
                added_stress: 0.0,
                added_capacity: 0.0,
            }),
            needs_speed_update: false,
            through: None,
        };
        let mut k = Kinetics::new();
        let generator = Part {
            generated: 16.0,
            capacity: 16384.0 / 256.0,
            ..Part::shaft(Axis::X)
        };
        let parts = [
            (
                [-2, 0, 0],
                Part::shaft(Axis::X),
                saved(32.0, Some([-3, 0, 0]), [-3, 0, 0]),
            ),
            (
                [-1, 0, 0],
                Part::shaft(Axis::X),
                saved(16.0, Some([0, 0, 0]), [0, 0, 0]),
            ),
            ([0, 0, 0], generator, saved(16.0, None, [0, 0, 0])),
            (
                [1, 0, 0],
                Part::shaft(Axis::X),
                saved(16.0, Some([0, 0, 0]), [0, 0, 0]),
            ),
        ];
        for (pos, part, state) in parts {
            k.set(pos, part);
            assert!(k.restore_state(pos, state));
        }
        k.far.insert([-1, 0, 0], vec![[1, 0, 0]]);
        k.far.insert([1, 0, 0], vec![[-1, 0, 0]]);
        k.remove([0, 0, 0]);
        assert_eq!(k.speed([-1, 0, 0]), Some(32.0));
        assert_eq!(k.speed([1, 0, 0]), Some(32.0));
        assert_eq!(k.saved_state([1, 0, 0]).unwrap().source, Some([-1, 0, 0]));
    }

    #[test]
    fn a_state_write_that_keeps_kinetic_information_reports_nothing() {
        // `KineticBlock.onPlace` with `preventSpeedUpdate`, or an `UPDATE_KNOWN_SHAPE` write:
        // no `clearKineticInformation`, no speed sent, no `onSpeedChanged`.
        let mut k = Kinetics::new();
        k.set([-1, 0, 0], motor(Dir::East, 16.0));
        k.set([0, 0, 0], Part::shaft(Axis::X));
        solve(&mut k);
        k.advance();
        solve(&mut k);
        k.change_block_state([0, 0, 0], Part::shaft(Axis::X), true);
        k.advance();
        assert!(solve(&mut k).is_empty());
        assert_eq!(k.speed([0, 0, 0]), Some(16.0));
        assert!(!k.unsolved([0, 0, 0]));
    }

    #[test]
    fn a_gearshift_power_change_detaches_without_owing_an_entity_attach() {
        // GearshiftBlock.neighborChanged: handleRemoved, a scheduled tick and an equivalent
        // state write. `updateSpeed` stays false; only GearshiftBlock.tick attaches again.
        let mut k = Kinetics::new();
        let gearshift = [0, 0, 0];
        k.set([-1, 0, 0], motor(Dir::East, 16.0));
        k.set(gearshift, Part::split_shaft(Axis::X, 1.0));
        k.set([1, 0, 0], Part::shaft(Axis::X));
        solve(&mut k);
        k.advance();
        solve(&mut k);
        assert_eq!(k.speed([1, 0, 0]), Some(16.0));
        k.detach_transmission(gearshift);
        k.change_block_state(gearshift, Part::split_shaft(Axis::X, -1.0), true);
        let saved = k.saved_state(gearshift).unwrap();
        assert!(!saved.needs_speed_update);
        assert_eq!(saved.speed, 16.0, "its own speed and source stay");
        assert_eq!(saved.source, Some([-1, 0, 0]));
        k.advance();
        solve(&mut k);
        assert_eq!(k.speed([1, 0, 0]), Some(0.0), "no entity tick attaches");
        // The scheduled block tick re-attaches with the powered state.
        let mut events = Vec::new();
        k.reattach_transmission(gearshift, &mut events);
        solve(&mut k);
        assert_eq!(k.speed([1, 0, 0]), Some(-16.0));
        // A reload restores the entity with the constructor's updateSpeed, as `read` does.
        let saved = k.saved_state(gearshift).unwrap();
        let mut loaded = Kinetics::new();
        loaded.set(gearshift, Part::split_shaft(Axis::X, -1.0));
        assert!(loaded.restore_state(gearshift, saved));
        assert!(
            loaded.nodes[loaded.at[&gearshift] as usize]
                .state
                .update_speed
        );
    }

    #[test]
    fn removing_an_overpowered_member_updates_capacity_without_reattaching_the_source() {
        let mut k = Kinetics::new();
        k.set([0, 0, 0], motor(Dir::East, 16.0));
        k.set([1, 0, 0], Part::shaft(Axis::X));
        k.set([2, 0, 0], motor(Dir::West, -8.0));
        solve(&mut k);
        k.watch([1, 0, 0], true);
        k.remove([2, 0, 0]);
        let e = solve(&mut k);
        assert!(!e.iter().any(|e| matches!(e, Event::Break { .. })));
        assert_eq!(k.network([1, 0, 0]).unwrap().2, 16.0 * 64.0);
        assert_eq!(k.speed([1, 0, 0]), Some(16.0));
        let mut touched = Vec::new();
        k.take_touched(&mut touched);
        assert_eq!(touched, [[1, 0, 0]]);
    }

    #[test]
    fn changing_one_network_leaves_unrelated_networks_and_events_alone() {
        let mut k = Kinetics::new();
        for z in [0, 10] {
            k.set([0, 0, z], motor(Dir::East, 16.0));
            k.set(
                [1, 0, z],
                Part {
                    impact: 8.0,
                    ..Part::shaft(Axis::X)
                },
            );
        }
        solve(&mut k);
        let untouched = k.network([1, 0, 10]);
        k.watch([1, 0, 10], true);
        k.set([0, 0, 0], motor(Dir::East, 32.0));
        let e = solve(&mut k);
        assert_eq!(k.network([1, 0, 10]), untouched);
        assert!(
            e.iter()
                .all(|e| matches!(e, Event::Speed { pos: [_, _, 0], .. }))
        );
        let mut touched = Vec::new();
        k.take_touched(&mut touched);
        assert!(touched.is_empty());
        assert!(!k.has_dirty());
    }

    #[test]
    fn leaving_an_overstressed_network_resets_only_the_departing_member() {
        let mut k = Kinetics::new();
        k.set([0, 0, 0], motor(Dir::East, 16.0));
        k.set(
            [1, 0, 0],
            Part {
                impact: 128.0,
                ..Part::shaft(Axis::X)
            },
        );
        solve(&mut k);
        assert_eq!(k.theoretical([1, 0, 0]), Some((16.0, true)));
        k.remove([1, 0, 0]);
        let e = solve(&mut k);
        assert_eq!(k.theoretical([0, 0, 0]), Some((16.0, false)));
        assert!(e.iter().any(|e| matches!(
            e,
            Event::Speed {
                pos: [0, 0, 0],
                overstressed: false,
                ..
            }
        )));
        assert_eq!(k.network([0, 0, 0]).unwrap().1, 0.0);
    }

    #[test]
    fn destroyed_generator_finishes_network_updates() {
        let mut k = Kinetics::new();
        let (a, b) = ([5, 7, -3], [5, 8, -3]);
        let motor = |face, rpm| Part {
            capacity: 16384.0,
            ..motor(face, rpm)
        };
        k.set(a, motor(Dir::Up, -32.0));
        solve(&mut k);
        k.set(b, motor(Dir::Down, 16.0));
        solve(&mut k);
        k.set(a, motor(Dir::Up, 32.0));
        k.set(b, motor(Dir::Down, 32.0));
        let saved = k.saved_state(a).unwrap().network.unwrap();
        assert_eq!(saved.capacity, 524288.0);
        assert_eq!(saved.size, 1);
    }

    #[test]
    fn reapplying_generator_retains_network_identity() {
        let mut k = Kinetics::new();
        let p = [5, 7, -3];
        k.set(p, motor(Dir::Up, -32.0));
        solve(&mut k);
        let id = k.at[&p];
        // applyNewSpeed's independent reapply branch does not call setNetwork.
        k.set_network(id, Some(123));
        k.set(p, motor(Dir::Up, 32.0));
        assert_eq!(k.nodes[id as usize].state.net, Some(123));
    }

    #[test]
    fn restored_member_motors_keep_sources_in_either_load_order() {
        let mut original = Kinetics::new();
        let parts = [
            motor(Dir::East, 16.0),
            Part::shaft(Axis::X),
            motor(Dir::West, 16.0),
        ];
        for (x, part) in parts.into_iter().enumerate() {
            original.set([x as i32, 0, 0], part);
        }
        solve(&mut original);
        let saved = (0..3)
            .map(|x| original.saved_state([x, 0, 0]).unwrap())
            .collect::<Vec<_>>();
        for order in [[0, 1, 2], [2, 1, 0]] {
            let mut loaded = Kinetics::new();
            for x in order {
                loaded.set([x as i32, 0, 0], parts[x]);
                assert!(loaded.restore_state([x as i32, 0, 0], saved[x]));
                // A different column may not arrive until a later tick.
                let events = solve(&mut loaded);
                assert!(
                    !events.iter().any(|e| matches!(e, Event::Break { .. })),
                    "{events:?}"
                );
            }
            let events = solve(&mut loaded);
            assert!(
                !events.iter().any(|e| matches!(e, Event::Break { .. })),
                "{events:?}"
            );
            for x in 0..3 {
                assert_eq!(loaded.speed([x, 0, 0]), Some(16.0));
                let restored = loaded.saved_state([x, 0, 0]).unwrap();
                assert_eq!(restored.source, saved[x as usize].source);
                assert_eq!(restored.network, saved[x as usize].network);
            }
        }
    }

    #[test]
    fn partial_network_restore_preserves_unloaded_contributions() {
        let mut original = Kinetics::new();
        original.set([-17, 3, 18], motor(Dir::East, 32.0));
        original.set(
            [-16, 3, 18],
            Part {
                impact: 8.0,
                ..Part::shaft(Axis::X)
            },
        );
        solve(&mut original);
        let saved = original.saved_state([-16, 3, 18]).unwrap();
        assert_eq!(saved.network.unwrap().id, network_id([-17, 3, 18]));
        let mut loaded = Kinetics::new();
        loaded.set(
            [-16, 3, 18],
            Part {
                impact: 8.0,
                ..Part::shaft(Axis::X)
            },
        );
        loaded.restore_state([-16, 3, 18], saved);
        solve(&mut loaded);
        assert_eq!(
            loaded.saved_state([-16, 3, 18]).unwrap().network,
            saved.network
        );
        loaded.set([-17, 3, 18], motor(Dir::East, 32.0));
        loaded.restore_state([-17, 3, 18], original.saved_state([-17, 3, 18]).unwrap());
        solve(&mut loaded);
        assert_eq!(
            loaded.saved_state([-16, 3, 18]).unwrap().network,
            saved.network
        );
    }

    /// A creative motor set to `rpm`, turning the shaft on `face` (CreativeMotorBlockEntity).
    fn motor(face: Dir, rpm: f32) -> Part {
        Part {
            generated: convert_to_direction(rpm, face),
            capacity: 16384.0 / 256.0,
            ..Part::half(face)
        }
    }

    fn solve(k: &mut Kinetics) -> Vec<Event> {
        let mut e = Vec::new();
        k.solve(&mut e);
        e
    }

    #[test]
    fn scrolling_motor_overspeed_breaks_conveying_cog() {
        let mut k = Kinetics::new();
        k.set([0, 6, -1], Part::cog(Axis::Y, false));
        solve(&mut k);
        k.set([1, 6, -2], Part::cog(Axis::Y, true));
        solve(&mut k);
        k.set([1, 7, -2], motor(Dir::Down, 16.0));
        solve(&mut k);
        k.set([1, 7, -2], motor(Dir::Down, 183.0));
        let events = solve(&mut k);
        let breaks: Vec<_> = events
            .iter()
            .filter(|e| matches!(e, Event::Break { .. }))
            .collect();
        assert_eq!(breaks, [&Event::Break { pos: [1, 6, -2] }]);
    }

    #[test]
    fn a_motor_drives_a_line_of_shafts() {
        let mut k = Kinetics::new();
        k.set([0, 0, 0], motor(Dir::East, 32.0));
        for x in 1..=5 {
            k.set([x, 0, 0], Part::shaft(Axis::X));
        }
        solve(&mut k);
        for x in 1..=5 {
            assert_eq!(k.speed([x, 0, 0]), Some(32.0));
        }
        // A steady network does nothing.
        let mut e = Vec::new();
        assert_eq!(k.solve(&mut e), SolveStats::default());
        assert!(e.is_empty());
        // Removing a shaft stops what is past it.
        k.remove([3, 0, 0]);
        solve(&mut k);
        assert_eq!(k.speed([2, 0, 0]), Some(32.0));
        assert_eq!(k.speed([4, 0, 0]), Some(0.0));
    }

    #[test]
    fn new_parts_are_reported_even_when_still_and_removals_are_kept() {
        let mut k = Kinetics::new();
        k.set([0, 0, 0], Part::shaft(Axis::X));
        let e = solve(&mut k);
        assert_eq!(
            e,
            [Event::Speed {
                pos: [0, 0, 0],
                speed: 0.0,
                overstressed: false,
                theoretical: 0.0
            }]
        );
        assert!(solve(&mut k).is_empty());
        k.remove([0, 0, 0]);
        assert_eq!(k.take_removed(), [[0, 0, 0]]);
        assert!(k.take_removed().is_empty());
        assert_eq!(k.parts().count(), 0);
    }

    #[test]
    fn a_part_is_unsolved_only_until_the_solve_after_it_is_placed_or_cleared() {
        let mut k = Kinetics::new();
        let (motor_pos, shaft) = ([0, 0, 0], [1, 0, 0]);
        k.set(motor_pos, motor(Dir::East, 16.0));
        k.set(shaft, Part::shaft(Axis::X));
        // Placed: no speed until the solve attaches and reports them.
        assert!(k.unsolved(motor_pos) && k.unsolved(shaft));
        solve(&mut k);
        assert!(!k.unsolved(motor_pos) && !k.unsolved(shaft));
        // The speed a generator's new setting gives is the part's at once.
        k.set(motor_pos, motor(Dir::East, -16.0));
        assert_eq!(k.speed(shaft), Some(-16.0));
        assert!(!k.unsolved(motor_pos) && !k.unsolved(shaft));
        // So is the one a removal leaves.
        k.remove(motor_pos);
        assert_eq!(k.speed(shaft), Some(0.0));
        assert!(!k.unsolved(shaft));
        // A state write that is not kinetically equivalent clears it: none until its next tick
        // attaches it again.
        k.change_block_state(shaft, Part::shaft(Axis::X), false);
        assert_eq!(k.speed(shaft), Some(0.0));
        assert!(k.unsolved(shaft));
        k.advance();
        solve(&mut k);
        assert!(!k.unsolved(shaft));
        assert!(!k.unsolved([9, 9, 9]), "no part there");
    }

    #[test]
    fn shafts_on_another_axis_do_not_connect() {
        let mut k = Kinetics::new();
        k.set([0, 0, 0], motor(Dir::East, 16.0));
        k.set([1, 0, 0], Part::shaft(Axis::Z));
        solve(&mut k);
        assert_eq!(k.speed([1, 0, 0]), Some(0.0));
    }

    #[test]
    fn cogs_reverse_and_large_cogs_change_speed() {
        let mut k = Kinetics::new();
        k.set([0, 0, -1], motor(Dir::South, 16.0));
        k.set([0, 0, 0], Part::cog(Axis::Z, false));
        k.set([1, 0, 0], Part::cog(Axis::Z, false));
        // A large cog diagonal to the second small one: small -> large is -0.5.
        k.set([2, 1, 0], Part::cog(Axis::Z, true));
        solve(&mut k);
        assert_eq!(k.speed([0, 0, 0]), Some(16.0));
        assert_eq!(k.speed([1, 0, 0]), Some(-16.0));
        assert_eq!(k.speed([2, 1, 0]), Some(8.0));
    }

    #[test]
    fn large_cogs_on_crossed_axes_mesh() {
        let mut k = Kinetics::new();
        k.set([0, -1, 0], motor(Dir::Up, 10.0));
        k.set([0, 0, 0], Part::cog(Axis::Y, true));
        k.set([1, 1, 0], Part::cog(Axis::X, true));
        solve(&mut k);
        // diff (1, 1, 0): along Y (from) +1, along X (to) +1: same sign, ratio 1.
        assert_eq!(k.speed([1, 1, 0]), Some(10.0));
    }

    #[test]
    fn a_gearbox_turns_the_corner() {
        let mut k = Kinetics::new();
        k.set([-1, 0, 0], motor(Dir::East, 20.0));
        k.set([0, 0, 0], Part::gearbox(Axis::Y));
        k.set([1, 0, 0], Part::shaft(Axis::X));
        k.set([0, 0, 1], Part::shaft(Axis::Z));
        k.set([0, 0, -1], Part::shaft(Axis::Z));
        solve(&mut k);
        // RotationPropagator.getAxisModifier with the source on the west face: east (same axis,
        // other side) -1, south (positive, unlike the west source) 1, north (negative like it) -1.
        assert_eq!(k.speed([1, 0, 0]), Some(-20.0));
        assert_eq!(k.speed([0, 0, 1]), Some(20.0));
        assert_eq!(k.speed([0, 0, -1]), Some(-20.0));
    }

    #[test]
    fn angular_speed_is_create_s() {
        assert_eq!(convert_to_angular(32.0), 9.6);
        assert_eq!(convert_to_direction(16.0, Dir::West), -16.0);
    }

    #[test]
    fn opposing_motors_break_the_newest() {
        // A motor placed on a network turning the other way attaches before it starts
        // (`attachKinetics` runs before `initialize`), so it turns with the network and adds
        // its capacity: Create keeps both (create-fuzz `cases/opposing-motors.json`: both at 16,
        // the network's capacity both motors' at 16 rpm).
        let mut k = Kinetics::new();
        k.set([0, 0, 0], motor(Dir::East, 16.0));
        k.set([1, 0, 0], Part::shaft(Axis::X));
        k.set([2, 0, 0], motor(Dir::West, 16.0));
        let e = solve(&mut k);
        assert!(!e.iter().any(|x| matches!(x, Event::Break { .. })), "{e:?}");
        assert_eq!(k.speed([2, 0, 0]), Some(16.0));
        assert_eq!(
            k.network([1, 0, 0]).map(|n| n.2),
            Some(2.0 * 16.0 * (16384.0 / 256.0))
        );
        // Two running the other way apart, joined by a shaft placed between them: the shaft
        // breaks and both motors go on.
        let mut k = Kinetics::new();
        k.set([0, 0, 0], motor(Dir::East, 16.0));
        k.set([1, 0, 0], Part::shaft(Axis::X));
        k.set([3, 0, 0], motor(Dir::West, 16.0));
        solve(&mut k);
        k.set([2, 0, 0], Part::shaft(Axis::X));
        let e = solve(&mut k);
        assert!(e.contains(&Event::Break { pos: [2, 0, 0] }), "{e:?}");
        assert_eq!(k.speed([1, 0, 0]), Some(16.0));
        assert_eq!(k.speed([3, 0, 0]), Some(-16.0));
    }

    #[test]
    fn the_faster_motor_drives_and_too_fast_breaks() {
        let mut k = Kinetics::new();
        k.set([0, 0, 0], motor(Dir::East, 16.0));
        k.set([1, 0, 0], Part::shaft(Axis::X));
        // Facing west, -64 is +64 along X: the same way as the first, and faster.
        k.set([2, 0, 0], motor(Dir::West, -64.0));
        solve(&mut k);
        assert_eq!(k.speed([1, 0, 0]), Some(64.0));
        // Two large-to-small steps from 128 RPM: 256 is allowed, 512 is not.
        let mut k = Kinetics::new();
        k.set([0, 0, -1], motor(Dir::South, 128.0));
        k.set([0, 0, 0], Part::cog(Axis::Z, true));
        k.set([1, 1, 0], Part::cog(Axis::Z, false));
        let e = solve(&mut k);
        assert!(e.is_empty() || !e.iter().any(|x| matches!(x, Event::Break { .. })));
        assert_eq!(k.speed([1, 1, 0]), Some(-256.0));
        // A large cog on the small one's shaft turns at -256 and doubles again: 512 is too fast.
        k.set([1, 1, 1], Part::cog(Axis::Z, true));
        k.set([2, 2, 1], Part::cog(Axis::Z, false));
        let e = solve(&mut k);
        // RotationPropagator: "if (tooFast || speedChangedTooOften) { world.destroyBlock(pos, true); return; }"
        // The conveying large cog is currentTE, even though the small cog was placed later.
        assert!(e.contains(&Event::Break { pos: [1, 1, 1] }), "{e:?}");
        assert_eq!(k.speed([2, 2, 1]), Some(0.0));
    }

    #[test]
    fn loaded_shaft_enrolls_before_valve_expiry() {
        // Issue #50, Java tick 14: both handle and shaft cache zero capacity.
        let shaft = [0, 7, 0];
        let handle = [0, 8, 0];
        let valve = Part {
            generated: -32.0,
            capacity: 8.0,
            ..Part::half(Dir::Down)
        };
        let mut k = Kinetics::new();
        k.set(shaft, Part::shaft(Axis::Y));
        k.set(handle, valve);
        solve(&mut k);
        let saved = [shaft, handle].map(|p| k.saved_state(p).unwrap());
        for p in [shaft, handle] {
            k.unload(p);
        }
        for ((p, part), saved) in [shaft, handle]
            .into_iter()
            .zip([Part::shaft(Axis::Y), valve])
            .zip(saved)
        {
            k.set(p, part);
            assert!(k.restore_state(p, saved));
        }
        k.tick_base_through(handle);
        k.set(
            handle,
            Part {
                generated: 0.0,
                ..valve
            },
        );
        solve(&mut k);
        assert_eq!(k.network(shaft).unwrap().2, 0.0);
        assert_eq!(k.network(handle).unwrap().2, 0.0);
    }

    #[test]
    fn loaded_motor_initializes_before_press_enrollment() {
        // Issue #38: Java completed tick 23 caches stress=0, size=1 on
        // the motor, although addSilently later makes the actual size two.
        let positions = [[-1, 8, 0], [0, 8, 0]];
        let parts = [
            Part {
                initialization: GeneratorInitialization::EveryLoad,
                capacity: 16384.0,
                ..motor(Dir::East, 32.0)
            },
            Part {
                impact: 8.0,
                ..Part::shaft(Axis::X)
            },
        ];
        let mut k = Kinetics::new();
        for (pos, part) in positions.into_iter().zip(parts) {
            k.set(pos, part);
            solve(&mut k);
        }
        let saved = positions.map(|pos| k.saved_state(pos).unwrap());
        for pos in positions {
            k.unload(pos);
        }
        for ((pos, part), saved) in positions.into_iter().zip(parts).zip(saved) {
            k.set(pos, part);
            assert!(k.restore_state(pos, saved));
        }
        solve(&mut k);
        let motor = k.saved_state(positions[0]).unwrap().network.unwrap();
        assert_eq!(
            (motor.stress, motor.size, motor.capacity),
            (0.0, 1, 524288.0)
        );
        assert_eq!(k.networks.figures(Some(motor.id)).2, 2);
    }

    #[test]
    fn unloaded_generation_survives_until_independent_network_pruning() {
        // Issue #34: Java crank 32 rpm, capacity 256, getSize 1 -> 2.
        let pos = [0, 8, 0];
        let part = Part {
            initialization: GeneratorInitialization::Placement,
            capacity: 8.0,
            ..motor(Dir::Up, 32.0)
        };
        let mut k = Kinetics::new();
        k.set(pos, part);
        solve(&mut k);
        let saved = k.saved_state(pos).unwrap();
        let net = saved.network.unwrap().id;
        assert_eq!(k.networks.figures(Some(net)), (0.0, 256.0, 1));
        k.unload(pos);
        assert_eq!(k.networks.figures(Some(net)).2, 1);
        k.set(pos, part);
        k.restore_state(pos, saved);
        solve(&mut k);
        assert_eq!(k.networks.figures(Some(net)), (0.0, 256.0, 2));
        assert_eq!(
            k.networks
                .get_or_create_network_for(Some(net))
                .unloaded_count(),
            0
        );
        let network = k.networks.get_or_create_network_for(Some(net));
        // calculateCapacity removes sources only, leaving both member identities.
        network.update_capacity(&k.nodes);
        assert_eq!(k.networks.figures(Some(net)).2, 2);
        k.networks
            .get_or_create_network_for(Some(net))
            .update_stress(&k.nodes);
        assert_eq!(k.networks.figures(Some(net)).2, 1);
    }

    #[test]
    fn driven_crank_calculation_is_saved_across_reload() {
        // Seed 113: Observations.kinetic calls calculateAddedStressCapacity
        // on the dormant, externally driven hand crank before Persistence.reload.
        // Java then saves AddedCapacity=8, although this entity is not a source.
        let pos = [-5, 8, 2];
        let crank = Part {
            capacity: 8.0,
            ..Part::half(Dir::Up)
        };
        let mut k = Kinetics::new();
        k.set(pos, crank);
        solve(&mut k);
        k.set(
            [-5, 9, 2],
            Part {
                capacity: 16384.0,
                ..motor(Dir::Down, 32.0)
            },
        );
        solve(&mut k);
        assert_eq!(
            k.saved_state(pos).unwrap().network.unwrap().added_capacity,
            0.0
        );
        assert_eq!(k.calculate_added_stress_capacity(pos), Some(8.0));
        let saved = k.saved_state(pos).unwrap();
        assert_eq!(saved.network.unwrap().added_capacity, 8.0);
        let mut loaded = Kinetics::new();
        loaded.set(pos, crank);
        assert!(loaded.restore_state(pos, saved));
        assert_eq!(
            loaded
                .saved_state(pos)
                .unwrap()
                .network
                .unwrap()
                .added_capacity,
            8.0
        );
    }

    #[test]
    fn consumer_stress_calculation_updates_its_saved_cache() {
        let pos = [0, 0, 0];
        let mut k = Kinetics::new();
        k.set(
            pos,
            Part {
                impact: 8.0,
                ..Part::shaft(Axis::X)
            },
        );
        let id = k.at[&pos];
        assert_eq!(k.nodes[id as usize].state.last_stress, 0.0);
        assert_eq!(k.calculate_stress_applied(pos), Some(8.0));
        assert_eq!(k.nodes[id as usize].state.last_stress, 8.0);
        assert!(k.calculate_stress_applied([1, 0, 0]).is_none());
    }

    #[test]
    fn saved_network_size_is_the_last_entity_sync() {
        // Create issue #33, saved-size.min.json: the first shaft saves size 2,
        // capacity 524288, even after the third member joins. KineticNetwork
        // only syncs all members when stress or capacity changes.
        let mut k = Kinetics::new();
        let pos = [0, 8, -3];
        k.set(pos, Part::shaft(Axis::X));
        solve(&mut k);
        k.set(
            [1, 8, -3],
            Part {
                capacity: 16384.0,
                ..motor(Dir::West, 32.0)
            },
        );
        solve(&mut k);
        k.set([-1, 8, -3], Part::shaft(Axis::X));
        solve(&mut k);
        let saved = k.saved_state(pos).unwrap().network.unwrap();
        assert_eq!(k.network_membership(pos).unwrap().1, 3);
        assert_eq!(saved.size, 2);
        assert_eq!(saved.capacity, 524288.0);
        assert_eq!(saved.stress, 0.0);
        assert_eq!(saved.added_capacity, 0.0);
        assert_eq!(saved.added_stress, 0.0);
    }

    #[test]
    fn a_row_put_down_over_some_ticks_may_save_short_sizes_but_has_right_figures() {
        // A part that joins without adding stress is told the size, and nobody else is
        // (`KineticNetwork.add`, `updateNetwork`). Put down in one tick, all are told.
        for (split, rising) in (0..243).flat_map(|n| [(n, true), (n, false)]) {
            for press in [None, Some(4)] {
                let ticks: [i32; 5] = std::array::from_fn(|i| split / 3i32.pow(i as u32) % 3);
                let mut k = Kinetics::new();
                for t in 0..3 {
                    let mut now: Vec<usize> = (0..5).filter(|&i| ticks[i] == t).collect();
                    if !rising {
                        now.reverse();
                    }
                    for i in now {
                        let mut part = match i {
                            0 => motor(Dir::East, 16.0),
                            _ => Part::shaft(Axis::X),
                        };
                        if i == 2 {
                            part.speed_changed = SpeedChanged::StressGauge;
                        }
                        part.impact = if press == Some(i) { 8.0 } else { 0.0 };
                        k.set([i as i32, 8, 0], part);
                    }
                    solve(&mut k);
                }
                solve(&mut k);
                let saved: [SavedNetwork; 5] = std::array::from_fn(|i| {
                    let saved = k.saved_state([i as i32, 8, 0]).unwrap();
                    saved.network.unwrap()
                });
                let stress = if press.is_some() { 128.0 } else { 0.0 };
                let case = (ticks, rising, press);
                assert!(
                    saved
                        .iter()
                        .all(|n| (n.stress, n.capacity) == (stress, 1024.0)),
                    "{case:?}: {saved:?}"
                );
                let with_motor = ticks.iter().take_while(|&&t| t <= ticks[0]).count();
                let told = |i: usize| match press {
                    Some(_) => 5,
                    None if i < with_motor => with_motor as u32,
                    None => i as u32 + 1,
                };
                // One that joins in its own first turn is told again here as that turn ends.
                let sizes = saved.map(|n| n.size);
                let least: [u32; 5] = std::array::from_fn(told);
                let within = (0..5).all(|i| (least[i]..=5).contains(&sizes[i]));
                assert!(within, "{case:?}: {sizes:?}, Create's {least:?}");
                assert_eq!(k.network_membership([1, 8, 0]).unwrap().1, 5, "{case:?}");
            }
        }
    }

    #[test]
    fn an_unloaded_member_counts_as_stale() {
        let mut k = Kinetics::new();
        k.set([0, 0, 0], motor(Dir::East, 16.0));
        k.set([1, 0, 0], Part::shaft(Axis::X));
        k.set([2, 0, 0], Part::shaft(Axis::X));
        solve(&mut k);
        assert_eq!(k.network_membership([0, 0, 0]).unwrap().1, 3);
        assert_eq!(k.network_stale_members([0, 0, 0]), Some(0));
        k.unload([2, 0, 0]);
        assert_eq!(k.network_membership([0, 0, 0]).unwrap().1, 3);
        assert_eq!(k.network_stale_members([0, 0, 0]), Some(1));
        assert_eq!(k.network_stale_members([2, 0, 0]), None);
    }

    #[test]
    fn saved_contributions_are_calculation_caches() {
        // KineticBlockEntity.clearKineticInformation zeroes the contribution
        // caches. Changing block state does not calculate them again: the
        // existing network member causes KineticNetwork.add to return early.
        let mut k = Kinetics::new();
        let pos = [1, 8, -3];
        k.set(
            pos,
            Part {
                capacity: 16384.0,
                ..motor(Dir::Up, -32.0)
            },
        );
        solve(&mut k);
        k.change_block_state(
            pos,
            Part {
                capacity: 16384.0,
                ..motor(Dir::West, -32.0)
            },
            false,
        );
        solve(&mut k);
        let id = k.at[&pos];
        // Rejoin the retained network just as setNetwork does, without a new
        // stress calculation. Java write saves the cleared cache, not config.
        k.set_network(id, Some(network_id(pos)));
        assert_eq!(
            k.saved_state(pos).unwrap().network.unwrap().added_capacity,
            0.0
        );
    }

    #[test]
    fn changed_motor_reuses_membership_without_syncing_unchanged_capacity() {
        // Java issue #15: up/-32 -> west, then scroll to 32. The retained
        // entity's network still contains it after clearKineticInformation.
        let mut k = Kinetics::new();
        let pos = [1, 8, -3];
        let motor = |face, rpm| Part {
            capacity: 16384.0,
            ..motor(face, rpm)
        };
        k.set(pos, motor(Dir::Up, -32.0));
        solve(&mut k);
        let id = k.at[&pos];
        let net = k.nodes[id as usize].state.net;
        assert_eq!(k.nodes[id as usize].state.capacity, 524288.0);
        k.change_block_state(pos, motor(Dir::West, -32.0), false);
        solve(&mut k);
        // KineticNetwork.calculateStress checks entity identity, not network id.
        k.networks.mark_dirty(net, &mut k.nodes);
        solve(&mut k);
        assert_eq!(k.networks.figures(net).2, 1);
        k.set(pos, motor(Dir::West, 32.0));
        solve(&mut k);
        assert_eq!(k.speed(pos), Some(-32.0));
        assert_eq!(k.nodes[id as usize].state.capacity, 0.0);
        assert_eq!(k.networks.figures(net), (0.0, 524288.0, 1));
        // A real total change subsequently syncs the retained member.
        k.set(pos, motor(Dir::West, 64.0));
        solve(&mut k);
        assert_eq!(k.nodes[id as usize].state.capacity, 1048576.0);
    }

    #[test]
    fn detached_member_speed_change_does_not_enroll_it_again() {
        // switchToBlockState removes membership before detachKinetics. The entity
        // still has its old network id during the removal callbacks.
        let mut k = Kinetics::new();
        k.set([0, 8, 0], motor(Dir::East, 32.0));
        k.set([1, 8, 0], Part::shaft(Axis::X));
        k.set([2, 8, 0], Part::shaft(Axis::X));
        solve(&mut k);
        let id = k.at[&[2, 8, 0]];
        let net = k.nodes[id as usize].state.net;
        k.networks.remove(net, id, &mut k.nodes);
        k.change_speed_from(id, 32.0, 0.0);
        assert_eq!(k.networks.figures(net).2, 2);
    }

    #[test]
    fn a_loop_that_disagrees_breaks_only_once_it_turns() {
        // Two small and two large cogs, each small on a large one's shaft and meshing with the
        // other large one: round the loop the speed doubles twice. In Create nothing breaks
        // while nothing turns (`propagateNewSource` skips a pair conveying no speed).
        let mut k = Kinetics::new();
        k.set([0, 7, 0], Part::cog(Axis::Y, false));
        k.set([0, 6, 0], Part::cog(Axis::Y, true));
        k.set([-1, 7, 1], Part::cog(Axis::Y, true));
        k.set([-1, 6, 1], Part::cog(Axis::Y, false));
        let e = solve(&mut k);
        assert!(!e.iter().any(|x| matches!(x, Event::Break { .. })), "{e:?}");
        // A motor under it: now the loop turns, and a part on it breaks.
        k.set([0, 5, 0], motor(Dir::Up, 16.0));
        let e = solve(&mut k);
        assert!(e.iter().any(|x| matches!(x, Event::Break { .. })), "{e:?}");
    }

    #[test]
    fn too_fast_breaks_the_part_that_conveys_it() {
        // A small cog, a large cog meshing with it, then a motor on the large cog: the small one
        // would turn at 366. Create's propagation runs from the motor and breaks the large cog,
        // which conveys the speed (`propagateNewSource` destroys its current block).
        let mut k = Kinetics::new();
        k.set([0, 6, -1], Part::cog(Axis::Y, false));
        solve(&mut k);
        k.set([1, 6, -2], Part::cog(Axis::Y, true));
        solve(&mut k);
        k.set([1, 7, -2], motor(Dir::Down, 183.0));
        let e = solve(&mut k);
        let broken: Vec<_> = e
            .iter()
            .filter(|x| matches!(x, Event::Break { .. }))
            .collect();
        assert_eq!(broken, [&Event::Break { pos: [1, 6, -2] }]);
        // Placed onto a large cog that already turns, the small cog breaks itself.
        let mut k = Kinetics::new();
        k.set([1, 7, -2], motor(Dir::Down, 183.0));
        k.set([1, 6, -2], Part::cog(Axis::Y, true));
        solve(&mut k);
        k.set([0, 6, -1], Part::cog(Axis::Y, false));
        let e = solve(&mut k);
        let broken: Vec<_> = e
            .iter()
            .filter(|x| matches!(x, Event::Break { .. }))
            .collect();
        assert_eq!(broken, [&Event::Break { pos: [0, 6, -1] }]);
    }

    #[test]
    fn a_break_in_a_loop_can_break_the_part_that_reached_it_too() {
        // Three large cogs meshing at right angles, a loop that reverses once. Create's
        // propagation from the motor goes z -> y -> x, where the loop disagrees, and breaks x;
        // z's call still lists x, at its last speed, disagrees with it again and breaks z too;
        // y is left with nothing turning it.
        let mut k = Kinetics::new();
        k.set([1, 8, -1], Part::cog(Axis::Z, true));
        solve(&mut k);
        k.set([1, 7, 0], Part::cog(Axis::Y, true));
        solve(&mut k);
        k.set([2, 8, 0], Part::cog(Axis::X, true));
        solve(&mut k);
        k.set([1, 8, -2], motor(Dir::South, -47.0));
        let e = solve(&mut k);
        let broken: Vec<_> = e
            .iter()
            .filter(|x| matches!(x, Event::Break { .. }))
            .collect();
        assert_eq!(
            broken,
            [
                &Event::Break { pos: [2, 8, 0] },
                &Event::Break { pos: [1, 8, -1] }
            ]
        );
        assert_eq!(k.speed([1, 7, 0]), Some(0.0));
    }

    #[test]
    fn a_new_motor_against_a_network_sped_up_the_other_way_breaks() {
        // A motor sped up to 256 (its scroll acts at once) while a second is placed facing it:
        // the new one attaches at -256 and, starting its own way (16 > -256), meets a network
        // no slower the other way and breaks (`applyNewSpeed` with a source). The first runs on.
        let mut k = Kinetics::new();
        k.set([0, 0, 0], motor(Dir::North, 16.0));
        solve(&mut k);
        k.set([0, 0, -1], motor(Dir::South, 16.0));
        k.set([0, 0, 0], motor(Dir::North, 256.0));
        let e = solve(&mut k);
        let broken: Vec<_> = e
            .iter()
            .filter(|x| matches!(x, Event::Break { .. }))
            .collect();
        assert_eq!(broken, [&Event::Break { pos: [0, 0, -1] }]);
        assert_eq!(k.speed([0, 0, 0]), Some(-256.0));
    }

    #[test]
    fn newly_initialized_motors_use_the_signed_speed_rule() {
        // Fresh entities initialized in opposite orders exercise the signed motor rule.
        for flip in [false, true] {
            let mut k = Kinetics::new();
            let parts = [
                ([0, 0, 0], motor(Dir::East, 16.0)),
                ([1, 0, 0], Part::shaft(Axis::X)),
                ([2, 0, 0], motor(Dir::West, 16.0)),
            ];
            let order: Vec<_> = if flip {
                parts.iter().rev().collect()
            } else {
                parts.iter().collect()
            };
            for (p, part) in order {
                k.set(*p, *part);
            }
            let e = solve(&mut k);
            // CreativeMotorBlockEntity.initialize: "if (!hasSource() || getGeneratedSpeed() > getTheoreticalSpeed())"
            // compares signed speeds. No saved sources are supplied by this test's set calls.
            assert_eq!(e.contains(&Event::Break { pos: [0, 0, 0] }), flip, "{e:?}");
            assert_eq!(k.speed([1, 0, 0]), Some(if flip { -16.0 } else { 16.0 }));
        }
    }

    #[test]
    fn a_loop_of_four_cogs_agrees() {
        // Four small cogs in a square each reverse the next: the loop agrees, nothing breaks.
        let mut k = Kinetics::new();
        k.set([0, 0, -1], motor(Dir::South, 8.0));
        for p in [[0, 0, 0], [1, 0, 0], [1, 1, 0], [0, 1, 0]] {
            k.set(p, Part::cog(Axis::Z, false));
        }
        let e = solve(&mut k);
        assert!(!e.iter().any(|x| matches!(x, Event::Break { .. })), "{e:?}");
        assert_eq!(k.speed([1, 1, 0]), Some(8.0));
    }

    #[test]
    fn overstress_stops_the_network() {
        let mut k = Kinetics::new();
        k.set([0, 0, 0], motor(Dir::East, 16.0)); // capacity 64 SU/RPM * 16 = 1024 SU
        let heavy = Part {
            impact: 32.0,
            ..Part::shaft(Axis::X)
        };
        k.set([1, 0, 0], heavy); // 32 * 16 = 512 SU
        solve(&mut k);
        assert_eq!(k.speed([1, 0, 0]), Some(16.0));
        k.set([2, 0, 0], heavy);
        k.set([3, 0, 0], heavy); // 1536 SU > 1024 SU
        let e = solve(&mut k);
        assert_eq!(k.speed([1, 0, 0]), Some(0.0));
        assert!(e.iter().any(|x| matches!(
            x,
            Event::Speed {
                overstressed: true,
                ..
            }
        )));
    }

    #[test]
    fn split_shaft_is_one_network_entity() {
        // Create Java, issue #12's seed 4675: motor + unpowered clutch,
        // 32 rpm, network size 2 at both positions (not 3 shaft ports).
        // Exercise either input face and GearshiftBlockEntity's -1 modifier too.
        for input in [Dir::Up, Dir::Down] {
            for modifier in [1.0, -1.0] {
                let mut k = Kinetics::new();
                let pos = [-5, 8, 2];
                let motor_pos = add(pos, input.offset());
                k.set(pos, Part::split_shaft(Axis::Y, modifier));
                solve(&mut k);
                k.set(motor_pos, motor(input.opposite(), 32.0));
                solve(&mut k);
                let expected = Some((network_id(motor_pos), 2));
                assert_eq!(k.network_membership(motor_pos), expected);
                assert_eq!(k.network_membership(pos), expected);
                assert_eq!(k.saved_state(pos).unwrap().network.unwrap().size, 2);
                let mut restored = Kinetics::new();
                restored.set(pos, Part::split_shaft(Axis::Y, modifier));
                restored.set(motor_pos, motor(input.opposite(), 32.0));
                assert!(restored.restore_state(pos, k.saved_state(pos).unwrap()));
                assert!(restored.restore_state(motor_pos, k.saved_state(motor_pos).unwrap()));
                solve(&mut restored);
                assert_eq!(restored.network_membership(pos), expected);
                assert_eq!(restored.network_membership(motor_pos), expected);
                k.remove(pos);
                solve(&mut k);
                assert_eq!(
                    k.network_membership(motor_pos),
                    Some((network_id(motor_pos), 1))
                );
            }
        }
    }

    #[test]
    fn split_shafts_cut_or_reverse() {
        let mut k = Kinetics::new();
        k.set([-1, 0, 0], motor(Dir::East, 12.0));
        k.set([0, 0, 0], Part::split_shaft(Axis::X, -1.0));
        k.set([1, 0, 0], Part::shaft(Axis::X));
        solve(&mut k);
        assert_eq!(
            k.speed([1, 0, 0]),
            Some(-12.0),
            "a powered gearshift reverses"
        );
        k.set([0, 0, 0], Part::split_shaft(Axis::X, 0.0));
        solve(&mut k);
        assert_eq!(k.speed([1, 0, 0]), Some(0.0), "a powered clutch cuts");
        assert_eq!(k.speed([0, 0, 0]), Some(12.0));
    }

    #[test]
    fn a_clutch_on_a_fast_clock_breaks_what_it_drives() {
        // A clutch toggled every tick: the shaft it drives starts and stops each tick, 5 more
        // each time and one less each tick, until speed reaching it past 128 breaks it.
        let clutch = |k: &mut Kinetics, on: bool| {
            k.set(
                [0, 0, 0],
                Part::split_shaft(Axis::X, if on { 0.0 } else { 1.0 }),
            );
        };
        let mut k = Kinetics::new();
        k.set([-1, 0, 0], motor(Dir::East, 16.0));
        k.set([0, 0, 0], Part::half(Dir::West));
        clutch(&mut k, false);
        k.set([1, 0, 0], Part::shaft(Axis::X));
        k.advance();
        solve(&mut k);
        let mut broke = None;
        for t in 1..200 {
            k.advance();
            clutch(&mut k, t % 2 == 1);
            let e = solve(&mut k);
            if e.contains(&Event::Break { pos: [1, 0, 0] }) {
                broke = Some(t);
                break;
            }
        }
        // 4 a tick net (5 a change, 1 a tick): past 128 at the start on tick 32.
        let t = broke.expect("the driven shaft breaks");
        assert!((30..=34).contains(&t), "broke at {t}");
        assert_eq!(k.speed([0, 0, 0]), Some(16.0), "the clutch stays");
        // Toggled every 20 ticks it never breaks: the tally falls back to 0 between.
        let mut k = Kinetics::new();
        k.set([-1, 0, 0], motor(Dir::East, 16.0));
        k.set([0, 0, 0], Part::half(Dir::West));
        clutch(&mut k, false);
        k.set([1, 0, 0], Part::shaft(Axis::X));
        for t in 0..2000 {
            k.advance();
            if t % 20 == 0 {
                clutch(&mut k, t % 40 == 0);
            }
            let e = solve(&mut k);
            assert!(!e.iter().any(|x| matches!(x, Event::Break { .. })));
        }
        assert!(k.flicker_score([1, 0, 0]) <= 5);
    }

    #[test]
    fn only_the_changed_component_is_solved() {
        let mut k = Kinetics::new();
        for n in 0..3 {
            let z = n * 10;
            k.set([0, 0, z], motor(Dir::East, 16.0));
            for x in 1..=100 {
                k.set([x, 0, z], Part::shaft(Axis::X));
            }
        }
        k.solve(&mut Vec::new());
        k.set([101, 0, 10], Part::shaft(Axis::X));
        let stats = k.solve(&mut Vec::new());
        assert_eq!(
            stats,
            SolveStats {
                components: 1,
                nodes: 102
            }
        );
    }

    /// A chain drive on the x axis whose chain runs along z.
    fn drive(positive: bool, negative: bool, modifier: f32) -> Part {
        Part {
            chain: Some(Chain {
                along: Axis::Z,
                positive,
                negative,
                modifier,
            }),
            ..Part::shaft(Axis::X)
        }
    }

    #[test]
    fn chain_conflict_breaks_the_first_gearshift() {
        // Issue 55: Java checkpoint 43 is air at the motor-driven gearshift,
        // while the far gearshift survives. Placement shapes update the previous
        // drive after the new block's onPlace, retaining its kinetic entity.
        let mut k = Kinetics::new();
        k.set([-1, 0, 0], motor(Dir::East, 32.0));
        solve(&mut k);
        for z in 0..5 {
            k.set([0, 0, z], drive(false, z != 0, 1.0));
            if z > 0 {
                k.change_block_state([0, 0, z - 1], drive(true, z > 1, 1.0), true);
            }
            solve(&mut k);
        }
        k.chain_signal_changed([0, 0, 0], 1.1875); // signal 2
        k.chain_signal_changed([0, 0, 4], 1.875); // signal 13
        assert!(
            !solve(&mut k)
                .iter()
                .any(|e| matches!(e, Event::Break { .. }))
        );
        // The case reloads at checkpoint 39, resetting the runtime flicker tally.
        let records: Vec<_> = k
            .nodes
            .iter()
            .filter(|n| n.live)
            .map(|n| (n.pos, n.part, k.saved_state(n.pos).unwrap()))
            .collect();
        k = Kinetics::new();
        for (pos, part, saved) in records {
            k.set(pos, part);
            k.restore_state(pos, saved);
        }
        solve(&mut k);
        k.chain_signal_changed([0, 0, 0], 1.25); // signal 3, tick 42
        k.chain_signal_changed([0, 0, 4], 1.8125); // signal 12
        let events = solve(&mut k);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::Break { pos: [0, 0, 0] }))
        );
        assert!(k.speed([0, 0, 4]).is_some());
    }

    #[test]
    fn chain_drives_carry_their_speed_times_the_gearshift_s_modifier() {
        let mut k = Kinetics::new();
        k.set([0, 0, 0], motor(Dir::East, 16.0));
        k.set([1, 0, 0], drive(true, false, 1.0));
        k.set([1, 0, 1], drive(true, true, 1.0));
        k.set([1, 0, 2], drive(false, true, 1.0));
        k.set([2, 0, 2], Part::shaft(Axis::X));
        // Off the chain's line: a drive beside it on x does not join.
        k.set([1, 1, 0], drive(true, true, 1.0));
        solve(&mut k);
        assert_eq!(k.speed([1, 0, 2]), Some(16.0));
        assert_eq!(k.speed([2, 0, 2]), Some(16.0));
        assert_eq!(k.speed([1, 1, 0]), Some(0.0));
        // An adjustable chain gearshift at 2 (signal 15) as the first: the chain turns twice as
        // fast (from 2 to 1), its own shaft as the motor.
        k.set([1, 0, 0], drive(true, false, 2.0));
        solve(&mut k);
        assert_eq!(k.speed([1, 0, 0]), Some(16.0));
        assert_eq!(k.speed([1, 0, 1]), Some(32.0));
        assert_eq!(k.speed([2, 0, 2]), Some(32.0));
        // Neither going on toward the other (an end, then a start): they do not connect. One
        // toward the other is enough (Create checks both ways).
        k.set([1, 0, 1], drive(false, true, 1.0));
        k.set([1, 0, 2], drive(true, false, 1.0));
        solve(&mut k);
        assert_eq!(k.speed([1, 0, 2]), Some(0.0));
    }

    fn controller(target: f32) -> Part {
        Part {
            couple: Some(Couple::Controller(target)),
            ..Part::shaft(Axis::X)
        }
    }

    #[test]
    fn a_speed_controller_sets_the_large_cog_above_it() {
        let mut k = Kinetics::new();
        k.set([0, 0, 0], motor(Dir::East, 16.0));
        k.set([1, 0, 0], controller(64.0));
        k.set([1, 1, 0], Part::cog(Axis::Z, true));
        k.set([2, 2, 0], Part::cog(Axis::Z, false));
        solve(&mut k);
        assert_eq!(k.speed([1, 0, 0]), Some(16.0));
        assert_eq!(k.speed([1, 1, 0]), Some(64.0));
        assert_eq!(k.speed([2, 2, 0]), Some(-128.0));
        // A cog on the controller's own axis is not set.
        let mut k2 = Kinetics::new();
        k2.set([0, 0, 0], motor(Dir::East, 16.0));
        k2.set([1, 0, 0], controller(64.0));
        k2.set([1, 1, 0], Part::cog(Axis::X, true));
        solve(&mut k2);
        assert_eq!(k2.speed([1, 1, 0]), Some(0.0));
        // The controller not turning: nothing turns (getDesiredOutputSpeed: no source, 0).
        k.remove([0, 0, 0]);
        solve(&mut k);
        assert_eq!(k.speed([1, 1, 0]), Some(0.0));
        // Target 0: the cog stays still.
        k.set([0, 0, 0], motor(Dir::East, 16.0));
        k.remove([1, 0, 0]);
        k.set([1, 0, 0], controller(0.0));
        solve(&mut k);
        assert_eq!(k.speed([1, 1, 0]), Some(0.0));
    }

    #[test]
    fn a_part_destroyed_by_its_own_attach_keeps_the_network_one_more_tick() {
        // Issue #101: a shaft placed between two motors turning against each other breaks
        // during its own first tick. destroyBlock removes it from its network at once, but
        // the initialize that follows attachKinetics in SmartBlockEntity.tick reads it back
        // in (KineticBlockEntity.initialize -> addSilently): the network counts 3 at the
        // break tick, and 2 from the next one, when the removal's networkDirty member
        // recalculates and calculateStress prunes the member the world no longer holds
        // (observed create-fuzz ticks 9 and 10).
        let mut k = Kinetics::new();
        k.set([-1, 8, 0], motor(Dir::East, 32.0));
        k.set([0, 8, 0], Part::shaft(Axis::X));
        k.set([2, 8, 0], Part::shaft(Axis::X));
        k.set([3, 8, 0], motor(Dir::West, 32.0));
        solve(&mut k);
        k.advance();
        solve(&mut k);
        let left = network_id([-1, 8, 0]);
        assert_eq!(k.networks.figures(Some(left)), (0.0, 2048.0, 2));
        // The joining shaft is placed between ticks and attaches at its first tick.
        k.set([1, 8, 0], Part::shaft(Axis::X));
        k.advance();
        let events = solve(&mut k);
        assert!(
            events.contains(&Event::Break { pos: [1, 8, 0] }),
            "{events:?}"
        );
        assert_eq!(
            k.networks.figures(Some(left)),
            (0.0, 2048.0, 3),
            "the destroyed part stays a member for one more tick"
        );
        k.advance();
        solve(&mut k);
        assert_eq!(k.networks.figures(Some(left)), (0.0, 2048.0, 2));
        assert!(!k.has_part([1, 8, 0]));
    }

    #[test]
    fn an_attaching_part_destroyed_by_its_own_tick_re_solves_its_dependents_at_once() {
        // The cog placed last gains a dependent above it before the opposed shaft behind it
        // breaks it: the destroy re-solves the dependent at once (it stops and leaves the
        // network in the break tick), while the broken first-tick part itself is read back
        // into the network by its own initialize and pruned on the next tick (observed
        // create-fuzz break-self-dependent, tick 6: the dependent at 0, the network at 3,
        // then 2).
        let mut k = Kinetics::new();
        k.set([-1, 8, 0], motor(Dir::East, 32.0));
        k.set([0, 8, 0], Part::shaft(Axis::X));
        k.set([2, 8, 0], Part::shaft(Axis::X));
        k.set([3, 8, 0], motor(Dir::West, 32.0));
        k.set([1, 9, 0], Part::cog(Axis::X, false));
        solve(&mut k);
        k.advance();
        solve(&mut k);
        k.set([1, 8, 0], Part::cog(Axis::X, false));
        k.advance();
        let events = solve(&mut k);
        assert!(
            events.contains(&Event::Break { pos: [1, 8, 0] }),
            "{events:?}"
        );
        assert_eq!(k.speed([1, 9, 0]), Some(0.0), "the dependent stops at once");
        let left = network_id([-1, 8, 0]);
        assert_eq!(k.networks.figures(Some(left)), (0.0, 2048.0, 3));
        k.advance();
        solve(&mut k);
        assert_eq!(k.networks.figures(Some(left)), (0.0, 2048.0, 2));
    }

    #[test]
    fn a_bystander_broken_by_an_attach_leaves_its_network_at_once() {
        // A part the propagation reaches through another's attach (not its own tick) is
        // removed from its network with the destroy itself: a joiner at 200 RPM overpowers
        // the large cog at 32, whose 2x step to the small cog above it is too fast, so the
        // large cog breaks and leaves the joiner's network in the same tick, and everything
        // it had overpowered stops (observed create-fuzz break-inwalk, tick 11).
        let mut k = Kinetics::new();
        k.set([0, 8, 0], motor(Dir::East, 200.0));
        k.set([1, 8, 0], Part::shaft(Axis::X));
        k.set([3, 8, 0], Part::cog(Axis::X, true));
        k.set([3, 9, 1], Part::cog(Axis::X, false));
        k.set([4, 8, 0], motor(Dir::West, -32.0));
        solve(&mut k);
        k.advance();
        solve(&mut k);
        let left = network_id([0, 8, 0]);
        assert_eq!(k.networks.figures(Some(left)), (0.0, 12800.0, 2));
        k.set([2, 8, 0], Part::shaft(Axis::X));
        k.advance();
        let events = solve(&mut k);
        assert!(
            events.contains(&Event::Break { pos: [3, 8, 0] }),
            "{events:?}"
        );
        assert_eq!(
            k.networks.figures(Some(left)),
            (0.0, 12800.0, 3),
            "the broken conveyer leaves at once: the joiner's network counts three"
        );
        assert_eq!(k.speed([3, 9, 1]), Some(0.0), "its dependent re-solves");
        assert_eq!(k.speed([4, 8, 0]), Some(0.0), "the overpowered motor stops");
        k.advance();
        solve(&mut k);
        assert_eq!(
            k.networks.figures(Some(left)),
            (0.0, 12800.0, 3),
            "no member lingers: unlike a part broken by its own tick"
        );
    }

    #[test]
    fn the_scheduled_transmission_reattach_precedes_reloaded_entities_initializes() {
        // Issue #95: GearshiftBlock.neighborChanged detaches the transmission and schedules
        // Gearshift.tick, which the level runs before any block entity ticks. Re-attaching
        // before the reloaded entities' first ticks joins the output side while every entity
        // is still fresh: KineticBlockEntity.setNetwork creates the network (initialized,
        // without the saved totals), so no initialize's initFromTE restores the saved member
        // count and the network ends at its four live members (Java tick 24: size 4 with the
        // crank's capacity, not 5). With the re-attach left to the entities' own ticks, the
        // first initialize runs initFromTE with the saved size and the re-joined output side
        // is counted twice.
        let positions = [[-2, 0, 0], [-1, 0, 0], [0, 0, 0], [1, 0, 0]];
        let crank = Part {
            generated: 0.0,
            capacity: 8.0,
            ..Part::half(Dir::East)
        };
        let parts = [
            crank,
            Part::shaft(Axis::X),
            Part::split_shaft(Axis::X, 1.0),
            Part {
                impact: 4.0,
                ..Part::shaft(Axis::X)
            },
        ];
        let mut original = Kinetics::new();
        for (pos, part) in positions.into_iter().zip(parts) {
            original.set(pos, part);
        }
        solve(&mut original);
        // The crank starts turning: everyone joins through its propagation, and the added
        // members' networkDirty recalculations sync one size onto every saved record.
        original.set(
            [-2, 0, 0],
            Part {
                generated: -32.0,
                ..crank
            },
        );
        solve(&mut original);
        original.advance();
        solve(&mut original);
        let saved = positions.map(|pos| original.saved_state(pos).unwrap());
        let net = saved[0].network.unwrap().id;
        assert_eq!(original.networks.figures(Some(net)), (128.0, 256.0, 4));
        assert!(saved.iter().all(|s| s.network.unwrap().size == 4));

        let mut loaded = Kinetics::new();
        let loaded_parts = [
            Part {
                generated: -32.0,
                ..crank
            },
            parts[1],
            parts[2],
            parts[3],
        ];
        for ((pos, part), saved) in positions.into_iter().zip(loaded_parts).zip(&saved) {
            loaded.set(pos, part);
            assert!(loaded.restore_state(pos, *saved));
        }
        // The gearshift powers: neighborChanged detaches, the state commits, and the
        // scheduled tick re-attaches before any of the fresh entities tick.
        loaded.detach_transmission([0, 0, 0]);
        loaded.change_block_state([0, 0, 0], Part::split_shaft(Axis::X, -1.0), true);
        // `GearshiftBlock.detachKinetics` only runs `handleRemoved`: `NeedsSpeedUpdate` stays
        // false. A reload re-attaches anyway, since `KineticBlockEntity.read` leaves the
        // constructor's `updateSpeed` (`restore_state`).
        let detached = positions.map(|pos| loaded.saved_state(pos).unwrap());
        let mut reloaded = Kinetics::new();
        let reloaded_parts = [
            Part {
                generated: -32.0,
                ..crank
            },
            parts[1],
            Part::split_shaft(Axis::X, -1.0),
            parts[3],
        ];
        for ((pos, part), saved) in positions.into_iter().zip(reloaded_parts).zip(&detached) {
            reloaded.set(pos, part);
            assert!(reloaded.restore_state(pos, *saved));
        }
        reloaded.advance();
        solve(&mut reloaded);
        assert_eq!(
            reloaded.speed([1, 0, 0]),
            Some(32.0),
            "the reloaded gearshift attached on its first tick"
        );
        let mut events = Vec::new();
        loaded.reattach_transmission([0, 0, 0], &mut events);
        loaded.advance();
        solve(&mut loaded);
        assert_eq!(loaded.networks.figures(Some(net)), (128.0, 256.0, 4));
        for pos in positions {
            assert_eq!(
                loaded.saved_state(pos).unwrap().network.unwrap().size,
                4,
                "{pos:?}"
            );
        }
        assert_eq!(loaded.speed([1, 0, 0]), Some(32.0));
    }

    #[test]
    fn a_turning_cog_drives_a_still_controller_at_its_target() {
        let mut k = Kinetics::new();
        k.set([1, 0, 0], controller(-48.0));
        k.set([2, 0, 0], Part::shaft(Axis::X));
        k.set([1, 1, 0], Part::cog(Axis::Z, true));
        k.set([1, 1, -1], motor(Dir::South, 16.0));
        solve(&mut k);
        assert_eq!(k.speed([1, 1, 0]), Some(16.0));
        assert_eq!(k.speed([2, 0, 0]), Some(-48.0));
    }

    #[test]
    fn a_controlled_cog_shares_its_controller_s_stress() {
        let mut k = Kinetics::new();
        k.set([0, 0, 0], motor(Dir::East, 16.0)); // 1024 SU
        k.set([1, 0, 0], controller(128.0));
        k.set(
            [1, 1, 0],
            Part {
                impact: 8.0, // 8 * 128 = 1024 SU: at capacity
                ..Part::cog(Axis::Z, true)
            },
        );
        solve(&mut k);
        assert_eq!(k.speed([1, 1, 0]), Some(128.0));
        k.set(
            [1, 1, 1],
            Part {
                impact: 1.0,
                ..Part::shaft(Axis::Z)
            },
        );
        solve(&mut k);
        assert_eq!(k.speed([1, 1, 0]), Some(0.0), "overstressed");
        assert_eq!(
            k.theoretical([1, 1, 0]),
            Some((128.0, true)),
            "still turned at its target in theory"
        );
        assert_eq!(k.speed([1, 0, 0]), Some(0.0), "the controller's side too");
    }

    /// A sequenced gearshift on x: one split shaft whose output face turns at `modifier` times
    /// its source's (`getRotationSpeedModifier`; 0 while idle), owning its sequence context.
    fn sequencer(k: &mut Kinetics, pos: [i32; 3], modifier: f32) {
        k.set(
            pos,
            Part {
                context: SequenceContextSource::Owned,
                ..Part::split_shaft(Axis::X, modifier)
            },
        );
    }

    #[test]
    fn a_sequenced_gearshift_turns_its_output_face_from_whichever_side_turns() {
        for (m, expect) in [(2.0, 24.0), (-1.0, -12.0), (-2.0, -24.0), (0.0, 0.0)] {
            // Turned from the west.
            let mut k = Kinetics::new();
            k.set([-1, 0, 0], motor(Dir::East, 12.0));
            sequencer(&mut k, [0, 0, 0], m);
            k.set([1, 0, 0], Part::shaft(Axis::X));
            solve(&mut k);
            assert_eq!(k.speed([1, 0, 0]), Some(expect), "west, {m}");
            assert_eq!(k.speed([0, 0, 0]), Some(12.0));
            // Turned from the east: the west face turns at the modifier times it too.
            let mut k = Kinetics::new();
            k.set([1, 0, 0], motor(Dir::West, -12.0));
            sequencer(&mut k, [0, 0, 0], m);
            k.set([-1, 0, 0], Part::shaft(Axis::X));
            solve(&mut k);
            assert_eq!(k.speed([-1, 0, 0]), Some(expect), "east, {m}");
            assert_eq!(k.speed([0, 0, 0]), Some(12.0));
            assert_eq!(k.face_speed([0, 0, 0], Dir::East), Some(12.0));
            assert_eq!(k.face_speed([0, 0, 0], Dir::West), Some(expect));
        }
        // Past 256 RPM breaks it.
        let mut k = Kinetics::new();
        k.set([-1, 0, 0], motor(Dir::East, 200.0));
        sequencer(&mut k, [0, 0, 0], 2.0);
        k.set([1, 0, 0], Part::shaft(Axis::X));
        let e = solve(&mut k);
        assert!(e.iter().any(|x| matches!(x, Event::Break { .. })), "{e:?}");
    }

    /// An idle sequenced gearshift between two motors turning toward each other, the motor on
    /// `first`'s side placed before it and the other after.
    fn between_two_motors(first: Dir) -> Kinetics {
        let (near, far) = match first {
            Dir::West => ([-1, 0, 0], [1, 0, 0]),
            _ => ([1, 0, 0], [-1, 0, 0]),
        };
        let mut k = Kinetics::new();
        k.set(near, motor(first.opposite(), 16.0));
        sequencer(&mut k, [0, 0, 0], 0.0);
        k.set(far, motor(first, 16.0));
        k
    }

    #[test]
    fn a1_an_idle_sequenced_gearshift_between_two_motors_is_in_one_network() {
        // `SequencedGearshiftBlockEntity` is one `KineticBlockEntity`: one source, one network.
        // The east motor turns first and takes it; idle, its west face has modifier 0
        // (`getRotationSpeedModifier`), so the west motor, turning against it, cannot become
        // its source (`RotationPropagator` skips a neighbour whose modifier is 0).
        let mut k = between_two_motors(Dir::East);
        let e = solve(&mut k);
        assert!(!e.iter().any(|x| matches!(x, Event::Break { .. })), "{e:?}");
        let (gearshift, east, west) = ([0, 0, 0], [1, 0, 0], [-1, 0, 0]);
        assert_eq!(
            k.network_membership(gearshift),
            Some((network_id(east), 2)),
            "the east network holds the motor and the gearshift"
        );
        assert_eq!(k.network_membership(east), Some((network_id(east), 2)));
        assert_eq!(
            k.network_membership(west),
            Some((network_id(west), 1)),
            "the gearshift is in no second network"
        );
        assert_eq!(k.speed(gearshift), Some(-16.0));
        assert_eq!(k.speed(west), Some(16.0), "the west motor turns alone");
        assert_eq!(k.face_speed(gearshift, Dir::East), Some(-16.0));
        assert_eq!(k.face_speed(gearshift, Dir::West), Some(0.0), "dead face");
        assert_eq!(k.source_facing(gearshift), Some(Dir::East));
    }

    #[test]
    fn a2_the_gearshift_stays_in_the_network_that_took_it() {
        // The same, with the west motor first: the sides swap, and nothing flickers or breaks
        // as the ticks go on.
        let mut k = between_two_motors(Dir::West);
        let (gearshift, east, west) = ([0, 0, 0], [1, 0, 0], [-1, 0, 0]);
        for _ in 0..10 {
            k.advance();
            let e = solve(&mut k);
            assert!(!e.iter().any(|x| matches!(x, Event::Break { .. })), "{e:?}");
            assert_eq!(k.network_membership(gearshift), Some((network_id(west), 2)));
            assert_eq!(k.network_membership(east), Some((network_id(east), 1)));
            assert_eq!(k.face_speed(gearshift, Dir::West), Some(16.0));
            assert_eq!(k.face_speed(gearshift, Dir::East), Some(0.0), "dead face");
        }
        assert_eq!(k.speed(east), Some(-16.0), "the east motor turns alone");
        assert!(k.flicker_score(gearshift) <= 5, "turned on once");
    }

    #[test]
    fn a3_a_gearshift_that_lost_its_source_picks_up_the_other_motor() {
        let mut k = between_two_motors(Dir::West);
        let (gearshift, east, west) = ([0, 0, 0], [1, 0, 0], [-1, 0, 0]);
        solve(&mut k);
        assert_eq!(k.network_membership(gearshift), Some((network_id(west), 2)));
        // The west motor goes: the gearshift has no source, so both its faces are open again.
        k.remove(west);
        solve(&mut k);
        assert_eq!(k.speed(gearshift), Some(0.0));
        assert_eq!(k.network_membership(gearshift), None);
        assert_eq!(k.source_facing(gearshift), None);
        assert_eq!(k.speed(east), Some(-16.0));
        // The east motor turns faster (`updateGeneratedRotation`) and reaches it.
        k.set(east, motor(Dir::West, 32.0));
        let e = solve(&mut k);
        assert!(!e.iter().any(|x| matches!(x, Event::Break { .. })), "{e:?}");
        assert_eq!(k.speed(gearshift), Some(-32.0));
        assert_eq!(k.network_membership(gearshift), Some((network_id(east), 2)));
        assert_eq!(k.source_facing(gearshift), Some(Dir::East));
        assert_eq!(k.face_speed(gearshift, Dir::West), Some(0.0), "dead face");
    }

    #[test]
    fn c1_a_gearshift_driven_from_either_side_breaks_on_one_flicker_tally() {
        // A new instruction every tick: the entity detaches and attaches again at the new
        // modifier (`run`), 5 more on the one `flickerTally` for each change of its speed and
        // one less a tick, until it is past 128 and breaks, whichever side turns it.
        for (drive, at) in [(Dir::East, [-1, 0, 0]), (Dir::West, [1, 0, 0])] {
            let mut k = Kinetics::new();
            k.set(at, motor(drive, 16.0));
            sequencer(&mut k, [0, 0, 0], 0.0);
            k.advance();
            solve(&mut k);
            let mut broke = None;
            for t in 1..200 {
                k.advance();
                sequencer(&mut k, [0, 0, 0], if t % 2 == 1 { 2.0 } else { 0.0 });
                let e = solve(&mut k);
                if e.contains(&Event::Break { pos: [0, 0, 0] }) {
                    broke = Some(t);
                    break;
                }
            }
            let t = broke.unwrap_or_else(|| panic!("{drive:?}: the gearshift breaks"));
            assert!((10..=25).contains(&t), "{drive:?}: broke at {t}");
            assert!(!k.has_part([0, 0, 0]));
            assert_eq!(k.speed(at), Some(convert_to_direction(16.0, drive)));
            // A new instruction every 20 ticks never does: the tally falls back between.
            let mut k = Kinetics::new();
            k.set(at, motor(drive, 16.0));
            sequencer(&mut k, [0, 0, 0], 0.0);
            for t in 0..400 {
                k.advance();
                if t % 20 == 0 {
                    sequencer(&mut k, [0, 0, 0], if t % 40 == 0 { 2.0 } else { 0.0 });
                }
                let e = solve(&mut k);
                assert!(!e.iter().any(|x| matches!(x, Event::Break { .. })), "{e:?}");
            }
            assert!(k.flicker_score([0, 0, 0]) <= 10);
        }
    }

    #[test]
    fn a_sequence_context_reaches_what_the_gearshift_or_valve_turns_scaled_by_its_speed() {
        let relative = |speed| Context::from_gearshift(false, 90.0, speed).1;
        assert_eq!([0.0, -24.0].map(relative), [0.0, -3.75], "none at no speed");
        let ctx = |distance, value| Context {
            distance,
            value,
            run: 1,
        };
        // A gearshift turned from the west running "turn 90 degrees" at double speed: its east
        // side takes it; a large cog geared down from it turns half as far.
        let mut k = Kinetics::new();
        k.set([-1, 0, 0], motor(Dir::East, 12.0));
        sequencer(&mut k, [0, 0, 0], 2.0);
        k.set_sequence_context([0, 0, 0], Some((ctx(false, 90.0), 90.0 / 24.0)));
        k.set([1, 0, 0], Part::cog(Axis::X, false));
        k.set([1, 1, 1], Part::cog(Axis::X, true));
        solve(&mut k);
        assert_eq!(k.speed([1, 1, 1]), Some(-12.0));
        assert_eq!(k.sequence_limit([1, 0, 0], false), Some(90.0));
        assert_eq!(k.sequence_limit([1, 1, 1], false), Some(45.0));
        assert_eq!(k.sequence_limit([1, 0, 0], true), None, "not a distance");
        assert_eq!(
            k.sequence_limit([-1, 0, 0], false),
            None,
            "the side turning it"
        );
        // A new run of the same turn tells the parts again, unchanged speeds and all.
        k.detach_transmission([0, 0, 0]);
        let mut reattached = Vec::new();
        k.set_sequence_context(
            [0, 0, 0],
            Some((
                Context {
                    run: 2,
                    ..ctx(false, 90.0)
                },
                90.0 / 24.0,
            )),
        );
        // The detach only removes the downstream rotation; its scheduled tick attaches again.
        k.reattach_transmission([0, 0, 0], &mut reattached);
        let e = solve(&mut k);
        assert!(
            e.iter()
                .any(|x| matches!(x, Event::Speed { pos: [1, 1, 1], .. })),
            "{e:?}"
        );
        // A valve handle in use: its whole side, by its own speed.
        let mut k = Kinetics::new();
        k.set(
            [0, 0, 0],
            Part {
                context: SequenceContextSource::Owned,
                ..motor(Dir::East, 32.0)
            },
        );
        k.set_sequence_context([0, 0, 0], Some((ctx(false, 45.0), 45.0 / 32.0)));
        k.set([1, 0, 0], Part::shaft(Axis::X));
        solve(&mut k);
        assert_eq!(k.sequence_limit([1, 0, 0], false), Some(45.0));
    }

    #[test]
    fn an_idle_context_owner_does_not_copy_its_sources_sequence() {
        // ValveHandleBlockEntity and SequencedGearshiftBlockEntity override
        // copySequenceContextFrom with an empty method, even when their own context is null.
        let mut k = Kinetics::new();
        k.set(
            [-1, 0, 0],
            Part {
                context: SequenceContextSource::Owned,
                ..motor(Dir::East, 32.0)
            },
        );
        k.set_sequence_context(
            [-1, 0, 0],
            Some((
                Context {
                    distance: false,
                    value: 90.0,
                    run: 1,
                },
                90.0 / 32.0,
            )),
        );
        k.set(
            [0, 0, 0],
            Part {
                context: SequenceContextSource::Owned,
                ..Part::shaft(Axis::X)
            },
        );
        solve(&mut k);
        assert_eq!(k.speed([0, 0, 0]), Some(32.0));
        assert_eq!(k.sequence_limit([0, 0, 0], false), None);
        assert_eq!(k.saved_state([0, 0, 0]).unwrap().sequence, None);
    }

    #[test]
    fn a_controller_feedback_loop_follows_ordered_network_checks() {
        // Motor -> controller -> small cog -> large cog -> controlled cog.
        let build = |target: f32| {
            let mut k = Kinetics::new();
            k.set([0, 0, 0], motor(Dir::East, 16.0));
            k.set([1, 0, 0], controller(target));
            k.set([2, 0, 0], Part::cog(Axis::X, false));
            k.set([2, 1, 1], Part::cog(Axis::X, true));
            k.set([1, 1, 0], Part::cog(Axis::Z, true));
            let e = solve(&mut k);
            (k, e)
        };
        // RotationPropagator: "if (!currentTE.hasNetwork() || currentTE.network.equals(neighbourTE.network))"
        // checks the source network during the walk, rather than solving the loop globally.
        for target in [-8.0, 0.0, 4.0, 8.0, 64.0, -4.0] {
            let (k, e) = build(target);
            // SpeedControllerBlockEntity.getConveyedSpeed: "return Math.max(desiredOutputSpeed, compareSpeed);"
            // and getDesiredOutputSpeed: "if (targetSpeed == 0) return 0;".
            // An agreeing loop survives; others break during propagation, before a global solution.
            assert_eq!(
                e.iter().any(|e| matches!(e, Event::Break { .. })),
                target != -8.0,
                "{target}: {e:?}"
            );
            if target == -8.0 {
                assert_eq!(k.speed([1, 1, 0]), Some(-8.0));
            }
            if target == 0.0 {
                assert!(e.contains(&Event::Break { pos: [2, 1, 1] }));
            }
        }
    }

    #[test]
    fn a_gearshift_whose_faces_a_loop_joins_breaks_unless_it_agrees() {
        // Its east face reached around the gearshift by cogs, at the west face's speed.
        for (m, breaks) in [(1.0, false), (2.0, true), (-1.0, true), (0.0, false)] {
            let mut k = Kinetics::new();
            k.set([-2, 0, 0], motor(Dir::East, 12.0));
            for p in [[-1, 0, 0], [-1, 1, 0], [0, 1, 0], [1, 1, 0], [1, 0, 0]] {
                k.set(p, Part::cog(Axis::X, false));
            }
            sequencer(&mut k, [0, 0, 0], m);
            let e = solve(&mut k);
            assert_eq!(
                e.iter().any(|x| matches!(x, Event::Break { .. })),
                breaks,
                "{m}: {e:?}"
            );
        }
    }

    #[test]
    fn membership_reads_the_existing_network_and_its_size() {
        let mut k = Kinetics::new();
        assert_eq!(k.network_membership([0, 0, 0]), None);
        k.set([0, 0, 0], motor(Dir::East, 16.0));
        k.set([1, 0, 0], Part::shaft(Axis::X));
        k.set([0, 0, 10], motor(Dir::East, 16.0));
        k.solve(&mut Vec::new());
        assert_eq!(
            k.network_membership([0, 0, 0]),
            Some((network_id([0, 0, 0]), 2))
        );
        assert_eq!(
            k.network_membership([1, 0, 0]),
            k.network_membership([0, 0, 0])
        );
        assert_eq!(
            k.network_membership([0, 0, 10]),
            Some((network_id([0, 0, 10]), 1))
        );
        k.remove([0, 0, 0]);
        k.solve(&mut Vec::new());
        assert_eq!(k.network_membership([1, 0, 0]), None);
    }

    #[test]
    fn only_watched_parts_of_solved_networks_are_touched() {
        let mut k = Kinetics::new();
        for z in [0, 10] {
            k.set([0, 0, z], motor(Dir::East, 16.0));
            k.set([1, 0, z], Part::shaft(Axis::X));
        }
        k.watch([1, 0, 0], true);
        k.solve(&mut Vec::new());
        let mut out = Vec::new();
        k.take_touched(&mut out);
        assert_eq!(out, [[1, 0, 0]]);
        // The other network solves: nothing to read.
        k.set([2, 0, 10], Part::shaft(Axis::X));
        k.solve(&mut Vec::new());
        out.clear();
        k.take_touched(&mut out);
        assert!(out.is_empty());
        // Its own does, until it is no longer watched.
        k.set([2, 0, 0], Part::shaft(Axis::X));
        k.solve(&mut Vec::new());
        k.take_touched(&mut out);
        assert_eq!(out, [[1, 0, 0]]);
        k.watch([1, 0, 0], false);
        k.set([3, 0, 0], Part::shaft(Axis::X));
        k.solve(&mut Vec::new());
        out.clear();
        k.take_touched(&mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn negative_saved_stress_and_capacity_shares_clamp_to_zero() {
        let mut k = Kinetics::new();
        k.set([0, 0, 0], motor(Dir::East, 16.0));
        k.set(
            [1, 0, 0],
            Part {
                impact: 2.0,
                ..Part::shaft(Axis::X)
            },
        );
        k.solve(&mut Vec::new());
        let mut saved_motor = k.saved_state([0, 0, 0]).unwrap();
        let mut saved_load = k.saved_state([1, 0, 0]).unwrap();
        // Simulate edited NBT with negative AddedStress / AddedCapacity / Stress / Capacity.
        if let Some(net) = &mut saved_load.network {
            net.added_stress = -1e38;
            net.added_capacity = -1e38;
        }
        if let Some(net) = &mut saved_motor.network {
            net.stress = -50.0;
            net.capacity = -10.0;
            net.added_capacity = -100.0;
        }
        let mut loaded = Kinetics::new();
        loaded.set([0, 0, 0], motor(Dir::East, 16.0));
        loaded.restore_state([0, 0, 0], saved_motor);
        loaded.set(
            [1, 0, 0],
            Part {
                impact: 2.0,
                ..Part::shaft(Axis::X)
            },
        );
        loaded.restore_state([1, 0, 0], saved_load);
        loaded.solve(&mut Vec::new());
        let (stress, capacity) = loaded.network_totals([0, 0, 0]).unwrap();
        assert!(
            stress.is_finite() && capacity.is_finite(),
            "{stress}/{capacity}"
        );
        assert_eq!(stress, 32.0);
        assert_eq!(capacity, 16.0 * motor(Dir::East, 16.0).capacity);
    }
}
