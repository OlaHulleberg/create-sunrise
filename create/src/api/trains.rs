//! Create's railway as another mod reads it: its stations, and its trains with their schedules
//! (`GlobalRailwayManager`, `Train`, `ScheduleRuntime`). Server thread only. Each read is a copy
//! of the railway as it stands, `None` while no world is open, before the overworld's first tick
//! loads the railway, or when made from inside one of Create's own callbacks.

use crate::glue::world::{level_id, try_with_world};
use crate::platform::Compound;
use create_engine::network::Place;
use create_engine::schedule::{self as s, INVALID, TBD};

/// Durable identity of a train (`Train.id`), persisted across world reloads.
///
/// Unlike [`Train::id`] (a live `u32` handle reassigned on reload), `TrainKey` stays the same for
/// a train across saves and restarts. Legacy saves without a saved key are assigned one once on
/// load and persisted on the next save.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TrainKey(u128);

impl TrainKey {
    /// Raw 128-bit value of this key.
    pub fn as_u128(self) -> u128 {
        self.0
    }

    /// Big-endian 16-byte representation, suitable for serialization.
    pub fn to_bytes(self) -> [u8; 16] {
        self.0.to_be_bytes()
    }

    /// Reconstructs a `TrainKey` from its big-endian 16-byte representation.
    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(u128::from_be_bytes(bytes))
    }
}

impl std::fmt::Display for TrainKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let b = self.0;
        write!(
            f,
            "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
            (b >> 96) as u32,
            ((b >> 80) & 0xffff) as u16,
            ((b >> 64) & 0xffff) as u16,
            ((b >> 48) & 0xffff) as u16,
            b & 0xffff_ffff_ffff,
        )
    }
}

/// A train station (`GlobalStation`): its level (`minecraft:overworld`), its block's position
/// and its name.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Station {
    pub dimension: String,
    pub pos: [i32; 3],
    pub name: String,
}

/// What a schedule entry does (`ScheduleInstruction`).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Instruction {
    /// `DestinationInstruction`: to a station whose name matches the filter (`*` any text).
    Destination(String),
    /// `DeliverPackagesInstruction`.
    DeliverPackages,
    /// `FetchPackagesInstruction`, with its address filter.
    FetchPackages(String),
    /// `ChangeTitleInstruction`.
    Rename(String),
    /// `ChangeThrottleInstruction`: the top speed in percent.
    Throttle(i32),
    /// An instruction not executed by Create itself (an addon's, a newer version's, or malformed).
    Addon { id: String },
}

/// One entry of a schedule.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Entry {
    pub instruction: Instruction,
    /// Ticks the train took to reach this entry's station, a running average of its trips
    /// (`predictionTicks`, `(last + this) / 2`): `None` until it has.
    pub transit: Option<i32>,
    /// Ticks it waits there (`estimateStayDuration`): the delays of its first group of
    /// conditions that holds only delays; `None` when none does, for instructions without
    /// conditions, or when the delays add up to less than nothing (only an edited or overflowing
    /// save can: Create's screen offers 0 to 121 of a unit).
    pub dwell: Option<i32>,
}

/// Where a train is in its schedule (`ScheduleRuntime.State`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Phase {
    /// About to set off for the current entry (`PRE_TRANSIT`).
    BeforeTransit,
    /// On its way (`IN_TRANSIT`).
    InTransit,
    /// Arrived, waiting for the entry's conditions (`POST_TRANSIT`).
    AfterTransit,
}

/// A train's schedule and its place in it (`Schedule`, `ScheduleRuntime`).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Schedule {
    pub entries: Vec<Entry>,
    pub cyclic: bool,
    /// The entry it is on (`currentEntry`); may briefly equal `entries.len()` for one tick after
    /// finishing the last entry before wrapping or pausing.
    pub current: usize,
    pub phase: Phase,
    /// While it waits at the current entry ([`Phase::AfterTransit`]), the ticks of that entry's
    /// [`Entry::dwell`] it has waited (`ConditionProgress`, and `ConditionContext`'s `Time`), kept
    /// across a reload as Create keeps them; it leaves when this reaches `dwell` (or another
    /// group's conditions are met first). `None` otherwise, or when that `dwell` is `None`.
    pub waited: Option<i32>,
    pub paused: bool,
    /// The title a rename entry gave it (`currentTitle`).
    pub title: String,
}

/// A train (`Train`).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Train {
    /// Its live handle in the railway: never reused while the world runs, nor after a reload (the
    /// counter is saved with the railway); a train is given a new one as the railway loads.
    pub id: u32,
    /// Durable identity of this train (`Train.id`), preserved across reloads. Use this (not
    /// [`Train::id`]) to key persistent addon state such as departure history.
    pub key: TrainKey,
    /// Its name; empty for one never named (`train.unnamed`).
    pub name: String,
    pub derailed: bool,
    /// Blocks a tick along the track, signed by direction (`speed`).
    pub speed: f64,
    /// For how many more ticks it burns what it burns now (`fuelTicks`); 0 without fuel.
    pub fuel_ticks: i32,
    pub schedule: Option<Schedule>,
    /// The station it stands at (`getCurrentStation`), `None` when off the track or crashed.
    pub station: Option<Station>,
    /// The station it is driving to (`navigation.destination`), `None` when off the track or
    /// crashed, and once that station is gone, though the train drives on to where it was.
    pub destination: Option<Station>,
}

/// The stations on the track graphs (`EdgePointType.STATION`, `GlobalStation`): every station
/// bound to a graph, by level, then position. A station block standing on no track is not one
/// in Create, so it is left out. `None` while the railway can't be read.
pub fn stations() -> Option<Vec<Station>> {
    if !crate::glue::trains::railway_loaded() {
        return None;
    }
    let mut out = try_with_world(|w| {
        let r = &w.railway;
        r.stations
            .iter()
            .filter(|(place, _)| r.net.bound.contains_key(place))
            .filter_map(|(place, name)| station(*place, name))
            .collect::<Vec<_>>()
    })?;
    out.sort_by(|a, b| (&a.dimension, a.pos).cmp(&(&b.dimension, b.pos)));
    Some(out)
}

/// Every train, by id. `None` while the railway can't be read.
pub fn trains() -> Option<Vec<Train>> {
    if !crate::glue::trains::railway_loaded() {
        return None;
    }
    let mut out = try_with_world(|w| {
        let r = &w.railway;
        let at = |place: Option<Place>| {
            let place = place?;
            station(place, r.stations.get(&place)?)
        };
        r.trains
            .iter()
            .map(|t| Train {
                id: t.id,
                key: TrainKey(t.key),
                name: t.name.clone(),
                derailed: t.train.off_track(),
                speed: if t.train.speed.is_finite() {
                    t.train.speed
                } else {
                    0.0
                },
                fuel_ticks: t.train.fuel.left,
                schedule: t.schedule.as_ref().map(|sc| schedule(sc, &t.runtime)),
                station: at(t.train.current_station()),
                destination: at((t.train.bound && !t.train.crashed)
                    .then(|| t.train.nav.as_ref().and_then(|n| n.bound_for()))
                    .flatten()),
            })
            .collect::<Vec<_>>()
    })?;
    out.sort_by_key(|t| t.id);
    Some(out)
}

pub(crate) fn station(place: Place, name: &str) -> Option<Station> {
    Some(Station {
        dimension: level_id(place.dim)?,
        pos: place.pos,
        name: name.to_owned(),
    })
}

fn schedule(sc: &s::Schedule, rt: &s::Runtime) -> Schedule {
    let known = |t: i32| (t != TBD && t != INVALID && t >= 0).then_some(t);
    let entries: Vec<Entry> = sc
        .entries
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let stop = e.instruction.supports_conditions_with(schedule::KNOWN)
                && e.runnable_with(schedule::KNOWN);
            Entry {
                instruction: instruction(&e.instruction),
                transit: stop
                    .then(|| rt.predictions.get(i).copied())
                    .flatten()
                    .and_then(known),
                dwell: stop
                    .then(|| s::stay_duration_with(sc, i, schedule::KNOWN))
                    .and_then(known),
            }
        })
        .collect();
    // Only an edited save holds a `Time` past its delay or below 0.
    let waited = entries
        .get(rt.current)
        .and_then(|e| e.dwell)
        .zip(s::stayed_with(sc, rt, schedule::KNOWN))
        .map(|(dwell, waited)| waited.clamp(0, dwell));
    Schedule {
        entries,
        cyclic: sc.cyclic,
        current: rt.current,
        phase: match rt.state {
            s::State::PreTransit => Phase::BeforeTransit,
            s::State::InTransit => Phase::InTransit,
            s::State::PostTransit => Phase::AfterTransit,
        },
        waited,
        paused: rt.paused,
        title: rt.title.clone(),
    }
}

fn instruction(i: &s::Instruction) -> Instruction {
    match i {
        s::Instruction::Destination(f) => Instruction::Destination(f.clone()),
        s::Instruction::DeliverPackages => Instruction::DeliverPackages,
        s::Instruction::FetchPackages(f) => Instruction::FetchPackages(f.clone()),
        s::Instruction::Rename(t) => Instruction::Rename(t.clone()),
        s::Instruction::Throttle(p) => Instruction::Throttle(*p),
        s::Instruction::Addon(p) => Instruction::Addon { id: p.id.clone() },
    }
}

/// Another mod's railway edge points: blocks that stand on Create's track as track observers do
/// (`TrackEdgePoint`, `TrackObserver`, `TrackTargetingBehaviour`) and make the trains' route
/// searches pay a cost for crossing them, as Create's own searches pay for stations, signals and
/// other trains (`Navigation.search`, `Train.Penalties`). Such a cost goes beyond Create, which
/// charges only for those. Server thread only, but for [`register_point`]. See
/// `docs/addon-edge-points.md`.
pub mod points {
    use crate::platform::{
        BlockEntityTypeKey, BlockState, Compound, LevelRef, Registrar, ServerHost,
    };

    /// Why [`register_point`] refused a block.
    #[derive(Clone, Debug, PartialEq, Eq)]
    #[non_exhaustive]
    pub enum RegisterError {
        /// Not a `namespace:path` block id.
        InvalidId { id: String },
        /// In `create:` or `minecraft:`, which addons can't register edge points in.
        ReservedNamespace { id: String },
        /// Already registered as an edge point; the first registration stands.
        Duplicate { id: String },
        /// The block can't be an edge point: it, or its block entity type, acts as one of
        /// Create's blocks (`create::api::blocks::acts_as`), is Create's own kinetic type, or is
        /// already registered for another addon role (a kinetic part or forwarder, a Redstone
        /// Link, a rope pulley or its parts, a pole, a track material or a bogey); or
        /// Create's part can't be attached to the block entity type (one the game declares, or
        /// not issued by this registration).
        InvalidBlock { id: String },
    }

    impl std::fmt::Display for RegisterError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::InvalidId { id } => write!(f, "`{id}` is not a namespaced block id"),
                Self::ReservedNamespace { id } => write!(
                    f,
                    "`{id}` is in a namespace another mod can't register edge points in"
                ),
                Self::Duplicate { id } => write!(f, "`{id}` is already an edge point"),
                Self::InvalidBlock { id } => write!(
                    f,
                    "`{id}` or its block entity type can't be an edge point: it acts as one of \
                     Create's blocks, has another addon role, or takes no part"
                ),
            }
        }
    }

    impl std::error::Error for RegisterError {}

    /// Why [`refresh`] could not bring an edge point up to date.
    #[derive(Clone, Debug, PartialEq, Eq)]
    #[non_exhaustive]
    pub enum RefreshError {
        /// The railway can't be read or written now: no world is open, the railway isn't loaded
        /// yet (before the overworld's first tick), the call came from inside one of Create's
        /// own callbacks, or the level or its block at the position can't be read.
        Unavailable,
        /// The block at the position is not a registered edge point.
        NotRegistered,
        /// The callback made the block an edge point, but it stands on no track: none is picked
        /// or beside it, its pick lies off the graph or on a junction, or another station,
        /// signal, track observer or edge point stands within 0.75 of it. Its cost is kept and
        /// charged once it binds.
        InvalidTarget,
    }

    impl std::fmt::Display for RefreshError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::Unavailable => write!(f, "the railway or the block can't be read now"),
                Self::NotRegistered => write!(f, "the block is not a registered edge point"),
                Self::InvalidTarget => write!(f, "the edge point stands on no track"),
            }
        }
    }

    impl std::error::Error for RefreshError {}

    /// What an edge point costs a route search that crosses it. A cost on an edge point goes
    /// beyond Create, whose searches charge only for stations, signals and other trains: this API
    /// adds addon points' costs to them.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[non_exhaustive]
    pub struct PointSpec {
        /// Added to the route's penalty each time a search runs over the point, as Create adds a
        /// station's 50 or a red signal's 25. Penalties add up saturating at `i32::MAX`, so
        /// anything from `i32::MAX` up costs the most a route can. 0 costs nothing: a point that
        /// switches often should answer 0 rather than `None` (see [`refresh`]).
        pub penalty: u32,
        /// `true`: only routes running the way the point's target faces pay (the way the player
        /// looked when picking it, as a signal's); `false`: routes either way pay.
        pub directional: bool,
    }

    impl PointSpec {
        /// A cost of `penalty`, paid one way (`directional`) or both.
        pub const fn new(penalty: u32, directional: bool) -> Self {
            Self {
                penalty,
                directional,
            }
        }
    }

    /// What an edge point's callback is asked from: its block state, the state's properties and
    /// its block entity's data.
    #[non_exhaustive]
    pub struct PointQuery<'a> {
        pub state: BlockState,
        /// The state's properties, as `("enabled", "true")`.
        pub properties: &'a [(&'a str, &'a str)],
        /// The block entity's data, empty when there is none yet (the first ask after a
        /// placement may come before the block entity holds its data).
        pub data: &'a Compound,
    }

    impl<'a> PointQuery<'a> {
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

        /// The value of property `name` (`"true"` for `enabled`), `None` for a property the
        /// state doesn't have.
        pub fn property(&self, name: &str) -> Option<&'a str> {
            self.properties
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| *v)
        }
    }

    /// What the block's state and its block entity's data ([`PointQuery`]) make it: an edge point
    /// with its cost, or `None` for no edge point now (no mark, no cost). Asked on the server
    /// thread when the block entity loads, when the block is placed or its state changes, when a
    /// structure puts its data back, and on [`refresh`]; never by a route search. The first ask
    /// after a placement may come with empty data. It must be pure and quick, and must not
    /// change the world or call Create's API. If it panics it is dropped ([`crate::api`]): its
    /// blocks are then no edge points.
    pub type PointFn = fn(&PointQuery<'_>) -> Option<PointSpec>;

    /// Registers `block`, whose block entity type is `kind`, as an edge point whose cost `point`
    /// gives. Call it at registration, on both sides, after declaring the block and `kind`.
    ///
    /// The block stands on the track as a track observer does: on the track picked in its block
    /// entity data (Create's `TargetTrack`, `TargetDirection` and, on a curve, `Bezier`, as a
    /// targeting item writes them) or, with none, on the straight track beside it. It binds only
    /// where a track observer could be picked: not on a junction, nor within 0.75 of a station,
    /// signal, track observer or other edge point (one bound before keeps its place; of the new,
    /// the first in order of position wins).
    ///
    /// Like Create's edge points, a point stays on the railway's graph while its chunk is
    /// unloaded and is saved with the railway (its block's id, its cost, and whether it was
    /// bound); a world read back without the block registered leaves its point out. A point bound
    /// keeps its place: one placed later within 0.75 of it is refused, as in Create the first
    /// point there stays. A structure (a bearing, a train) turns its pick with it.
    ///
    /// Blocks sharing one block entity type may each register, with their own callback; Create's
    /// part is attached to the type once. A block already registered is refused
    /// ([`RegisterError::Duplicate`]): the first callback stays. [`RegisterError`] says what else
    /// is refused; nothing panics.
    ///
    /// ```ignore
    /// fn anchor(q: &PointQuery<'_>) -> Option<PointSpec> {
    ///     // Off: free, but kept on the track (`None` and back would build the graph again).
    ///     let penalty = if q.property("enabled") == Some("false") { 0 } else { 400 };
    ///     Some(PointSpec::new(penalty, false))
    /// }
    /// let kind = r
    ///     .block_entity_type("mymod:penalty_anchor")
    ///     .blocks(&["mymod:penalty_anchor"])
    ///     .build();
    /// create::api::trains::points::register_point(r, "mymod:penalty_anchor", &kind, anchor)?;
    /// ```
    pub fn register_point(
        r: &mut dyn Registrar,
        block: &str,
        kind: &BlockEntityTypeKey,
        point: PointFn,
    ) -> Result<(), RegisterError> {
        crate::glue::trains::points::register(r, block, kind, point)
    }

    /// Asks the registered block at `pos` of `level` for its cost again, after something other
    /// than its state changed it (its block entity's data). A new cost changes the bound point
    /// in place: trains already on their way keep their path, and the next route search pays the
    /// new cost. A new pick in its data, or a block newly made an edge point, binds before this
    /// returns (the graph is built again, and trains on their way look for their path again, as
    /// for any change of track). `None` from the callback takes the point off at once. A state
    /// change needs no call.
    ///
    /// A new cost alone is cheap (microseconds, nothing built again), but a point coming or going
    /// (`None` to `Some` or back) builds the whole railway graph again (some 12 to 17 ms with
    /// about 8000 tracks on one machine): a point that switches often should answer
    /// `PointSpec::new(0, ..)` when off rather than `None`.
    ///
    /// `Ok` when the callback's answer is in place: a bound point with its cost, or none. Errors
    /// as [`RefreshError`] says.
    pub fn refresh(
        host: &dyn ServerHost,
        level: LevelRef,
        pos: [i32; 3],
    ) -> Result<(), RefreshError> {
        crate::glue::trains::points::refresh(host, level, pos)
    }

    /// Whether the edge point at `pos` of `level` stands on the track, as the railway's graph was
    /// last built (Create builds it again at the railway's next tick after a change, with or
    /// without trains, and in [`refresh`]): `Some(true)` for a bound point, `Some(false)` for no registered block there,
    /// a callback that answered `None`, or a point on no track. `None` while the railway can't be
    /// read (as [`RefreshError::Unavailable`]) or the level isn't open. Asks no callback.
    pub fn bound(level: LevelRef, pos: [i32; 3]) -> Option<bool> {
        crate::glue::trains::points::bound(level, pos)
    }

    /// The train over the edge point at `pos` of `level` (`TrackObserver.getCurrentTrain`), as a
    /// track observer knows it: from when its first wheels reach the point until 3 ticks after its
    /// last left it, whichever way it runs and wherever it stops. A train taken apart there is
    /// known for those 3 ticks too, though [`trains`](super::trains) no longer lists it.
    ///
    /// Server thread only. `None` without a train, for a block that is no bound point ([`bound`]),
    /// on a client, and while the railway can't be read or Create is in the middle of a change, as
    /// in some of its callbacks. Nothing tells of a change: ask it each tick, as `TrackObserverBlockEntity.tick` does, to give a redstone signal while a train
    /// passes.
    pub fn train_over(level: LevelRef, pos: [i32; 3]) -> Option<super::TrainKey> {
        crate::glue::trains::points::train_over(level, pos).map(super::TrainKey)
    }
}

/// What Create's train signals show (`SignalBlockEntity.getState`), for a block that follows one,
/// as a semaphore does.
pub mod signals {
    use crate::platform::{ClientHost, LevelRef};
    use create_engine::trains::SignalState;

    /// A signal's state (`SignalBlockEntity.SignalState`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    #[non_exhaustive]
    pub enum State {
        /// The section beyond is taken or reserved, or redstone holds the signal.
        Red,
        /// A cross signal some of whose signals ahead are free, not all.
        Yellow,
        /// The section beyond is free.
        Green,
        /// The signal stands on no track, or both its sides lead into one section: its red lamp
        /// blinks.
        Invalid,
    }

    impl State {
        fn of(state: SignalState) -> Self {
            match state {
                SignalState::Red => Self::Red,
                SignalState::Yellow => Self::Yellow,
                SignalState::Green => Self::Green,
                SignalState::Invalid => Self::Invalid,
            }
        }

        /// Whether the red lamp is lit at `render_time`, in ticks (`isRedLight`): always when
        /// red, 3 ticks in 40 when invalid. A renderer passes its draw's `animation_time`, the
        /// clock Create's own lamp blinks by.
        pub fn is_red_light(self, render_time: f64) -> bool {
            let state = match self {
                Self::Red => SignalState::Red,
                Self::Invalid => SignalState::Invalid,
                Self::Yellow | Self::Green => return false,
            };
            state.red_light_at(render_time)
        }
    }

    /// The state Create's train signal at `pos` shows, for the track on the signal's own side. It
    /// changes in the railway's tick, and nothing tells of it: a block that follows a signal asks
    /// again each tick, as Java's does with the block entity.
    ///
    /// Server thread only; a client always gets `None`, a goggles callback in single player too:
    /// it asks [`client_state`]. `None` for a position without a train signal, and as for
    /// [`stations`](super::stations). It answers for a signal in an unloaded chunk as well, for the
    /// railway runs on there.
    pub fn state(level: LevelRef, pos: [i32; 3]) -> Option<State> {
        crate::glue::trains::signal_state(level, pos).map(State::of)
    }

    /// [`state`] on a client, from what the signal's block entity was last sent, for a renderer.
    /// `None` for a position without a train signal, or one not in a loaded chunk. It follows
    /// [`state`] a tick or two later, and one just placed is `Invalid` until then.
    pub fn client_state(host: &dyn ClientHost, level: LevelRef, pos: [i32; 3]) -> Option<State> {
        crate::glue::trains::client_signal_state(host, level, pos).map(State::of)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_state_is_creates_and_an_invalid_ones_red_lamp_blinks() {
            use SignalState::*;
            let all = [Red, Yellow, Green, Invalid].map(State::of);
            let named = [State::Red, State::Yellow, State::Green, State::Invalid];
            assert_eq!(all, named);
            assert_eq!(
                named.map(|s| s.is_red_light(1.0)),
                [true, false, false, true]
            );
            let lit = |s: State| [0.0, 2.9, 3.0, 39.0, 41.0].map(|t| s.is_red_light(t));
            assert_eq!(lit(State::of(SignalState::Red)), [true; 5]);
            let blinks = [true, true, false, false, true];
            assert_eq!(lit(State::of(SignalState::Invalid)), blinks);
            assert_eq!(lit(State::of(SignalState::Yellow)), [false; 5]);
            assert_eq!(lit(State::of(SignalState::Green)), [false; 5]);
        }
    }
}

/// Another mod's bogey blocks and bogey styles (`AbstractBogeyBlock`, `BogeyStyle`,
/// `BogeySizes`, `AbstractBogeyBlockEntity`'s `BogeyData`): blocks a station assembles into a
/// train as it does Create's bogeys, each with its own wheel radius and wheel point spacing, and
/// styles mapping each size to the block drawn for it. A moving carriage draws such a bogey as its
/// selected block's own model, rigid at the bogey's pose, unless its style has a renderer
/// ([`register_renderer`](bogeys::register_renderer)). See `docs/addon-bogeys.md`.
///
/// Register bogeys and styles at registration, on both sides; a block needs its bogey registered
/// before a style names it, its default style may come later. Every read is of what was
/// registered; none panics.
pub mod bogeys {
    use crate::platform::{
        BlockEntityDrawContext, BlockEntityTypeKey, Compound, ParticleOptions, Registrar, Text,
    };

    /// The key of a bogey block entity's data holding its style and any data of its own
    /// (`AbstractBogeyBlockEntity.BOGEY_DATA_KEY`).
    pub const BOGEY_DATA_KEY: &str = "BogeyData";

    /// The key of the style's id in [`BOGEY_DATA_KEY`]'s compound
    /// (`AbstractBogeyBlockEntity.BOGEY_STYLE_KEY`).
    pub const BOGEY_STYLE_KEY: &str = "BogeyStyle";

    /// The smallest wheel radius or wheel point spacing a bogey may have, in blocks: a pixel.
    pub const MIN_GEOMETRY: f64 = create_engine::trains::MIN_WHEEL_GEOMETRY;

    /// The largest wheel radius a bogey may have, in blocks.
    pub const MAX_RADIUS: f64 = create_engine::trains::MAX_WHEEL_RADIUS;

    /// The largest wheel point spacing a bogey may have, in blocks.
    pub const MAX_SPACING: f64 = create_engine::trains::MAX_WHEEL_SPACING;

    /// A bogey's size (`BogeySizes`): which of a style's blocks it is. A block has one size: the
    /// one its default style names it under.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    #[non_exhaustive]
    pub enum Size {
        Small,
        Large,
    }

    /// What a bogey block is physically (`AbstractBogeyBlock.getWheelRadius`,
    /// `getWheelPointSpacing`, `getDefaultStyle`): its wheels' radius and the spacing of its two
    /// wheel points on the track, in blocks, and the style a placed one takes when its block
    /// entity names none.
    #[derive(Clone, Debug, PartialEq)]
    #[non_exhaustive]
    pub struct Geometry {
        /// The wheels' radius: how far they turn for a block run. Create's small bogey's is
        /// 6.5/16, its large one's 12.5/16.
        pub radius: f64,
        /// How far apart the bogey's two wheel points stand on the track; Create's are 2.
        pub spacing: f64,
        /// The id of its default style, which may be registered after the bogey.
        pub default_style: String,
        /// How far up from its anchor on the track, and out from it along the train, the coupling
        /// to the next carriage hangs (`getConnectorAnchorOffset`), in blocks; Create's are 7/32
        /// and 1.
        pub coupling: [f64; 2],
        /// Whether a carriage may stand on it alone (`allowsSingleBogeyCarriage`).
        pub single: bool,
        /// The track it runs on in any style that names none of its own; Create's own type alone
        /// unless [`Geometry::with_tracks`] says otherwise.
        pub tracks: TrackTypes,
        /// The track it runs on in the style of each id (`getTrackType` is asked of the block with
        /// the style), over what [`Style::tracks`] says for every block of that style.
        pub style_tracks: Vec<(String, TrackTypes)>,
    }

    /// The types of track a bogey runs on (`AbstractBogeyBlock.getTrackType`,
    /// `getValidPathfindingTypes`), each as a material names it
    /// ([`Material::with_track_type`](super::track::Material::with_track_type)) or
    /// [`STANDARD_TRACK_TYPE`](super::track::STANDARD_TRACK_TYPE).
    #[derive(Clone, Debug, PartialEq, Eq)]
    #[non_exhaustive]
    pub struct TrackTypes {
        /// The type under its wheels (`getTrackType`): on any other its train stops, as at the end
        /// of a track, but on those of [`TrackTypes::also`].
        pub on: String,
        /// Further types it runs on as well, as a Java bogey does by overriding
        /// `isOnIncompatibleTrack`; none unless [`TrackTypes::with_also`] names some.
        pub also: Vec<String>,
        /// The types a train with this bogey looks for its way over. It takes those every one of
        /// its bogeys names, and finds no way when there is none.
        pub routes: Vec<String>,
    }

    impl TrackTypes {
        /// Track of type `on`, which is also the one its train looks for its way over.
        pub fn new(on: impl Into<String>) -> Self {
            let on = on.into();
            Self {
                routes: vec![on.clone()],
                also: Vec::new(),
                on,
            }
        }

        /// These with `also`, further types it runs on. As in Java that alone doesn't make its train
        /// look for a way over them: name them in [`TrackTypes::with_routes`] too. Without, a train
        /// gets there by hand only.
        pub fn with_also(mut self, also: Vec<String>) -> Self {
            self.also = also;
            self
        }

        /// These with the types its train looks for its way over, in place of the one it runs on.
        /// A way over a type that is neither [`TrackTypes::on`] nor in [`TrackTypes::also`] is found,
        /// but the train stops there.
        pub fn with_routes(mut self, routes: Vec<String>) -> Self {
            self.routes = routes;
            self
        }
    }

    impl Default for TrackTypes {
        fn default() -> Self {
            Self::new(super::track::STANDARD_TRACK_TYPE)
        }
    }

    impl Geometry {
        /// Wheels of `radius`, wheel points `spacing` apart (blocks), and the style
        /// `default_style`.
        pub fn new(radius: f64, spacing: f64, default_style: impl Into<String>) -> Self {
            Self {
                radius,
                spacing,
                default_style: default_style.into(),
                coupling: [7.0 / 32.0, 1.0],
                single: true,
                tracks: TrackTypes::default(),
                style_tracks: Vec::new(),
            }
        }

        /// The coupling to the next carriage hangs `up` over its anchor and `out` along the train
        /// (`getConnectorAnchorOffset`).
        pub fn with_coupling(mut self, up: f64, out: f64) -> Self {
            self.coupling = [up, out];
            self
        }

        /// No carriage may stand on it alone (`allowsSingleBogeyCarriage`): a station refuses to
        /// assemble one, saying so.
        pub fn in_pairs(mut self) -> Self {
            self.single = false;
            self
        }

        /// This geometry on `tracks`.
        pub fn with_tracks(mut self, tracks: TrackTypes) -> Self {
            self.tracks = tracks;
            self
        }

        /// This geometry on `tracks` in the style `style`, whatever the style itself or
        /// [`Geometry::with_tracks`] says; the last one given for a style counts. The style may be
        /// registered after the bogey, and one no mod registers counts as the default one.
        pub fn with_style_tracks(mut self, style: impl Into<String>, tracks: TrackTypes) -> Self {
            let style = style.into();
            self.style_tracks.retain(|(id, _)| *id != style);
            self.style_tracks.push((style, tracks));
            self
        }
    }

    /// A bogey style (`BogeyStyle`): the block drawn for each size it has, and the group of
    /// styles a player cycles it among with the wrench (`BogeyStyle.cycleGroup`).
    #[derive(Clone, Debug, PartialEq)]
    #[non_exhaustive]
    pub struct Style {
        /// Each size it has and its block, one block a size.
        pub blocks: Vec<(Size, String)>,
        /// The id of the group it is cycled in, any mod's: styles in `create:standard` are cycled
        /// with Create's own bogeys.
        pub cycle_group: String,
        /// The sound its wheels make as they roll (`soundEvent`), `create:train2` unless told.
        pub sound: String,
        /// The particle its wheels throw off the track (`contactParticle`), `minecraft:crit` unless
        /// told, and the one of its steam (`smokeParticle`), `minecraft:poof`. Particles without
        /// options, and ones that exist: the game doesn't load with an unknown one. Not looked at
        /// with [`Style::particle_options`].
        pub particles: [String; 2],
        /// The two particles with options, in place of [`Style::particles`].
        pub particle_options: Option<[ParticleOptions; 2]>,
        /// The track a bogey in this style runs on (`getTrackType` is asked with the style);
        /// `None` for its block's own ([`Geometry::tracks`]). A block may name its own for this
        /// style ([`Geometry::style_tracks`]), which then stand.
        pub tracks: Option<TrackTypes>,
        /// What a player is told it is called as a bogey takes it (`displayName`); `None` for
        /// Create's "Unnamed style".
        pub name: Option<Text>,
        /// What a bogey taking it by the wrench gets in its `BogeyData` (`defaultData`), over what
        /// is there: nothing unless told.
        pub default_data: Compound,
    }

    impl Style {
        /// A style of `blocks` (each size and its block) in the cycle group `cycle_group`.
        pub fn new(blocks: Vec<(Size, String)>, cycle_group: impl Into<String>) -> Self {
            Self {
                blocks,
                cycle_group: cycle_group.into(),
                sound: "create:train2".into(),
                particles: ["minecraft:crit".into(), "minecraft:poof".into()],
                particle_options: None,
                tracks: None,
                name: None,
                default_data: Compound::new(),
            }
        }

        /// Its wheels roll with the sound event `id` (`soundEvent`), a loop. A train sounds as one
        /// bogey of its first carriage does.
        pub fn with_sound(mut self, id: impl Into<String>) -> Self {
            self.sound = id.into();
            self
        }

        /// Its wheels throw the particle `contact` off the track and `smoke` as steam
        /// (`contactParticle`, `smokeParticle`), each one without options. The last call of this
        /// and [`Style::with_particle_options`] counts.
        pub fn with_particles(
            mut self,
            contact: impl Into<String>,
            smoke: impl Into<String>,
        ) -> Self {
            self.particles = [contact.into(), smoke.into()];
            self.particle_options = None;
            self
        }

        /// As [`Style::with_particles`], with particles that take options: a dust of the style's
        /// colour, a block's crumbs. Their keys are from `Registrar::particle_key`.
        pub fn with_particle_options(
            mut self,
            contact: ParticleOptions,
            smoke: ParticleOptions,
        ) -> Self {
            self.particle_options = Some([contact, smoke]);
            self
        }

        /// This style called `name` (`displayName`), as a player who gives a bogey it by the wrench
        /// is told.
        pub fn with_name(mut self, name: Text) -> Self {
            self.name = Some(name);
            self
        }

        /// A bogey taking this style by the wrench gets `data` in its `BogeyData` (`defaultData`):
        /// compounds are merged key by key, anything else replaces what was there. A
        /// [`BOGEY_STYLE_KEY`] in it doesn't count.
        pub fn with_default_data(mut self, data: Compound) -> Self {
            self.default_data = data;
            self
        }

        /// This style with its bogeys on `tracks`, whatever their blocks run on.
        pub fn with_tracks(mut self, tracks: TrackTypes) -> Self {
            self.tracks = Some(tracks);
            self
        }

        /// Its block for `size`.
        pub fn block(&self, size: Size) -> Option<&str> {
            self.blocks
                .iter()
                .find(|(s, _)| *s == size)
                .map(|(_, b)| b.as_str())
        }
    }

    /// Why [`register_bogey`] or [`register_style`] refused.
    #[derive(Clone, Debug, PartialEq, Eq)]
    #[non_exhaustive]
    pub enum RegisterError {
        /// Not a `namespace:path` id: the block, the style, a style's block, its cycle group,
        /// the bogey's default style or a track type.
        InvalidId { id: String },
        /// A block, default style, style, style block or track type (but `create:standard`) in
        /// `create:` or `minecraft:`, which addons can't register bogeys or styles in.
        ReservedNamespace { id: String },
        /// Already registered as a bogey, or the style already registered; the first stands.
        Duplicate { id: String },
        /// A radius or spacing not finite, below [`MIN_GEOMETRY`], or over [`MAX_RADIUS`] or
        /// [`MAX_SPACING`], or a coupling not finite or farther than [`MAX_SPACING`].
        InvalidGeometry,
        /// The block, or its block entity type, has another role: it acts as one of Create's
        /// blocks (`create::api::blocks::acts_as`), is Create's own kinetic or bogey type, or is
        /// already registered for another addon role (a kinetic part or forwarder, a Redstone
        /// Link, a processing block, a spout target, a rope pulley or its parts, a pole, a
        /// bracket, an edge point, a track material).
        InvalidBlock { id: String },
        /// A style naming no block, a size twice, or one block under two sizes.
        InvalidStyle { id: String },
        /// A style names a block not registered as a bogey (register the bogey first).
        UnknownBlock { id: String },
        /// A renderer for a style that isn't registered or has no such size.
        UnknownStyle { id: String },
        /// [`register_placed_renderer`] for a block entity type no registered bogey has.
        UnknownType,
    }

    impl std::fmt::Display for RegisterError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::InvalidId { id } => write!(f, "`{id}` is not a namespaced id"),
                Self::ReservedNamespace { id } => write!(
                    f,
                    "`{id}` is in a namespace another mod can't register bogeys or styles in"
                ),
                Self::Duplicate { id } => write!(f, "`{id}` is already registered"),
                Self::InvalidGeometry => write!(
                    f,
                    "a bogey's wheel radius and spacing must be finite, at least {MIN_GEOMETRY} \
                     and at most {MAX_RADIUS} and {MAX_SPACING} blocks, and its coupling finite \
                     and at most {MAX_SPACING} blocks away"
                ),
                Self::InvalidBlock { id } => write!(
                    f,
                    "`{id}` or its block entity type can't be a bogey: it acts as one of \
                     Create's blocks or has another addon role"
                ),
                Self::InvalidStyle { id } => write!(
                    f,
                    "style `{id}` must name one block for each size it has, each size once"
                ),
                Self::UnknownBlock { id } => write!(f, "`{id}` is not a registered bogey"),
                Self::UnknownStyle { id } => {
                    write!(f, "`{id}` is not a registered style with that size")
                }
                Self::UnknownType => {
                    write!(f, "the block entity type is no registered bogey's")
                }
            }
        }
    }

    impl std::error::Error for RegisterError {}

    /// A bogey as a [`BogeyRenderFn`] draws it.
    #[derive(Clone, Copy, Debug)]
    #[non_exhaustive]
    pub struct BogeyRender<'a> {
        /// How far its wheels have turned, in degrees (`wheelAngle`), by the wheel radius of the
        /// placed bogey; 0 for one placed in the world.
        pub wheel_angle: f32,
        /// Whether it is a moving carriage's (`inContraption`), not one placed in the world, which
        /// is drawn so with [`register_placed_renderer`].
        pub in_contraption: bool,
        /// Its `BogeyData`: a placed one's as it is, a carriage's as the train was assembled, empty
        /// when it takes over 4096 bytes.
        pub data: &'a Compound,
    }

    /// Draws a bogey (`BogeyRenderer.render`) from its anchor in the middle of the track, running
    /// along z: where the wheels' origin of Create's bogey models is. The wheels turn about x by
    /// `wheel_angle`. Called on clients, each frame, for each such bogey. It is told no
    /// host: find the block states or models it draws before, at registration or in a client tick.
    pub type BogeyRenderFn = fn(&mut dyn BlockEntityDrawContext, &BogeyRender<'_>);

    /// Registers `block`, whose block entity type is `kind`, as a bogey of `geometry`
    /// (`AbstractBogeyBlock`). Call it at registration, on both sides, after declaring the block
    /// and `kind`.
    ///
    /// A station's assembly takes the block standing on its assembly track as a bogey once it
    /// resolves ([`can_assemble`]): its default style is registered and names it under one size,
    /// every style naming it names it under that size, and every block of its default style
    /// resolves as well; one that doesn't is refused, the station saying it can't move it. The
    /// placed block rides, gives the train its geometry and lands back when the train is taken
    /// apart (`CarriageBogey.type`). The style its block entity's `BogeyData` names
    /// (`BogeyStyle`), else its default style, only picks what is drawn: the style's block for its
    /// size, with the properties the two blocks share (`axis`, `waterlogged`, ...) as placed. A
    /// style that isn't registered is kept as it is and draws the placed block. A train keeps the
    /// whole `BogeyData` and writes it back into the block entity when it is taken apart. A
    /// bogey whose state has an `axis` of `x` or `z` holds the blocks at its axle's ends in a
    /// structure.
    ///
    /// Create's wrench gives a placed bogey the next style of its cycle group
    /// (`AbstractBogeyBlock.useItemOn`), and a click by a station's assembly track its style's next
    /// size (`getNextSize`). A block part of the mod's own that takes the wrench before that
    /// (`use_item_on`) must be registered on the block before this call.
    ///
    /// Refused, as [`RegisterError`] says: an id that isn't namespaced, a block or default style
    /// in `create:` or `minecraft:` (Create's own bogeys are its own), a block registered already,
    /// bad geometry, and a block or block entity type with another role.
    ///
    /// ```ignore
    /// let kind = r.block_entity_type("mymod:bogey").blocks(&["mymod:wide_bogey"]).build();
    /// bogeys::register_bogey(r, "mymod:wide_bogey", &kind, Geometry::new(0.5, 3.0, "mymod:wide"))?;
    /// bogeys::register_style(
    ///     r,
    ///     "mymod:wide",
    ///     Style::new(vec![(Size::Large, "mymod:wide_bogey".into())], "mymod:standard"),
    /// )?;
    /// ```
    pub fn register_bogey(
        r: &mut dyn Registrar,
        block: &str,
        kind: &BlockEntityTypeKey,
        geometry: Geometry,
    ) -> Result<(), RegisterError> {
        crate::glue::trains::bogeys::register_bogey(r, block, kind, geometry)
    }

    /// Registers the style `style_id` (`BogeyStyle`): its block for each size, each a bogey
    /// registered already, and its cycle group. Call it at registration, on both sides, after
    /// the bogeys it names. Refused, as [`RegisterError`] says: an id that isn't namespaced, a
    /// style or block in `create:` or `minecraft:`, a style registered already, a style naming no
    /// block, a size twice or a block twice, and a block that isn't a registered bogey.
    ///
    /// Whether the sizes agree with the blocks' own (each block's size is the one its default
    /// style names it under) is known only once every mod registered: a style naming a block
    /// under another size disables that block and every style naming it ([`can_assemble`]), with
    /// a line in the log.
    pub fn register_style(
        r: &mut dyn Registrar,
        style_id: &str,
        style: Style,
    ) -> Result<(), RegisterError> {
        crate::glue::trains::bogeys::register_style(r, style_id, style)
    }

    /// Draws the bogeys of style `style_id` and `size` on moving carriages with `render`
    /// (`BogeyStyle.Builder.size`'s renderer) in place of the style's block's own model, which
    /// doesn't turn its wheels, and placed ones too with [`register_placed_renderer`]. A bogey
    /// whose style isn't registered is drawn as its block's default style. Call it at registration, after the style's; a server ignores it.
    ///
    /// Refused: a style that isn't registered or has no block of that size, and one with a renderer
    /// for it already. If it panics it is dropped ([`crate::api`]) and the block's model is drawn.
    pub fn register_renderer(
        r: &mut dyn Registrar,
        style_id: &str,
        size: Size,
        render: BogeyRenderFn,
    ) -> Result<(), RegisterError> {
        let _ = r;
        crate::glue::trains::bogeys::register_renderer(style_id, size, render)
    }

    /// Has the placed bogeys of block entity type `kind` drawn by their styles' renderers
    /// ([`register_renderer`]), as a Java mod does by giving its bogey's block entity type Create's
    /// `BogeyBlockEntityRenderer`: turned to their track, wheels at rest. Beside the block's own
    /// model, so a block drawn this way alone needs an empty one. A style without a renderer for
    /// the bogey's size adds nothing. Clients are sent the block entity's `BogeyData`; a part of
    /// the mod's own that gives an update tag (`block_entity_update_tag`), registered on the type
    /// before, answers in its place and has to give that too. Call it at registration, after the
    /// bogeys', on both sides: it is the server that sends the data.
    ///
    /// Refused: a type no registered bogey has, and one given already.
    pub fn register_placed_renderer(
        r: &mut dyn Registrar,
        kind: &BlockEntityTypeKey,
    ) -> Result<(), RegisterError> {
        crate::glue::trains::bogey_placed::register_placed_renderer(r, kind)
    }

    /// The geometry `block` was registered with, `None` for a block that isn't a bogey.
    pub fn geometry_of(block: &str) -> Option<Geometry> {
        crate::glue::trains::bogeys::geometry_of(block)
    }

    /// The style registered as `style_id`.
    pub fn style_of(style_id: &str) -> Option<Style> {
        crate::glue::trains::bogeys::style_of(style_id)
    }

    /// The block style `style_id` has for `size` (`BogeyStyle.getBlockForSize`), as registered.
    pub fn block_for(style_id: &str, size: Size) -> Option<String> {
        style_of(style_id).and_then(|s| s.block(size).map(str::to_owned))
    }

    /// The style after `current` in the cycle group `cycle_group`, in order of registration and
    /// round to the first again (`BogeyStyle.getNextStyle`'s order); the group's first when
    /// `current` isn't in it; `None` for a group no style is in. Create's own
    /// style isn't among them: the wrench takes it as the first of `create:standard`.
    pub fn next_style(cycle_group: &str, current: &str) -> Option<String> {
        crate::glue::trains::bogeys::next_style(cycle_group, current)
    }

    /// Whether a station assembles `block` into a train as a bogey: it is registered, its default
    /// style is registered and names it under one size, no style names it under another, and
    /// every block of its default style resolves too. Such a block's model is what a moving
    /// carriage draws for a bogey whose style names it. False for Create's own bogeys, which are
    /// not another mod's.
    pub fn can_assemble(block: &str) -> bool {
        crate::glue::trains::bogeys::can_assemble(block)
    }
}

/// Another mod's track materials (`TrackMaterial`): a block that places, joins and curves as
/// Create's `create:track`, with the item that lays and refunds it and the material id saved on
/// its curves. A curve takes the material of the stack that laid it, at both ends; stock track
/// is `create:andesite`. A curve whose material is unknown or inactive keeps its id in saves and
/// otherwise works as Create's own track (`TrackMaterial.deserialize` falls back to andesite):
/// trains cross it, Create's pieces draw it and it drops and refunds Create's track. See
/// `docs/addon-track-materials.md`.
///
/// Register materials at registration, on both sides; every read is of what was registered or
/// loaded, none panics.
pub mod track {
    use crate::platform::{BlockEntityTypeKey, LevelRef, Registrar, ServerHost};

    /// The type of Create's own track, and of a material that names none (`TrackType.STANDARD`).
    pub const STANDARD_TRACK_TYPE: &str = create_engine::track::STANDARD_TRACK_TYPE;

    /// A track material's block, placing/refund item, track type and, optionally, the blocks
    /// drawn for its curves' pieces (`TrackMaterial`, its `TrackModelHolder`).
    #[derive(Clone, Debug, PartialEq, Eq)]
    #[non_exhaustive]
    pub struct Material {
        /// Block id of the material's track block (`mymod:copper_track`). Its states must be
        /// Create's track states: `shape`, `turn` and `waterlogged` with all their values.
        pub block: String,
        /// Item id that places the block and is charged and refunded for a curve of this
        /// material (`mymod:copper_track`).
        pub item: String,
        /// Block whose default state's model is drawn for each sleeper of a curve of this
        /// material, posed as Create's `part_track_tie` (`TrackModelHolder.tie`). `None`, or a
        /// block that is not in the game or is air, draws Create's own tie. The block needs an
        /// ordinary, non-empty block model: one that is empty (a barrier) draws nothing.
        pub tie: Option<String>,
        /// Block drawn for each segment of a curve's left rail, as Create's
        /// `part_track_segment_left` (`TrackModelHolder.segment_left`); Create's own when `None`
        /// or unusable.
        pub left_rail: Option<String>,
        /// Block drawn for each segment of a curve's right rail, as Create's
        /// `part_track_segment_right` (`TrackModelHolder.segment_right`); Create's own when
        /// `None` or unusable.
        pub right_rail: Option<String>,
        /// The id of its type (`TrackMaterial.trackType`), which bogeys name to run on it
        /// ([`TrackTypes`](super::bogeys::TrackTypes)). Only that: the track's shape, its curves
        /// and its models are Create's whatever the type.
        pub track_type: String,
    }

    impl Material {
        /// A material whose block is `block` and whose placing and refund item is `item`; its
        /// curves draw Create's own tie and rails.
        pub fn new(block: impl Into<String>, item: impl Into<String>) -> Self {
            Self {
                block: block.into(),
                item: item.into(),
                tie: None,
                left_rail: None,
                right_rail: None,
                track_type: STANDARD_TRACK_TYPE.to_owned(),
            }
        }

        /// This material as track of type `track_type` (`mymod:narrow`), which only bogeys that
        /// name it run on: Create's own, and those that don't, stop on it and find no way over it.
        pub fn with_track_type(mut self, track_type: impl Into<String>) -> Self {
            self.track_type = track_type.into();
            self
        }

        /// This material with its curves drawn from the blocks `tie`, `left_rail` and
        /// `right_rail` (`mymod:copper_tie`, ...): each block's default state's model is drawn
        /// where Create draws its own piece's partial model (which faces south), stretched and
        /// turned along the curve as that piece is. A block that is not in the game, or is air,
        /// draws Create's own piece instead. Each block needs an ordinary, non-empty block model:
        /// the mod API does not say when a model is empty, so a barrier or structure void draws
        /// nothing and a chest or water leaves its piece out.
        pub fn with_curve_models(
            mut self,
            tie: impl Into<String>,
            left_rail: impl Into<String>,
            right_rail: impl Into<String>,
        ) -> Self {
            self.tie = Some(tie.into());
            self.left_rail = Some(left_rail.into());
            self.right_rail = Some(right_rail.into());
            self
        }
    }

    /// Why [`register_material`] refused a material. The existence and state-mapping reasons
    /// ([`RegisterError::UnknownBlock`], [`RegisterError::UnknownItem`],
    /// [`RegisterError::IncompatibleState`]) are known only when a world opens: the block or
    /// item is not in that game, or the block lacks Create's track states. The material then
    /// stays inactive, with a diagnostic logged once: its block is not a track and its item
    /// places nothing, while its curves work as Create's own track and keep its id. A curve
    /// model block that is not in the game or is air is no refusal: Create's own piece is drawn
    /// for it, with a diagnostic logged once.
    #[derive(Clone, Debug, PartialEq, Eq)]
    #[non_exhaustive]
    pub enum RegisterError {
        /// The material id, block or item id, track type or a curve model block id is not a
        /// `namespace:path` id, or the material id is longer than a curve keeps
        /// (1024 bytes, `create_engine::track::MATERIAL_MAX`).
        InvalidId { id: String },
        /// The material id, block or item id, or a track type but `create:standard`, is in
        /// `create:` or `minecraft:`, which addons can't register track materials in.
        ReservedNamespace { id: String },
        /// The material id, block or item is registered already; or the block or its block
        /// entity type already has another Create role (an addon acting as one of Create's
        /// blocks, a kinetic part or forwarder, a Redstone Link, a processing block, a spout
        /// target, a rope pulley or its parts, a pole, a bracket, an edge point or a bogey).
        /// The first registration stands.
        Duplicate { id: String },
        /// The material's block is not in the game. Logged when a world opens.
        UnknownBlock { id: String },
        /// The material's item is not in the game. Logged when a world opens.
        UnknownItem { id: String },
        /// The material cannot act as Create's track material: its item does not place its
        /// block, its block lacks one of Create's track properties (`shape`, `turn`,
        /// `waterlogged`) or one of their values (checked both ways), or Create's blocks are not
        /// in this game. Logged when a world opens.
        IncompatibleState { id: String },
    }

    impl std::fmt::Display for RegisterError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::InvalidId { id } => write!(f, "`{id}` is not a namespaced id"),
                Self::ReservedNamespace { id } => write!(
                    f,
                    "`{id}` is in a namespace another mod can't register track materials in"
                ),
                Self::Duplicate { id } => write!(
                    f,
                    "`{id}` is already registered as a track material, block, item or with another Create role"
                ),
                Self::UnknownBlock { id } => {
                    write!(f, "track material block `{id}` is not in this game")
                }
                Self::UnknownItem { id } => {
                    write!(f, "track material item `{id}` is not in this game")
                }
                Self::IncompatibleState { id } => write!(
                    f,
                    "`{id}` cannot act as create:track: its item does not place it or it lacks standard track shape, turn or waterlogged states"
                ),
            }
        }
    }

    impl std::error::Error for RegisterError {}

    /// Registers `material` under the id `id` (`mymod:copper`), whose block's block entity type
    /// is `kind` (`TrackMaterial`). Call it at registration, on both sides, after declaring the
    /// block, its item and `kind`.
    ///
    /// The block acts as Create's `create:track` (`TrackMaterial`): its states are checked when a
    /// world opens to have Create's `shape`, `turn` and `waterlogged` properties and every value
    /// Create's track takes; the item lays, selects and joins track as Create's track item does,
    /// and `kind` keeps the track's curves and bound portal. A curved track takes the material
    /// id of the stack that laid it (`Material.item`) at both ends, whichever end is picked up
    /// or wrenched; the curve costs, drops and refunds that material's item and draws its
    /// curve model blocks ([`Material::with_curve_models`]) where Create draws its own tie and
    /// rails. A curve of a material that is unknown or inactive in a world keeps its id and
    /// works as Create's own: crossed, drawn with Create's pieces, paid and refunded in
    /// `create:track`.
    ///
    /// Refused synchronously, as [`RegisterError`] says: malformed ids (curve model blocks
    /// included), ids in `create:` or `minecraft:` (curve model blocks may be any block),
    /// duplicate material, block or item ids, and a block or block entity type with another
    /// Create role. Blocks sharing a block entity type share Create's parts on it.
    ///
    /// ```ignore
    /// let kind = r
    ///     .block_entity_type("mymod:copper_track")
    ///     .blocks(&["mymod:copper_track"])
    ///     .build();
    /// create::api::trains::track::register_material(
    ///     r,
    ///     "mymod:copper",
    ///     &kind,
    ///     Material::new("mymod:copper_track", "mymod:copper_track").with_curve_models(
    ///         "mymod:copper_tie",
    ///         "mymod:copper_rail_left",
    ///         "mymod:copper_rail_right",
    ///     ),
    /// )?;
    /// ```
    pub fn register_material(
        r: &mut dyn Registrar,
        id: &str,
        kind: &BlockEntityTypeKey,
        material: Material,
    ) -> Result<(), RegisterError> {
        crate::glue::trains::track_materials::register(r, id, kind, material)
    }

    /// The material id of the loaded block at `pos` (`create:andesite` for Create's own track,
    /// or the registered active addon material whose block is there), as the block there says,
    /// not as every curve crossing its cell might. Server thread only; `None` when no world is
    /// open, the position isn't loaded, the material is inactive, or the block is no track.
    pub fn material_at(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<String> {
        crate::glue::trains::track_materials::material_at(host, level, pos)
    }
}

/// Detailed read-only views of a train's schedule entries (`Schedule`, `ScheduleEntry`,
/// `ScheduleInstruction`, `ScheduleWaitCondition`).
pub mod schedule {
    use super::*;
    use crate::glue::addon_calls::{Id, Role};
    use create_engine::scroll_input::SHIFT_STEP;
    use std::sync::RwLock;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Why [`register_condition`], [`register_instruction`] or [`register_editor`] refused.
    #[derive(Clone, Debug, PartialEq, Eq)]
    #[non_exhaustive]
    pub enum RegisterError {
        /// Not a `namespace:path` resource location.
        InvalidId { id: String },
        /// In `create:` or `minecraft:`, which addons can't register parts in.
        ReservedNamespace { id: String },
        /// An [`Editor`] with an input the schedule's editor can't show: no key, no width or
        /// wider than [`MAX_INPUT`], no values or options to choose from, another's key, or a
        /// second text box.
        InvalidInputs { id: String },
    }

    impl std::fmt::Display for RegisterError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::InvalidId { id } => write!(f, "`{id}` is not a namespaced id"),
                Self::ReservedNamespace { id } => write!(
                    f,
                    "`{id}` is in a namespace another mod can't register schedule parts in"
                ),
                Self::InvalidInputs { id } => {
                    write!(f, "the editor of `{id}` has an input it can't show")
                }
            }
        }
    }

    impl std::error::Error for RegisterError {}

    /// What a registered wait condition answers for one tick
    /// (`ScheduleWaitCondition.tickCompletion`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[non_exhaustive]
    pub enum Wait {
        /// Not met yet (`false`): the train stays, and the condition's elapsed ticks grow by one,
        /// saturating.
        Pending,
        /// Met (`true`): its column moves on to the next condition, whose timer starts at zero.
        Complete,
    }

    /// What a registered [`ConditionFn`] is told of the train waiting on it (the `Level` and
    /// `Train` given to `ScheduleWaitCondition.tickCompletion`). Its fields are copies, and what its
    /// methods read of the cargo is copied too: nothing in it changes the railway.
    #[non_exhaustive]
    pub struct ConditionContext<'a> {
        /// The train's live id, as [`Train::id`] (reassigned on reload).
        pub train_id: u32,
        /// The train's durable key, as [`Train::key`]: key saved addon state by it.
        pub key: TrainKey,
        /// Index of the schedule entry being waited at (`ScheduleRuntime.currentEntry`).
        pub entry: usize,
        /// The station the train stands at (`Train.getCurrentStation`), if any.
        pub station: Option<&'a Station>,
        /// The overworld's day time (`Level.getDayTime`, the level the railway ticks with).
        pub day_time: i64,
        /// Ticks this condition has answered [`Wait::Pending`] since its column reached it,
        /// before this evaluation; kept across a pause and a reload.
        pub elapsed_ticks: u32,
        /// Whether the station's position ticks entities in its own level
        /// (`isPositionEntityTicking`), read as Create's `StationUnloadedCondition` reads it,
        /// without loading the chunk. `Some(false)` when the chunk is unloaded or doesn't tick
        /// entities; `None` only when the train stands at no station.
        pub station_entity_ticking: Option<bool>,
        pub(crate) cargo: Cargo<'a>,
    }

    /// What a [`Cargo`] lends the server to.
    pub(crate) type Lent<'f> = &'f mut dyn FnMut(&mut dyn crate::platform::ServerHost);

    /// The carriages of the train a condition or an instruction is asked about.
    #[derive(Clone, Copy)]
    pub(crate) struct Cargo<'a> {
        /// Lends the server to what it is given.
        pub host: &'a (dyn Fn(Lent<'_>) + 'a),
        /// How many there are.
        pub cars: usize,
    }

    impl Cargo<'_> {
        /// What `read` reads through the server, with the world the callback doesn't see.
        pub fn read<T: Default>(
            &self,
            read: impl FnOnce(&mut dyn crate::platform::ServerHost) -> T,
        ) -> T {
            let (mut read, mut out) = (Some(read), T::default());
            (self.host)(&mut |host| {
                if let Some(read) = read.take() {
                    out = crate::glue::world::shown(|| read(host));
                }
            });
            out
        }
    }

    /// A block one of the train's carriages carries ([`ConditionContext::blocks`],
    /// [`StartContext::blocks`]).
    #[derive(Clone, Debug, PartialEq)]
    #[non_exhaustive]
    pub struct CarriedBlock {
        /// The carriage's index, from the front (`Train.carriages`).
        pub carriage: usize,
        /// The block's offset in its carriage (`StructureBlockInfo.pos`).
        pub local: [i32; 3],
        /// Its state now (`StructureBlockInfo.state`).
        pub state: crate::platform::BlockState,
        /// What its block entity holds as it rides (`StructureBlockInfo.nbt`), its type under `id`;
        /// `None` without a block entity, and for each of Create's own blocks: this port keeps
        /// theirs in a form of its own.
        pub data: Option<Compound>,
    }

    impl ConditionContext<'_> {
        /// The blocks named `block` the train's carriages carry (`Contraption.getBlocks` of each
        /// `Train.carriages`), for a condition on what a mod's own blocks hold: the energy in its
        /// accumulators, say. A condition is asked every tick: ask it for the blocks it needs.
        pub fn blocks(&self, block: &str) -> Vec<CarriedBlock> {
            crate::glue::trains::carried_blocks(self.cargo, self.train_id, block)
        }

        /// Every stack in the carriages' storage (`Carriage.storage.getAllItems`), as Create's
        /// `ItemThresholdCondition` counts them.
        pub fn items(&self) -> Vec<crate::platform::ItemStack> {
            crate::glue::trains::carried_stacks(self.cargo, self.train_id)
        }

        /// The fluid in each of the carriages' tanks that isn't empty
        /// (`Carriage.storage.getFluids`), as Create's `FluidThresholdCondition` counts them: not
        /// those of a [storage kind of their own](super::fluids::register_mounted_fluid).
        pub fn fluids(&self) -> Vec<crate::platform::FluidStack> {
            crate::glue::trains::carried_fluids(self.cargo, self.train_id)
        }
    }

    /// Evaluates a registered wait condition with the condition's saved `Data` compound.
    pub type ConditionFn = fn(&ConditionContext<'_>, &Compound) -> Wait;

    static CONDITIONS: RwLock<Vec<(String, ConditionFn)>> = RwLock::new(Vec::new());
    static ANY_CONDITION: AtomicBool = AtomicBool::new(false);

    /// Registers a wait condition callback under `id` (`Schedule.CONDITION_TYPES`), so saved
    /// conditions with that `Id` run instead of pausing their train.
    ///
    /// The callback is asked on the server only, once a tick for each train waiting on it at the
    /// head of a column, while the railway evaluates conditions (`ScheduleRuntime.tickConditions`):
    /// never while the train is paused, travelling, cooling down or on an entry holding an
    /// unregistered part. It must be pure: the railway is closed to it, so reads of this module
    /// answer `None` and only the context tells it of its train, and it may not change the world.
    /// If it panics it is dropped ([`crate::api`]), and trains whose schedule holds `id` pause as
    /// for an unregistered part.
    ///
    /// Re-registering `id` replaces the previous callback. Ids in `create:` or `minecraft:` and
    /// malformed ids are refused.
    pub fn register_condition(id: &str, callback: ConditionFn) -> Result<(), RegisterError> {
        addon_id(id)?;
        let mut list = CONDITIONS.write().unwrap_or_else(|e| e.into_inner());
        list.retain(|(existing, _)| existing != id);
        list.push((id.to_owned(), callback));
        Role::Condition.registered(id);
        ANY_CONDITION.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn addon_id(id: &str) -> Result<(), RegisterError> {
        if !crate::api::is_id(id) {
            return Err(RegisterError::InvalidId { id: id.to_owned() });
        }
        if id.starts_with("create:") || id.starts_with("minecraft:") {
            return Err(RegisterError::ReservedNamespace { id: id.to_owned() });
        }
        Ok(())
    }

    /// The registered parts, as the engine asks for them.
    pub(crate) const KNOWN: s::Known<'static> = s::Known {
        condition: &condition_registered,
        instruction: &instruction_conditions,
    };

    /// What a registered [`InstructionFn`] is told of the train that comes to it (the
    /// `ScheduleRuntime` and `Level` given to `ScheduleInstruction.start`). Copies, as in
    /// [`ConditionContext`], and what its methods read of the cargo is copied too.
    #[non_exhaustive]
    pub struct StartContext<'a> {
        /// The train's live id, as [`Train::id`] (reassigned on reload).
        pub train_id: u32,
        /// The train's durable key, as [`Train::key`]: key saved addon state by it.
        pub key: TrainKey,
        /// Index of the instruction's schedule entry (`ScheduleRuntime.currentEntry`).
        pub entry: usize,
        /// The station the train stands at (`Train.getCurrentStation`), if any.
        pub station: Option<&'a Station>,
        /// Every station (`TrackGraph.getPoints(EdgePointType.STATION)` of each graph), as
        /// [`stations`] lists them.
        pub stations: &'a [Station],
        /// The overworld's day time (`Level.getDayTime`, the level the railway ticks with).
        pub day_time: i64,
        /// The train is on its way and may look for its way again
        /// (`Train.updateNavigationTarget`), as it does every 100 blocks and at cross signals.
        /// It may turn out not to be due yet: the answer is then left unused.
        pub on_the_way: bool,
        pub(crate) cargo: Cargo<'a>,
    }

    impl StartContext<'_> {
        /// The blocks named `block` the train's carriages carry, as [`ConditionContext::blocks`]
        /// gives them.
        pub fn blocks(&self, block: &str) -> Vec<CarriedBlock> {
            crate::glue::trains::carried_blocks(self.cargo, self.train_id, block)
        }

        /// Every stack in the carriages' storage, as [`ConditionContext::items`] gives them.
        pub fn items(&self) -> Vec<crate::platform::ItemStack> {
            crate::glue::trains::carried_stacks(self.cargo, self.train_id)
        }

        /// The fluid in each of the carriages' tanks that isn't empty, as
        /// [`ConditionContext::fluids`] gives them.
        pub fn fluids(&self) -> Vec<crate::platform::FluidStack> {
            crate::glue::trains::carried_fluids(self.cargo, self.train_id)
        }
    }

    /// What a registered instruction does (`ScheduleInstruction.start`).
    #[derive(Clone, Debug, PartialEq, Eq)]
    #[non_exhaustive]
    pub enum Start {
        /// It is done: on to the next entry (`currentEntry++`), as Create's title and throttle
        /// instructions go.
        Next,
        /// It waits: asked again after 40 ticks (`ScheduleRuntime.startCooldown`). Nobody is told, and
        /// it needs no conductor. To have the train's owner told that there is no path, answer
        /// [`Start::TravelTo`] with no station.
        Retry,
        /// To the station cheapest to reach whose name matches this filter (`*` any text), as
        /// `DestinationInstruction` goes.
        Travel(String),
        /// To the one of these stations cheapest to reach (`Navigation.findPathTo`). Those that are
        /// gone, in assembly mode or on another graph are skipped.
        TravelTo(Vec<Station>),
    }

    /// Asked what a registered instruction does, with the instruction's saved `Data` compound.
    pub type InstructionFn = fn(&StartContext<'_>, &Compound) -> Start;

    struct Registered {
        id: String,
        conditions: bool,
        start: InstructionFn,
    }

    static INSTRUCTIONS: RwLock<Vec<Registered>> = RwLock::new(Vec::new());

    /// Registers a schedule instruction under `id` (`Schedule.INSTRUCTION_TYPES`), so entries with
    /// that `Id` run instead of pausing their train.
    ///
    /// `takes_conditions` is `ScheduleInstruction.supportsConditions`: the train waits on the
    /// entry's conditions once it is at the station the instruction sent it to. `start` is asked
    /// on the server only, when the train comes to the entry and again after each
    /// [`Start::Retry`] or failed departure; also on the way ([`StartContext::on_the_way`]).
    /// [`Start::Travel`] and [`Start::TravelTo`] need a conductor, as Create's own do: without one the
    /// owner is told, and it is asked again.
    ///
    /// Call it on both sides, from `Hooks::register`: the schedule's screen shows an entry's
    /// conditions by `takes_conditions`.
    ///
    /// It is asked while the railway is held: reads of this module answer
    /// `None`, and it may not change the world. If it panics it is dropped ([`crate::api`]) and
    /// trains that come to such an entry pause.
    ///
    /// Re-registering `id` replaces the previous callback. Ids in `create:` or `minecraft:` and
    /// malformed ids are refused.
    pub fn register_instruction(
        id: &str,
        takes_conditions: bool,
        start: InstructionFn,
    ) -> Result<(), RegisterError> {
        addon_id(id)?;
        let mut list = INSTRUCTIONS.write().unwrap_or_else(|e| e.into_inner());
        list.retain(|r| r.id != id);
        list.push(Registered {
            id: id.to_owned(),
            conditions: takes_conditions,
            start,
        });
        Role::Instruction.registered(id);
        Ok(())
    }

    fn instruction<T>(id: &str, read: impl Fn(&Registered) -> T) -> Option<T> {
        let list = INSTRUCTIONS.read().unwrap_or_else(|e| e.into_inner());
        list.iter()
            .find(|r| r.id == id && !Role::Instruction.dropped(id))
            .map(read)
    }

    /// Whether the instruction registered as `id` takes conditions; `None` if there is none.
    pub(crate) fn instruction_conditions(id: &str) -> Option<bool> {
        instruction(id, |r| r.conditions)
    }

    pub(crate) fn instruction_fn(id: &str) -> Option<InstructionFn> {
        instruction(id, |r| r.start)
    }

    /// Which of a schedule's parts an [`Editor`] is for.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[non_exhaustive]
    pub enum PartKind {
        /// `Schedule.INSTRUCTION_TYPES`.
        Instruction,
        /// `Schedule.CONDITION_TYPES`.
        Condition,
    }

    impl PartKind {
        /// As in the name's translation.
        pub(crate) fn name(self) -> &'static str {
            match self {
                Self::Instruction => "instruction",
                Self::Condition => "condition",
            }
        }
    }

    /// The width of the editor's line of inputs, in pixels.
    pub const MAX_INPUT: u8 = 121;

    /// The most UTF-16 units a text box takes, as in Create's own parts.
    pub const MAX_TEXT: usize = 256;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum InputKind {
        Number {
            min: i32,
            max: i32,
            step: i32,
            shift_step: i32,
            suffix: &'static str,
        },
        Select(&'static [&'static str]),
        Text,
        Integer,
    }

    /// One input of an [`Editor`]'s line (`ModularGuiLineBuilder`), which writes the part's `Data`
    /// under its key.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Input {
        pub(crate) key: &'static str,
        pub(crate) x: u8,
        pub(crate) width: u8,
        pub(crate) kind: InputKind,
        pub(crate) title: Option<&'static str>,
    }

    impl Input {
        const fn new(key: &'static str, x: u8, width: u8, kind: InputKind) -> Self {
            Self {
                key,
                x,
                width,
                kind,
                title: None,
            }
        }

        /// A number from `min` to `max`, both included, scrolled through and kept as an int
        /// (`addScrollInput`).
        pub const fn number(key: &'static str, x: u8, width: u8, min: i32, max: i32) -> Self {
            let kind = InputKind::Number {
                min,
                max,
                step: 1,
                shift_step: SHIFT_STEP,
                suffix: "",
            };
            Self::new(key, x, width, kind)
        }

        /// One of `options`, kept as its index, an int (`addSelectionScrollInput`). Each is a
        /// translation key of the client's, or the text itself.
        pub const fn select(
            key: &'static str,
            x: u8,
            width: u8,
            options: &'static [&'static str],
        ) -> Self {
            Self::new(key, x, width, InputKind::Select(options))
        }

        /// A text box, kept as a string (`addTextInput`) of up to [`MAX_TEXT`] UTF-16 units. An
        /// editor has one box at most.
        pub const fn text(key: &'static str, x: u8, width: u8) -> Self {
            Self::new(key, x, width, InputKind::Text)
        }

        /// A text box that takes a whole number only, kept as a string as Create keeps it
        /// (`addIntegerTextInput`).
        pub const fn integer(key: &'static str, x: u8, width: u8) -> Self {
            Self::new(key, x, width, InputKind::Integer)
        }

        /// Sets how far a [`number`](Self::number) goes at once (`withStepFunction`), and five
        /// times that with Shift; nothing for the others.
        #[must_use]
        pub const fn with_step(mut self, by: i32) -> Self {
            if let InputKind::Number {
                step, shift_step, ..
            } = &mut self.kind
            {
                *step = by;
                *shift_step = by.saturating_mul(SHIFT_STEP);
            }
            self
        }

        /// Sets how far a [`number`](Self::number) goes at once with Shift, to a multiple of it
        /// (`withShiftStep`); nothing for the others. Call it after
        /// [`with_step`](Self::with_step), which sets it too.
        #[must_use]
        pub const fn with_shift_step(mut self, by: i32) -> Self {
            if let InputKind::Number { shift_step, .. } = &mut self.kind {
                *shift_step = by;
            }
            self
        }

        /// Sets the text after a [`number`](Self::number) (`Label.withSuffix`); nothing for the
        /// others.
        #[must_use]
        pub const fn with_suffix(mut self, suffix: &'static str) -> Self {
            if let InputKind::Number { suffix: text, .. } = &mut self.kind {
                *text = suffix;
            }
            self
        }

        /// Sets the title of its tooltip (`titled`): a translation key, or the text itself.
        #[must_use]
        pub const fn with_title(mut self, title: &'static str) -> Self {
            self.title = Some(title);
            self
        }

        fn shows(&self) -> bool {
            let chosen = match self.kind {
                InputKind::Number {
                    min,
                    max,
                    step,
                    shift_step,
                    ..
                } => min <= max && step > 0 && shift_step > 0,
                InputKind::Select(options) => !options.is_empty(),
                InputKind::Text | InputKind::Integer => true,
            };
            let end = u16::from(self.x) + u16::from(self.width);
            chosen && !self.key.is_empty() && self.width > 0 && end <= u16::from(MAX_INPUT)
        }

        /// Whether the input may have written `value`.
        pub(crate) fn writes(&self, value: &crate::platform::Tag) -> bool {
            use crate::platform::Tag;
            let fits = |s: &str| s.encode_utf16().count() <= MAX_TEXT;
            match (self.kind, value) {
                (InputKind::Number { min, max, .. }, Tag::Int(v)) => (min..=max).contains(v),
                (InputKind::Select(options), Tag::Int(v)) => {
                    usize::try_from(*v).is_ok_and(|v| v < options.len())
                }
                (InputKind::Text, Tag::String(s)) => fits(&s.to_string_lossy()),
                (InputKind::Integer, Tag::String(s)) => {
                    let s = s.to_string_lossy();
                    s.is_empty() || (fits(&s) && s.parse::<i32>().is_ok())
                }
                _ => false,
            }
        }

        fn typed(&self) -> bool {
            matches!(self.kind, InputKind::Text | InputKind::Integer)
        }
    }

    /// Writes the short text a part shows in the schedule from its `Data` (`getSummary`).
    pub type SummaryFn = fn(&Compound) -> crate::platform::Text;

    /// How the schedule's editor shows a part (`IScheduleInput`). The part's name is the
    /// translation `<namespace>.schedule.instruction.<path>` or
    /// `<namespace>.schedule.condition.<path>`, as in Create.
    #[derive(Clone, Default)]
    pub struct Editor {
        pub(crate) inputs: Vec<Input>,
        pub(crate) defaults: Compound,
        pub(crate) icon: Option<&'static str>,
        pub(crate) summary: Option<SummaryFn>,
    }

    impl Editor {
        /// An editor with no inputs, whose part shows its name.
        pub fn new() -> Self {
            Self::default()
        }

        /// Adds an input to the line (`initConfigurationWidgets`).
        #[must_use]
        pub fn with_input(mut self, input: Input) -> Self {
            self.inputs.push(input);
            self
        }

        /// The `Data` of a new part, as Create's constructors fill it in; empty unless set.
        #[must_use]
        pub fn with_defaults(mut self, data: Compound) -> Self {
            self.defaults = data;
            self
        }

        /// The item drawn beside the part (`getSummary`'s and `getSecondLineIcon`'s).
        #[must_use]
        pub fn with_icon(mut self, item: &'static str) -> Self {
            self.icon = Some(item);
            self
        }

        /// The text the part shows in the schedule instead of its name (`getSummary`).
        #[must_use]
        pub fn with_summary(mut self, summary: SummaryFn) -> Self {
            self.summary = Some(summary);
            self
        }
    }

    type Editors = Vec<(PartKind, String, &'static Editor)>;
    static EDITORS: RwLock<Editors> = RwLock::new(Vec::new());

    /// Lets players put the part `id` in a schedule and change it, in the schedule's screen.
    /// Without one, the screen keeps such a part as it is.
    ///
    /// Call it on both sides, from `Hooks::register`: the client shows the editor, and the server
    /// takes a new or changed part only when it has one too, and what the inputs wrote is in their
    /// range. It says nothing of what the part does: [`register_instruction`] and
    /// [`register_condition`] do.
    ///
    /// Registering `id` again replaces its editor.
    pub fn register_editor(kind: PartKind, id: &str, editor: Editor) -> Result<(), RegisterError> {
        addon_id(id)?;
        let boxes = editor.inputs.iter().filter(|i| i.typed()).count();
        let mut keys = std::collections::HashSet::new();
        let shown = |i: &Input| i.shows() && keys.insert(i.key);
        if boxes > 1 || !editor.inputs.iter().all(shown) {
            return Err(RegisterError::InvalidInputs { id: id.to_owned() });
        }
        let mut list = EDITORS.write().unwrap_or_else(|e| e.into_inner());
        // Registered once a game, for as long as it runs.
        let editor: &'static Editor = Box::leak(Box::new(editor));
        match list.iter_mut().find(|(k, i, _)| *k == kind && i == id) {
            Some(known) => known.2 = editor,
            None => list.push((kind, id.to_owned(), editor)),
        }
        Role::ScheduleSummary.registered(Id::on(id, kind.name()));
        Ok(())
    }

    pub(crate) fn editor(kind: PartKind, id: &str) -> Option<&'static Editor> {
        let list = EDITORS.read().unwrap_or_else(|e| e.into_inner());
        let of = list.iter().find(|(k, i, _)| *k == kind && i == id);
        of.map(|(_, _, editor)| *editor)
    }

    /// The ids with an editor, in the order they were registered.
    pub(crate) fn edited_ids(kind: PartKind) -> Vec<String> {
        let list = EDITORS.read().unwrap_or_else(|e| e.into_inner());
        let of = list.iter().filter(|(k, ..)| *k == kind);
        of.map(|(_, id, _)| id.clone()).collect()
    }

    pub(crate) fn condition_registered(id: &str) -> bool {
        condition_fn(id).is_some()
    }

    pub(crate) fn condition_fn(id: &str) -> Option<ConditionFn> {
        if !ANY_CONDITION.load(Ordering::Relaxed) {
            return None;
        }
        CONDITIONS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(existing, _)| existing == id && !Role::Condition.dropped(id))
            .map(|(_, f)| *f)
    }

    /// Owned definition view of one schedule instruction or wait condition.
    ///
    /// Carries definition data only (`Data` compound as stored); never includes runtime context
    /// or arbitrary train NBT.
    #[derive(Clone, Debug, PartialEq)]
    #[non_exhaustive]
    pub struct PartView {
        /// Full namespaced id (e.g. `"create:destination"`, `"railways:loaded"`), or empty when
        /// absent or not a string in a malformed save.
        pub id: String,
        /// Owned copy of the part's definition `Data` compound.
        pub data: Compound,
        /// Whether this part's definition is currently available to the port's runtime.
        pub available: bool,
    }

    /// Owned definition view of one schedule entry: its instruction and its condition columns.
    #[derive(Clone, Debug, PartialEq)]
    #[non_exhaustive]
    pub struct EntryView {
        pub instruction: PartView,
        pub conditions: Vec<Vec<PartView>>,
    }

    /// Returns owned definition copies of every entry in the schedule of train `train_id`.
    ///
    /// Returns `None` when the railway is unavailable (no world open, before the overworld's first
    /// tick, or called re-entrantly from a Create callback), when no train with `train_id` exists,
    /// or when that train has no schedule.
    pub fn entries(train_id: u32) -> Option<Vec<EntryView>> {
        if !crate::glue::trains::railway_loaded() {
            return None;
        }
        try_with_world(|w| {
            let t = w.railway.trains.iter().find(|t| t.id == train_id)?;
            let sc = t.schedule.as_ref()?;
            let out = sc
                .entries
                .iter()
                .map(|e| {
                    let (id, data, available) =
                        crate::glue::trains::saved::instruction_view(&e.instruction);
                    let available = available || instruction_conditions(&id).is_some();
                    let instruction = PartView {
                        id,
                        data,
                        available,
                    };
                    let conditions = e
                        .conditions
                        .iter()
                        .map(|col| {
                            col.iter()
                                .map(|c| {
                                    let (id, data, builtin) =
                                        crate::glue::trains::saved::condition_view(c);
                                    let available = builtin || condition_registered(&id);
                                    PartView {
                                        id,
                                        data,
                                        available,
                                    }
                                })
                                .collect()
                        })
                        .collect();
                    EntryView {
                        instruction,
                        conditions,
                    }
                })
                .collect();
            Some(out)
        })?
    }
}

/// Addon train conductor blocks (`ConductorBlockInteractionBehavior`).
///
/// A block registered here conducts a train when it stands on a carriage beside the train's
/// controls, as a lit blaze burner does, and its carriage clicks hand a schedule to the train,
/// continue it when paused, or take the schedule back. The conductor's `is_valid` decides per
/// state; the optional `on_schedule_update` lets the block change its own state on the carriage
/// when a schedule is handed over or taken back. See `docs/addon-conductor-interactions.md`.
pub mod conductors {
    use crate::platform::{BlockState, Host, HostBlockStates, Registrar, ServerHost};

    /// Why [`register_conductor`] refused a block id.
    #[derive(Clone, Debug, PartialEq, Eq)]
    #[non_exhaustive]
    pub enum RegisterError {
        /// Not a `namespace:path` block id.
        InvalidId { block: String },
        /// In `create:` or `minecraft:`, which addons can't register conductors in.
        ReservedNamespace { block: String },
    }

    impl std::fmt::Display for RegisterError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::InvalidId { block } => write!(f, "`{block}` is not a namespaced block id"),
                Self::ReservedNamespace { block } => write!(
                    f,
                    "`{block}` is in a namespace another mod can't register conductors in"
                ),
            }
        }
    }

    impl std::error::Error for RegisterError {}

    /// Whether a block state acts as a train conductor
    /// (`ConductorBlockInteractionBehavior.isValidConductor`).
    ///
    /// Asked on the server when a carriage is assembled, and on each main-hand click on the block
    /// on a carriage. The count from assembly is saved with the train: a state it refuses later
    /// takes no clicks, but the block goes on conducting. It is asked while Create assembles a
    /// train, or reads one from before this was saved, so it must be pure and quick: change nothing and call no `create::api` write. If it panics, the
    /// whole conductor registration is dropped ([`crate::api`]) and the block conducts none.
    pub type ConductorCheckFn = fn(&dyn Host, BlockState) -> bool;

    /// A conductor block on a carriage told what its train's schedule did
    /// (`ConductorBlockInteractionBehavior.onScheduleUpdate`).
    #[non_exhaustive]
    pub struct ScheduleUpdate<'a> {
        host: &'a dyn ServerHost,
        /// `true` when a clicked schedule item is about to be handed to the train, which has none
        /// yet, `false` when the train's schedule was taken back.
        pub has_schedule: bool,
        /// The block's state on the carriage before any change.
        pub state: BlockState,
    }

    impl<'a> ScheduleUpdate<'a> {
        pub(crate) fn new(host: &'a dyn ServerHost, has_schedule: bool, state: BlockState) -> Self {
            Self {
                host,
                has_schedule,
                state,
            }
        }

        /// The server, for reads through the mod API and the host.
        pub fn host(&self) -> &'a dyn ServerHost {
            self.host
        }

        /// [`Self::state`] with property `name` set to `value` (`BlockState.with`), `None` when
        /// the block has no such property or value.
        pub fn with_property(&self, name: &str, value: &str) -> Option<BlockState> {
            self.state.with(&self.host.block_states(), name, value).ok()
        }
    }

    /// Returns the state to put on the carriage after a schedule change, or `None` to leave it
    /// (`ConductorBlockInteractionBehavior.onScheduleUpdate`'s `blockStateSetter`).
    ///
    /// Only a state of the same block is applied; clients receive the carriage's new state on
    /// its next sync. If it panics, the whole conductor registration is dropped
    /// ([`crate::api`]) and the schedule change still happens.
    pub type ScheduleUpdateFn = fn(&ScheduleUpdate<'_>) -> Option<BlockState>;

    /// Registers `block` as a train conductor (`ConductorBlockInteractionBehavior`). Call it at
    /// registration, in `Hooks::register` (both sides is fine; the server asks the callbacks).
    /// Registering the same block again replaces its callbacks.
    ///
    /// The block's states act as conductors where [`ConductorCheckFn`] returns `true`: a valid
    /// conductor beside train controls on a carriage drives the train and gives its carriage
    /// clicks Create's standard schedule interactions (hand a held `create:schedule` over,
    /// continue a train its driver paused, take the schedule back with an empty hand, with the
    /// usual messages, sounds and advancement). A state for which `is_valid` returns `false` is
    /// not a conductor, and its clicks take the ordinary carriage path (for example a
    /// [`register_moving_interaction`](crate::api::contraptions::register_moving_interaction)
    /// registered for the block).
    ///
    /// The optional `on_schedule_update` is called when a carriage click hands the train a
    /// schedule (`has_schedule = true`, before the schedule is set) or took one back
    /// (`has_schedule = false`, including an auto-schedule); its returned state is set on the
    /// carriage block when it is of the same block, as the `blockStateSetter` argument's
    /// consumer would. It is not called for schedules changed elsewhere (a station, the screen,
    /// commands).
    ///
    /// Refused, as [`RegisterError`] says: an id that isn't a namespaced block id, and one in
    /// `create:` or `minecraft:`. `r` is asked nothing; it marks the call as registration's.
    pub fn register_conductor(
        r: &mut dyn Registrar,
        block: &str,
        is_valid: ConductorCheckFn,
        on_schedule_update: Option<ScheduleUpdateFn>,
    ) -> Result<(), RegisterError> {
        let _ = r;
        crate::glue::trains::conductor::register_addon_conductor(
            block,
            is_valid,
            on_schedule_update,
        )
    }
}

/// Fuel of an addon's own for trains, such as fluid from its tanks (`Train.burnFuel`).
///
/// A running train burns the furnace fuel its carriages carry and is faster meanwhile
/// ([`Train::fuel_ticks`]). A fuel registered here is asked when it looks for some and carries no
/// such item.
pub mod fuel {
    use super::TrainKey;
    use crate::glue::addon_calls::Role;
    use crate::glue::trains::fuel::Tanks;
    use crate::platform::{FluidStack, ServerHost};
    use std::sync::RwLock;

    /// Why [`register_fuel`] refused.
    #[derive(Clone, Debug, PartialEq, Eq)]
    #[non_exhaustive]
    pub enum RegisterError {
        /// Not a `namespace:path` resource location.
        InvalidId { id: String },
        /// In `create:` or `minecraft:`, which addons can't register fuels in.
        ReservedNamespace { id: String },
    }

    impl std::fmt::Display for RegisterError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::InvalidId { id } => write!(f, "`{id}` is not a namespaced id"),
                Self::ReservedNamespace { id } => write!(
                    f,
                    "`{id}` is in a namespace another mod can't register train fuels in"
                ),
            }
        }
    }

    impl std::error::Error for RegisterError {}

    /// A train that looks for fuel, and the tanks its carriages carry.
    pub struct FuelSearch<'a> {
        host: &'a dyn ServerHost,
        tanks: Tanks,
        key: TrainKey,
        back: bool,
    }

    impl<'a> FuelSearch<'a> {
        pub(crate) fn new(host: &'a dyn ServerHost, tanks: Tanks, key: u128, back: bool) -> Self {
            Self {
                host,
                tanks,
                key: TrainKey(key),
                back,
            }
        }

        pub(crate) fn into_tanks(self) -> Tanks {
            self.tanks
        }

        /// The server.
        pub fn host(&self) -> &'a dyn ServerHost {
            self.host
        }

        /// The train, as [`Train::key`](super::Train::key).
        pub fn key(&self) -> TrainKey {
            self.key
        }

        /// Its carriages in the order Create looks for fuel in: from the front, or from the back
        /// while it runs backwards.
        pub fn carriages(&self) -> impl Iterator<Item = usize> + use<> {
            let (cars, back) = (self.tanks.carriages(), self.back);
            (0..cars).map(move |i| if back { cars - 1 - i } else { i })
        }

        /// The fluid in each tank of carriage `carriage` that isn't empty. With `kind` `None`,
        /// Create's tanks and the
        /// [registered ones](super::fluids::register_mounted_fluid) without a storage kind of
        /// their own; else those of that kind.
        pub fn fluids(&mut self, carriage: usize, kind: Option<&str>) -> Vec<FluidStack> {
            self.tanks.fluids(self.host, carriage, kind)
        }

        /// Takes up to `fluid.amount` of `fluid`, components and all, out of the tanks
        /// [`fluids`](Self::fluids) reads. Returns how much. It is gone only if the train burns
        /// what the callback answers.
        pub fn drain(&mut self, carriage: usize, kind: Option<&str>, fluid: &FluidStack) -> u32 {
            self.tanks.drain(self.host, carriage, kind, fluid)
        }
    }

    /// Drains what a train is to burn and returns for how many ticks that lasts. With `None` or
    /// no ticks, nothing it drained is taken. If it panics, it is dropped ([`crate::api`]).
    pub type FuelFn = fn(&mut FuelSearch<'_>) -> Option<i32>;

    static FUELS: RwLock<Vec<(String, FuelFn)>> = RwLock::new(Vec::new());

    /// Registers a fuel for trains under `id` (`mymod:liquid_fuel`), or replaces it.
    ///
    /// It is asked on the server, in a tick a train may burn fuel, has none left and carries no
    /// item that burns, until one of the registered fuels gives some. The train may turn out not
    /// to burn in that tick (it arrives, say): then nothing is taken and it is asked again, so a
    /// callback keeps no count of its own. Ids in `create:` or `minecraft:` and malformed ids are
    /// refused.
    pub fn register_fuel(id: &str, callback: FuelFn) -> Result<(), RegisterError> {
        if !crate::api::is_id(id) {
            return Err(RegisterError::InvalidId { id: id.to_owned() });
        }
        if id.starts_with("create:") || id.starts_with("minecraft:") {
            return Err(RegisterError::ReservedNamespace { id: id.to_owned() });
        }
        let mut list = FUELS.write().unwrap_or_else(|e| e.into_inner());
        match list.iter_mut().find(|(existing, _)| existing == id) {
            Some(fuel) => fuel.1 = callback,
            None => list.push((id.to_owned(), callback)),
        }
        Role::TrainFuel.registered(id);
        Ok(())
    }

    /// The registered fuels.
    pub(crate) fn registered() -> Vec<(String, FuelFn)> {
        FUELS.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// Mounted fluid storage and portable fluid interfaces for contraptions, carts and trains: an
/// addon block whose `FLUIDS` tanks ride a moving structure, and an addon portable fluid
/// interface block, which pairs only with the same block and reaches the storage kind chosen.
///
/// Registered storage joins Create's mounted fluid storage by default (Create's
/// `create:portable_fluid_interface`, pumps, observers and train fluid reads see it alongside
/// Create's fluid tanks), or a storage kind of its own passed to [`register_mounted_fluid`],
/// reached only by interfaces registered for that kind. The block's saved `fluids` data stays
/// in the carried block entity data and is restored with `replace_data` at landing, so fluids
/// whose mod is gone, output-only tanks and amounts beyond capacity survive a ride unchanged.
/// See `docs/addon-mounted-fluids.md`.
pub mod fluids {
    use crate::glue::contraptions::mounted_fluids as glue;
    use crate::platform::{FluidStack, Host, Registrar};

    /// Why [`register_mounted_fluid`] or [`register_fluid_interface`] refused a block or kind.
    #[derive(Clone, Debug, PartialEq, Eq)]
    #[non_exhaustive]
    pub enum RegisterError {
        /// The block id is not a namespaced id of lowercase letters, digits and `_-.` (and `/`
        /// in its path), as `mymod:fuel_tank`.
        InvalidId { block: String },
        /// The block is in the `create:` or `minecraft:` namespace Create or the game owns.
        ReservedNamespace { block: String },
        /// The storage kind is not a namespaced id, as `mymod:fuel`.
        InvalidKind { kind: String },
        /// The storage kind is in the `create:` or `minecraft:` namespace Create or the game
        /// owns.
        ReservedKind { kind: String },
        /// A portable fluid interface must first act as Create's `create:portable_fluid_interface`
        /// (`create::api::blocks::acts_as`); this block does not.
        NotPortableFluidInterface { block: String },
        /// A mounted fluid block must be a block of its own, not one acting as a Create block
        /// with `create::api::blocks::acts_as` (whose block entity Create would handle its own way).
        ActsAsCreate { block: String },
        /// The block is registered as the other role already: a block is mounted fluid storage
        /// or a portable fluid interface, not both.
        ConflictingRole { block: String },
    }

    impl std::fmt::Display for RegisterError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::InvalidId { block } => write!(f, "`{block}` is not a namespaced block id"),
                Self::ReservedNamespace { block } => {
                    write!(
                        f,
                        "`{block}` is in a namespace another mod can't register blocks in"
                    )
                }
                Self::InvalidKind { kind } => {
                    write!(f, "`{kind}` is not a namespaced storage kind")
                }
                Self::ReservedKind { kind } => {
                    write!(
                        f,
                        "`{kind}` is in a namespace another mod can't declare storage kinds in"
                    )
                }
                Self::NotPortableFluidInterface { block } => write!(
                    f,
                    "`{block}` must act as `create:portable_fluid_interface` with `blocks::acts_as` first"
                ),
                Self::ActsAsCreate { block } => write!(
                    f,
                    "`{block}` acts as one of Create's blocks, so it can't be mounted fluid storage"
                ),
                Self::ConflictingRole { block } => {
                    write!(
                        f,
                        "`{block}` is registered as the other mounted-fluid role already"
                    )
                }
            }
        }
    }

    impl std::error::Error for RegisterError {}

    /// Checks whether a component-free fluid may enter a registered mounted fluid tank: its
    /// registry id is `fluid.key().and_then(|key| key.id(host))`, and its components (a potion's
    /// contents) are in `fluid.components`.
    ///
    /// Asked on the server while mounted fluid moves into the tank through a portable fluid
    /// interface or a pump. Fluids with components are refused by registered mounted storage
    /// before the filter is asked (its block's own standing `FLUIDS` handler refuses them too).
    /// If the callback panics, this registration is dropped until the game restarts; the tank
    /// then takes no more fluid until it is registered again, while what it holds can still be
    /// drained and lands with it.
    pub type FluidFilterFn = fn(&dyn Host, &FluidStack) -> bool;

    /// Options for [`register_mounted_fluid`].
    #[derive(Clone, Debug, Default)]
    #[non_exhaustive]
    pub struct MountedFluidOptions {
        /// Asked before a fluid enters a mounted tank (see [`FluidFilterFn`]); `None` accepts
        /// any component-free fluid.
        pub filter: Option<FluidFilterFn>,
        /// The storage kind interfaces must ask for to reach this block; `None` joins Create's
        /// mounted fluid storage and is reached by Create's own and default-kind fluid
        /// interfaces, pumps and train fluid reads.
        pub kind: Option<String>,
    }

    impl MountedFluidOptions {
        /// Default options: any component-free fluid, in Create's mounted fluid storage scope.
        pub fn new() -> Self {
            Self::default()
        }

        /// Asks `filter` before a fluid enters a mounted tank.
        pub fn with_filter(mut self, filter: FluidFilterFn) -> Self {
            self.filter = Some(filter);
            self
        }

        /// Keeps this block's mounted tanks in storage kind `kind` (`mymod:fuel`): only fluid
        /// interfaces registered for that kind reach them. Registering the same block again
        /// replaces its options.
        pub fn with_kind(mut self, kind: impl Into<String>) -> Self {
            self.kind = Some(kind.into());
            self
        }
    }

    /// Options for [`register_fluid_interface`].
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    #[non_exhaustive]
    pub struct FluidInterfaceOptions {
        /// Which mounted storage kind this interface reaches; `None` reaches Create's own and
        /// default-kind storage. Registering the same block again replaces its kind while
        /// keeping its pairing identity.
        pub kind: Option<String>,
    }

    impl FluidInterfaceOptions {
        /// Default options: reaches Create's mounted fluid storage scope.
        pub fn new() -> Self {
            Self::default()
        }

        /// Reaches only mounted storage registered with storage kind `kind` (`mymod:fuel`).
        pub fn with_kind(mut self, kind: impl Into<String>) -> Self {
            self.kind = Some(kind.into());
            self
        }
    }

    /// Registers `block` (`mymod:tank`), a plain addon block with a `FLUIDS` capability declared
    /// with `Registrar::block_fluids`, as mounted fluid storage. Call it from `Hooks::register`
    /// on both sides (or on the server) after declaring the block and its `FLUIDS` capability;
    /// do not call `blocks::acts_as` for it. Registering the same block again replaces its
    /// options.
    ///
    /// When the block rides a contraption, cart or train:
    /// - its `FLUIDS` capability's tanks are read into the structure's mounted storage and are
    ///   saved with it, while its block entity's own `fluids` list stays in the carried data;
    ///   transfers through a reaching interface update only the entries whose amount or fluid
    ///   changed, and landing or a refused removal writes the carried block entity data back
    ///   with `replace_data`;
    /// - fluids whose mod is gone, potions without contents and other contents the capability
    ///   can't map stay in that saved data and land unchanged; interfaces don't see those tanks;
    /// - an output-only tank and one holding more than its capacity take nothing, but can be
    ///   drained, and what is left lands unchanged;
    /// - a fill refuses fluids with components and asks `options.filter` (if given) for a tank
    ///   with room that holds no other fluid; a false answer refuses the fluid and the next reachable
    ///   tank is tried;
    ///   what a tank holds can still be drained;
    /// - carried block entity data shown to clients includes the current `fluids` list;
    /// - with `options.kind` unset, the tanks join Create's mounted fluid storage, which
    ///   Create's `create:portable_fluid_interface`, pumps, smart observers and train fluid
    ///   reads see alongside Create's fluid tanks. With a kind, only fluid interfaces
    ///   registered for that kind reach them, and Create's own fluid interface and train fluid
    ///   reads do not.
    ///
    /// Malformed ids (`InvalidId`), `create:`/`minecraft:` ids (`ReservedNamespace`), malformed
    /// or reserved kinds, blocks acting as one of Create's (`ActsAsCreate`) and blocks already
    /// registered as a fluid interface (`ConflictingRole`) are refused.
    pub fn register_mounted_fluid(
        r: &mut dyn Registrar,
        block: &str,
        options: MountedFluidOptions,
    ) -> Result<(), RegisterError> {
        let _ = r;
        glue::register_mounted_fluid(block, options)
    }

    /// Registers `block` (`mymod:portable_fluid_interface`), a block already made an alias of
    /// Create's `create:portable_fluid_interface` with `blocks::acts_as`, as a portable fluid
    /// interface. Call it from `Hooks::register` on both sides (or on the server), after
    /// `blocks::acts_as(r, block, &kind, "create:portable_fluid_interface")?`. Registering the
    /// same block again replaces its kind while keeping its pairing identity.
    ///
    /// It behaves as Create's fluid interface otherwise (facing, moving actor stalling a
    /// contraption, slow-carriage connection without stalling a train, redstone disconnect,
    /// comparator, pipes, pumps and observers), with two differences:
    /// - **Pairs only with itself:** a moving interface meets a stationary interface only when
    ///   both blocks are this exact block id (as Create's `getStationaryInterfaceAt` compares
    ///   the block). Create's `create:portable_fluid_interface` and other addon fluid
    ///   interfaces do not pair with it, and other registered interface blocks pair only with
    ///   their own block id; plain blocks acting as `create:portable_fluid_interface` without a
    ///   registration keep pairing with Create's interface and one another.
    /// - **Reaches only its storage kind:** while connected, its `FLUIDS` handler, pumps,
    ///   observers and comparators see only mounted storage of the interface's kind
    ///   (`options.kind`; Create's own mounted fluid tanks and default-kind registered storage
    ///   when unset). Create's own `create:portable_fluid_interface` reaches Create's mounted
    ///   fluid tanks and default-kind registered storage, never a custom kind.
    ///
    /// A block not acting as `create:portable_fluid_interface`
    /// (`NotPortableFluidInterface`), one registered as mounted fluid storage
    /// (`ConflictingRole`), malformed ids and `create:`/`minecraft:` ids are refused, as are
    /// malformed or reserved kinds.
    pub fn register_fluid_interface(
        r: &mut dyn Registrar,
        block: &str,
        options: FluidInterfaceOptions,
    ) -> Result<(), RegisterError> {
        let _ = r;
        glue::register_fluid_interface(block, options)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::world::{with_test_world, with_world};
    use create_engine::schedule::{Condition, TimeUnit};
    use create_engine::trains::{Bogey, CarriageShape, Nav, TrainOnTrack};
    use create_engine::world::{CreateWorld, StateTable};

    const ALPHA: Place = Place {
        dim: 0,
        pos: [0, 64, 0],
    };
    const BETA: Place = Place {
        dim: 1,
        pos: [8, 64, 8],
    };
    const MISSING: Place = Place {
        dim: 0,
        pos: [99, 64, 99],
    };
    const UNKNOWN_DIM: Place = Place {
        dim: 99,
        pos: [1, 64, 1],
    };

    fn world() -> CreateWorld {
        CreateWorld::new(StateTable::new(
            10,
            std::iter::empty::<(&str, std::iter::Empty<(&str, &str)>)>(),
        ))
    }

    fn train(id: u32, at: Option<Place>, to: Option<Place>) -> TrainOnTrack {
        TrainOnTrack::new(
            id,
            create_engine::trains::Train {
                paces: Default::default(),
                points: Vec::new(),
                bogeys: vec![Bogey::SMALL],
                carriages: vec![CarriageShape {
                    first: 0,
                    two: false,
                    bogey_spacing: 0,
                }],
                spacing: Vec::new(),
                double_ended: false,
                speed: 0.5,
                announce: Default::default(),
                status: Default::default(),
                nav: to.map(|station| Nav {
                    station,
                    distance: 10.0,
                    started_at: 20.0,
                    path: Vec::new(),
                    route: Vec::new(),
                    behind: false,
                    signal: None,
                    cross: false,
                    at_signal: false,
                    ticks_waiting: 0,
                    gone: None,
                }),
                at_station: at,
                manual: None,
                throttle: 1.0,
                reserved: Vec::new(),
                placed: Vec::new(),
                bound: true,
                stalled: false,
                speed_before_stall: None,
                waiting: false,
                derailed: false,
                crashed: false,
                fuel: Default::default(),
                backwards: false,
                ran_red: false,
                presence: Vec::new(),
            },
        )
    }

    /// Two stations, a train with a schedule standing at Alpha and one with none bound for Beta.
    fn railway() {
        with_world(|w| {
            let r = &mut w.railway;
            r.stations.insert(ALPHA, "Alpha".into());
            r.stations.insert(BETA, "Beta".into());
            let mut t = train(7, Some(ALPHA), None);
            t.name = "Express".into();
            let delay = |value| Condition::Delay {
                value,
                unit: TimeUnit::Seconds,
            };
            t.schedule = Some(s::Schedule {
                entries: vec![
                    s::Entry::station("Alpha", vec![vec![delay(5), delay(3)]]),
                    s::Entry {
                        instruction: s::Instruction::Rename("Night".into()),
                        conditions: vec![vec![delay(4)]],
                    },
                    s::Entry::station("B*", vec![vec![Condition::Powered], vec![delay(2)]]),
                    s::Entry::station("Gamma", vec![vec![Condition::Powered]]),
                    s::Entry {
                        instruction: s::Instruction::DeliverPackages,
                        conditions: vec![vec![]],
                    },
                    s::Entry {
                        instruction: s::Instruction::FetchPackages("mail*".into()),
                        conditions: Vec::new(),
                    },
                    s::Entry {
                        instruction: s::Instruction::Throttle(50),
                        conditions: Vec::new(),
                    },
                ],
                cyclic: true,
                saved_progress: 0,
            });
            t.runtime.current = 0;
            t.runtime.state = s::State::PostTransit;
            // The 5 s delay met, 37 ticks into the 3 s one.
            t.runtime.progress = vec![(1, 37)];
            t.runtime.title = "Night".into();
            // Even a stray positive prediction on Rename (index 1) is ignored.
            t.runtime.predictions = vec![400, 99, TBD, INVALID, -5];
            r.trains.push(t);
            r.trains.push(train(3, None, Some(BETA)));
        });
    }

    #[test]
    fn stations_read_with_their_level_position_and_name() {
        with_test_world(world(), || {
            crate::glue::trains::mark_railway_loaded();
            railway();
            with_world(|w| {
                // Track beside each station binds it to the graph.
                for x in -5..=5 {
                    w.railway.set_track(
                        Place {
                            dim: 0,
                            pos: [x, 64, 0],
                        },
                        create_engine::track::TrackShape::Xo,
                    );
                }
                for z in 4..=12 {
                    w.railway.set_track(
                        Place {
                            dim: 1,
                            pos: [8, 64, z],
                        },
                        create_engine::track::TrackShape::Zo,
                    );
                }
                // A station block standing on no track.
                w.railway.add_station(Place {
                    dim: 0,
                    pos: [40, 64, 40],
                });
                w.ensure_railway();
            });
            with_world(|w| {
                w.railway.stations.insert(UNKNOWN_DIM, "Ghost".into());
            });
            let alpha = Station {
                dimension: "minecraft:overworld".into(),
                pos: ALPHA.pos,
                name: "Alpha".into(),
            };
            let beta = Station {
                dimension: "minecraft:the_nether".into(),
                pos: BETA.pos,
                name: "Beta".into(),
            };
            assert_eq!(stations().unwrap(), vec![alpha, beta]);
            // Renamed: read as it stands.
            with_world(|w| w.railway.stations.insert(BETA, "Gamma".into()));
            assert_eq!(stations().unwrap()[1].name, "Gamma");
        });
    }

    #[test]
    fn trains_read_with_their_schedule_and_stations() {
        with_test_world(world(), || {
            crate::glue::trains::mark_railway_loaded();
            railway();
            let trains = trains().unwrap();
            assert_eq!(trains.iter().map(|t| t.id).collect::<Vec<_>>(), [3, 7]);
            let (bound, express) = (&trains[0], &trains[1]);
            assert_eq!(bound.schedule, None);
            assert_eq!(bound.station, None);
            assert_eq!(bound.destination.as_ref().map(|s| &*s.name), Some("Beta"));
            assert_eq!(express.name, "Express");
            assert_eq!(express.speed, 0.5);
            assert_eq!(express.station.as_ref().map(|s| &*s.name), Some("Alpha"));
            let sc = express.schedule.as_ref().unwrap();
            assert_eq!(
                (
                    sc.cyclic,
                    sc.current,
                    sc.phase,
                    sc.waited,
                    sc.paused,
                    sc.title.as_str(),
                ),
                (true, 0, Phase::AfterTransit, Some(137), false, "Night")
            );
            let entries: Vec<_> = sc
                .entries
                .iter()
                .map(|e| (e.instruction.clone(), e.transit, e.dwell))
                .collect();
            assert_eq!(
                entries,
                [
                    (
                        Instruction::Destination("Alpha".into()),
                        Some(400),
                        Some(160)
                    ),
                    // Non-station instructions never report a transit or dwell even with stray
                    // predictions or conditions.
                    (Instruction::Rename("Night".into()), None, None),
                    // The first group of delays alone is the second.
                    (Instruction::Destination("B*".into()), None, Some(40)),
                    // No group of delays alone: no dwell can be told.
                    (Instruction::Destination("Gamma".into()), None, None),
                    // Empty condition group is immediately satisfied (0-tick dwell); negative
                    // transit is ignored.
                    (Instruction::DeliverPackages, None, Some(0)),
                    (Instruction::FetchPackages("mail*".into()), None, None),
                    (Instruction::Throttle(50), None, None),
                ]
            );
            // An edited save's `Time` past its delay reads as the whole stay.
            with_world(|w| w.railway.trains[0].runtime.progress = vec![(1, 9999)]);
            assert_eq!(
                super::trains().unwrap()[1]
                    .schedule
                    .as_ref()
                    .unwrap()
                    .waited,
                Some(160)
            );
            // On its way, nothing is waited.
            with_world(|w| w.railway.trains[0].runtime.state = s::State::InTransit);
            assert_eq!(
                super::trains().unwrap()[1]
                    .schedule
                    .as_ref()
                    .unwrap()
                    .waited,
                None
            );
        });
    }

    #[test]
    fn crashed_unbound_non_finite_and_extreme_delays_read_cleanly() {
        with_test_world(world(), || {
            crate::glue::trains::mark_railway_loaded();
            with_world(|w| {
                w.railway.stations.insert(ALPHA, "Alpha".into());
                w.railway.stations.insert(BETA, "Beta".into());
                // Crashed: off the graph (`getCurrentStation` is None).
                let mut crashed = train(1, Some(ALPHA), None);
                crashed.train.speed = f64::NAN;
                crashed.train.derailed = true;
                crashed.train.crashed = true;
                crashed.schedule = Some(s::Schedule {
                    entries: vec![
                        s::Entry::station(
                            "Negative",
                            vec![vec![Condition::Delay {
                                value: -10,
                                unit: TimeUnit::Ticks,
                            }]],
                        ),
                        s::Entry::station(
                            "Huge",
                            vec![vec![Condition::Delay {
                                value: i32::MAX,
                                unit: TimeUnit::Minutes,
                            }]],
                        ),
                    ],
                    cyclic: false,
                    saved_progress: 0,
                });
                crashed.runtime.current = 2;
                crashed.runtime.paused = true;
                w.railway.trains.push(crashed);
                // Derailed by stress (not crashed): stays on its graph and keeps its station.
                let mut stressed = train(2, Some(ALPHA), None);
                stressed.train.derailed = true;
                w.railway.trains.push(stressed);
                // Unbound (track gone): neither station nor stale destination is reported.
                let mut unbound = train(3, Some(ALPHA), Some(BETA));
                unbound.train.bound = false;
                unbound.train.speed = f64::INFINITY;
                w.railway.trains.push(unbound);
                // Bound to removed stations: both resolve to None.
                w.railway
                    .trains
                    .push(train(4, Some(MISSING), Some(MISSING)));
            });
            let list = trains().unwrap();
            assert_eq!(list.len(), 4);
            let [crashed, stressed, unbound, missing] = list.as_slice() else {
                panic!("expected 4 trains");
            };
            assert_eq!(crashed.speed, 0.0);
            assert!(crashed.derailed);
            assert_eq!(crashed.station, None);
            assert_eq!(crashed.destination, None);
            let sc = crashed.schedule.as_ref().unwrap();
            assert!(sc.paused);
            assert_eq!(sc.current, 2);
            assert_eq!(sc.waited, None);
            assert_eq!(sc.entries[0].dwell, None);
            // `totalWaitTicks` overflows as Java's int does (to -1200 here), with no panic: not a
            // time.
            assert_eq!(sc.entries[1].dwell, None);

            assert!(stressed.derailed);
            assert_eq!(stressed.station.as_ref().map(|s| &*s.name), Some("Alpha"));

            assert_eq!(unbound.speed, 0.0);
            assert_eq!(unbound.station, None);
            assert_eq!(unbound.destination, None);

            assert_eq!(missing.station, None);
            assert_eq!(missing.destination, None);

            // Its station went and another was put there: it drives on, bound for neither.
            let bound_for_beta = || trains().unwrap()[2].destination.is_some();
            with_world(|w| w.railway.trains[2].train.bound = true);
            assert!(bound_for_beta());
            with_world(|w| {
                let nav = w.railway.trains[2].train.nav.as_mut().unwrap();
                nav.gone = Some("Beta".into());
            });
            assert!(!bound_for_beta());
        });
    }

    #[test]
    fn no_world_a_read_inside_a_write_or_before_the_railway_loads_reads_nothing() {
        assert!(stations().is_none() && trains().is_none(), "no world");
        with_test_world(world(), || {
            railway();
            assert!(
                stations().is_none() && trains().is_none(),
                "the railway is not loaded yet"
            );
            crate::glue::trains::mark_railway_loaded();
            assert_eq!(
                with_world(|_| (stations(), trains())),
                Some((None, None)),
                "inside a write"
            );
            assert_eq!(
                with_world(|_| schedule::entries(7)),
                Some(None),
                "schedule::entries inside a write"
            );
        });
    }

    #[test]
    fn train_key_and_schedule_entries_expose_owned_definitions_and_addon_parts() {
        use crate::glue::trains::saved::compound_to_bytes;
        use crate::platform::Tag;

        with_test_world(world(), || {
            crate::glue::trains::mark_railway_loaded();
            with_world(|w| {
                let mut t = train(42, Some(ALPHA), None);
                t.key = 0x1122_3344_5566_7788_99aa_bbcc_ddee_ff00;
                let mut data = Compound::new();
                data.insert("mode".into(), Tag::String("fast".into()));
                t.schedule = Some(s::Schedule {
                    entries: vec![
                        s::Entry::station(
                            "Alpha",
                            vec![
                                vec![Condition::Delay {
                                    value: 5,
                                    unit: TimeUnit::Seconds,
                                }],
                                vec![Condition::Addon(s::Part::new(
                                    "railways:loaded",
                                    compound_to_bytes(&data),
                                ))],
                            ],
                        ),
                        s::Entry {
                            instruction: s::Instruction::Addon(s::Part::new(
                                "railways:waypoint",
                                compound_to_bytes(&data),
                            )),
                            conditions: Vec::new(),
                        },
                    ],
                    cyclic: true,
                    saved_progress: 0,
                });
                t.runtime.current = 0;
                t.runtime.state = s::State::PostTransit;
                t.runtime.progress = vec![(0, 10), (0, 5)];
                w.railway.trains.push(t);
                // Train with no schedule.
                w.railway.trains.push(train(99, None, None));
            });

            // trains() exposes durable TrainKey, Instruction::Addon, and keeps dwell/waited None
            // for entries with unavailable parts.
            let list = trains().unwrap();
            let t42 = list.iter().find(|t| t.id == 42).unwrap();
            assert_eq!(t42.key.as_u128(), 0x1122_3344_5566_7788_99aa_bbcc_ddee_ff00);
            assert_eq!(TrainKey::from_bytes(t42.key.to_bytes()), t42.key);
            assert_eq!(t42.key.to_string(), "11223344-5566-7788-99aa-bbccddeeff00");
            let sc = t42.schedule.as_ref().unwrap();
            assert_eq!(sc.entries[0].dwell, None);
            assert_eq!(sc.waited, None);
            assert_eq!(
                sc.entries[1].instruction,
                Instruction::Addon {
                    id: "railways:waypoint".into()
                }
            );
            assert_eq!(sc.entries[1].dwell, None);

            // schedule::entries returns owned copies of definition data only.
            let views = schedule::entries(42).unwrap();
            assert_eq!(views.len(), 2);
            assert_eq!(views[0].instruction.id, "create:destination");
            assert!(views[0].instruction.available);
            assert_eq!(
                views[0].instruction.data.get(&"Text".into()),
                Some(&Tag::String("Alpha".into()))
            );
            assert_eq!(views[0].conditions.len(), 2);
            assert_eq!(views[0].conditions[0][0].id, "create:delay");
            assert!(views[0].conditions[0][0].available);
            assert_eq!(views[0].conditions[1][0].id, "railways:loaded");
            assert!(!views[0].conditions[1][0].available);
            assert_eq!(
                views[0].conditions[1][0].data.get(&"mode".into()),
                Some(&Tag::String("fast".into()))
            );

            assert_eq!(views[1].instruction.id, "railways:waypoint");
            assert!(!views[1].instruction.available);
            assert_eq!(
                views[1].instruction.data.get(&"mode".into()),
                Some(&Tag::String("fast".into()))
            );

            // Absent train or train without a schedule -> None.
            assert_eq!(schedule::entries(99), None);
            assert_eq!(schedule::entries(12345), None);
        });
    }

    fn context() -> schedule::ConditionContext<'static> {
        schedule::ConditionContext {
            train_id: 1,
            key: TrainKey(7),
            entry: 0,
            station: None,
            day_time: 0,
            elapsed_ticks: 0,
            station_entity_ticking: None,
            cargo: schedule::Cargo {
                host: &|_| {},
                cars: 0,
            },
        }
    }

    #[test]
    fn register_condition_refuses_malformed_and_reserved_ids_and_replaces_a_callback() {
        use schedule::{RegisterError, Wait, register_condition};
        fn pending(_: &schedule::ConditionContext<'_>, _: &Compound) -> Wait {
            Wait::Pending
        }
        fn complete(_: &schedule::ConditionContext<'_>, _: &Compound) -> Wait {
            Wait::Complete
        }
        for id in [
            "",
            "ready",
            "api_test:",
            ":ready",
            "Api_Test:ready",
            "api test:ready",
        ] {
            assert_eq!(
                register_condition(id, pending),
                Err(RegisterError::InvalidId { id: id.into() }),
                "{id:?}"
            );
            assert!(!schedule::condition_registered(id));
        }
        for id in ["create:ready", "minecraft:ready"] {
            assert_eq!(
                register_condition(id, pending),
                Err(RegisterError::ReservedNamespace { id: id.into() })
            );
            assert!(schedule::condition_fn(id).is_none(), "{id}");
        }
        let id = "api_test_register:ready";
        assert!(!schedule::condition_registered(id));
        assert_eq!(register_condition(id, pending), Ok(()));
        assert!(schedule::condition_registered(id));
        let ask = || schedule::condition_fn(id).map(|f| f(&context(), &Compound::new()));
        assert_eq!(ask(), Some(Wait::Pending));
        // Registering the id again replaces its callback.
        assert_eq!(register_condition(id, complete), Ok(()));
        assert_eq!(ask(), Some(Wait::Complete));
        assert!(schedule::condition_fn("api_test_register:other").is_none());
    }

    #[test]
    fn a_registered_addon_condition_is_available_and_keeps_its_train_s_estimates() {
        use crate::glue::trains::saved::compound_to_bytes;
        use crate::platform::Tag;
        use schedule::{Wait, register_condition};
        fn complete(_: &schedule::ConditionContext<'_>, _: &Compound) -> Wait {
            Wait::Complete
        }
        let registered = "api_test_available:registered";
        let unregistered = "api_test_available:unregistered";
        register_condition(registered, complete).unwrap();
        let mut data = Compound::new();
        data.insert("Count".into(), Tag::Int(3));
        let addon = |id| Condition::Addon(s::Part::new(id, compound_to_bytes(&data)));
        let delay = |value| Condition::Delay {
            value,
            unit: TimeUnit::Ticks,
        };
        with_test_world(world(), || {
            crate::glue::trains::mark_railway_loaded();
            with_world(|w| {
                let mut t = train(5, Some(ALPHA), None);
                t.schedule = Some(s::Schedule {
                    entries: vec![
                        s::Entry::station("Alpha", vec![vec![delay(20)], vec![addon(registered)]]),
                        s::Entry::station("Beta", vec![vec![delay(30)], vec![addon(unregistered)]]),
                    ],
                    cyclic: true,
                    saved_progress: 0,
                });
                t.runtime.state = s::State::PostTransit;
                t.runtime.progress = vec![(0, 6), (0, 6)];
                w.railway.trains.push(t);
            });
            let views = schedule::entries(5).unwrap();
            let col = |e: usize, g: usize| &views[e].conditions[g][0];
            assert!(col(0, 0).available, "built in");
            assert_eq!(col(0, 1).id, registered);
            assert!(col(0, 1).available, "registered");
            assert_eq!(col(0, 1).data.get(&"Count".into()), Some(&Tag::Int(3)));
            assert_eq!(col(1, 1).id, unregistered);
            assert!(!col(1, 1).available, "not registered");
            assert_eq!(col(1, 1).data.get(&"Count".into()), Some(&Tag::Int(3)));

            // The entry with a registered condition still has its delay stay and wait; the one
            // with an unregistered condition has none.
            let list = trains().unwrap();
            let sc = list[0].schedule.as_ref().unwrap();
            assert_eq!(sc.entries[0].dwell, Some(20));
            assert_eq!(sc.waited, Some(6));
            assert_eq!(sc.entries[1].dwell, None);
        });
    }

    #[test]
    fn a_schedule_editor_with_an_input_it_can_t_show_is_refused() {
        use super::schedule::{Editor, Input, MAX_INPUT, PartKind, RegisterError};
        use super::schedule::{edited_ids, editor, register_editor};
        let id = "editor_test:part";
        let try_with = |inputs: &[Input]| {
            let editor = inputs.iter().fold(Editor::new(), |e, i| e.with_input(*i));
            register_editor(PartKind::Condition, id, editor)
        };
        let refused = Err(RegisterError::InvalidInputs { id: id.into() });
        for bad in [
            Input::text("", 0, 50),
            Input::text("A", 0, 0),
            Input::text("A", 1, MAX_INPUT),
            Input::number("A", 0, 50, 5, 4),
            Input::number("A", 0, 50, 0, 4).with_step(0),
            Input::select("A", 0, 50, &[]),
        ] {
            assert_eq!(try_with(&[bad]), refused, "{bad:?}");
        }
        assert_eq!(
            try_with(&[Input::text("A", 0, 50), Input::integer("B", 50, 50)]),
            refused,
            "one text box at most"
        );
        assert_eq!(
            try_with(&[Input::text("A", 0, 50), Input::number("A", 50, 50, 0, 9)]),
            refused,
            "one input to a key"
        );
        assert!(editor(PartKind::Condition, id).is_none());
        for reserved in ["create:rename", "minecraft:x", "nonsense"] {
            assert!(register_editor(PartKind::Condition, reserved, Editor::new()).is_err());
        }

        // The last one registered counts, for its own kind; it is listed once.
        assert_eq!(try_with(&[Input::text("A", 0, MAX_INPUT)]), Ok(()));
        let number = Input::number("N", 0, 50, 3, 3).with_suffix("%");
        assert_eq!(try_with(&[number]), Ok(()));
        assert_eq!(editor(PartKind::Condition, id).unwrap().inputs, [number]);
        assert!(editor(PartKind::Instruction, id).is_none());
        let listed = edited_ids(PartKind::Condition);
        assert_eq!(listed.iter().filter(|i| *i == id).count(), 1);
    }

    #[test]
    fn the_last_instruction_registered_for_an_id_counts() {
        use super::schedule::{
            Start, instruction_conditions, instruction_fn, register_instruction,
        };
        let id = "instruction_test:go";
        assert_eq!(instruction_conditions(id), None);
        assert!(register_instruction("create:throttle", true, |_, _| Start::Next).is_err());
        assert!(register_instruction("no namespace", true, |_, _| Start::Next).is_err());
        for takes in [true, false] {
            register_instruction(id, takes, |_, _| Start::Retry).unwrap();
            assert_eq!(instruction_conditions(id), Some(takes));
        }
        assert!(instruction_fn(id).is_some());
    }
}
