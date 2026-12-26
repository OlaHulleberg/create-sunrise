//! Create's train schedules (`Schedule`, `ScheduleEntry`, `ScheduleRuntime`, the instructions
//! `DestinationInstruction`, `DeliverPackagesInstruction`, `FetchPackagesInstruction`,
//! `ChangeTitleInstruction`, `ChangeThrottleInstruction` and the wait conditions
//! `ScheduledDelay`, `TimeOfDayCondition`, `FluidThresholdCondition`, `ItemThresholdCondition`,
//! `RedstoneLinkCondition`, `PlayerPassengerCondition`, `IdleCargoCondition`,
//! `StationUnloadedCondition`, `StationPoweredCondition`): a list of entries, each an
//! instruction; a station instruction sends the train to a station whose name matches a filter
//! (a package instruction to the stations the glue found for it), then it waits there until one
//! of its condition groups is met (every condition of the group, in order); a title or throttle
//! instruction takes effect at once. At the end the schedule starts over, or stops when it is
//! not cyclic. What a condition reads of the world beyond the train (its cargo, a link's
//! network, whether the station is loaded) the glue measures before the tick ([`Probes`]).

use crate::network::Place;
use std::collections::BTreeSet;

/// `TimedWaitCondition.TimeUnit`: ticks a unit.
pub const TICKS: i32 = 1;
pub const SECONDS: i32 = 20;
pub const MINUTES: i32 = 20 * 60;

/// `ScheduleRuntime.INTERVAL`: how long a train waits after an instruction could not start.
pub const INTERVAL: i32 = 40;

/// `CargoThresholdCondition`'s `LazyTickedScheduleCondition` rate.
pub const LAZY: i32 = 20;

/// `TimedWaitCondition.TimeUnit`, by its ordinal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimeUnit {
    Ticks,
    #[default]
    Seconds,
    Minutes,
}

impl TimeUnit {
    pub const ALL: [TimeUnit; 3] = [TimeUnit::Ticks, TimeUnit::Seconds, TimeUnit::Minutes];

    pub fn ticks_per(self) -> i32 {
        match self {
            TimeUnit::Ticks => TICKS,
            TimeUnit::Seconds => SECONDS,
            TimeUnit::Minutes => MINUTES,
        }
    }

    /// The compact summary's suffix (`5s`).
    pub fn suffix(self) -> &'static str {
        match self {
            TimeUnit::Ticks => "t",
            TimeUnit::Seconds => "s",
            TimeUnit::Minutes => "min",
        }
    }

    /// Its lang key (`create.generic.unit.seconds`).
    pub fn key(self) -> &'static str {
        match self {
            TimeUnit::Ticks => "create.generic.unit.ticks",
            TimeUnit::Seconds => "create.generic.unit.seconds",
            TimeUnit::Minutes => "create.generic.unit.minutes",
        }
    }

    pub fn ordinal(self) -> i32 {
        TimeUnit::ALL.iter().position(|u| *u == self).unwrap_or(1) as i32
    }

    pub fn from_ordinal(i: i32) -> TimeUnit {
        TimeUnit::ALL
            .get(i.max(0) as usize)
            .copied()
            .unwrap_or_default()
    }
}

/// An item stack a condition holds (a ghost slot's), opaque to the engine: the glue's bytes
/// for it (its network NBT); empty for none.
pub type Stack = Vec<u8>;

/// Which list of a schedule's a [`Part`] is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PartKind {
    Instruction,
    Condition,
}

/// Where an opaque [`Part`]'s raw NBT tag belongs when it was read from a save.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RawKind {
    /// An instruction or condition part compound (or a malformed non-compound part tag).
    #[default]
    Part,
    /// A whole condition column whose saved tag was not a list.
    Column,
    /// A whole schedule entry whose saved tag was not a compound.
    Entry,
}

/// A schedule part (instruction or wait condition) not executed by Create's built-in rules: an
/// addon's part, a part from a newer version, or a malformed saved part. Kept intact across items,
/// stations, the railway and the editor. A train pauses before running any entry that holds one
/// (see [`Entry::runnable`]).
#[derive(Clone, Debug, Default)]
pub struct Part {
    /// Full id as supplied (`Id`, e.g. `"railways:loaded"`); empty when missing or not a string.
    pub id: String,
    /// Opaque serialized `Data` compound bytes (empty when missing, malformed or empty).
    pub data: Vec<u8>,
    /// Opaque serialized original NBT tag exactly as read from a save; empty for a part built in
    /// code, which is written as `{Id, Data}` without a version sibling.
    pub raw: Vec<u8>,
    /// Where `raw` belongs when it is not a normal instruction/condition part.
    pub raw_kind: RawKind,
}

impl PartialEq for Part {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.data == other.data && self.raw_kind == other.raw_kind
    }
}

impl Eq for Part {}

impl Part {
    /// A part built in code, written as `{Id, Data}`.
    pub fn new(id: impl Into<String>, data: Vec<u8>) -> Part {
        Part {
            id: id.into(),
            data,
            ..Part::default()
        }
    }
}

/// The parts of other mods that run here (`Schedule.INSTRUCTION_TYPES`, `CONDITION_TYPES`).
#[derive(Clone, Copy)]
pub struct Known<'a> {
    /// Whether a wait condition of this id does.
    pub condition: &'a dyn Fn(&str) -> bool,
    /// Whether an instruction of this id does, and then its `supportsConditions`.
    pub instruction: &'a dyn Fn(&str) -> Option<bool>,
}

impl<'a> Known<'a> {
    /// Create's own parts alone.
    pub const NONE: Known<'static> = Known {
        condition: &|_| false,
        instruction: &|_| None,
    };

    /// Wait conditions only.
    pub fn conditions(condition: &'a dyn Fn(&str) -> bool) -> Known<'a> {
        Known {
            condition,
            ..Known::NONE
        }
    }
}

/// What an entry does (`Schedule.INSTRUCTION_TYPES`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Instruction {
    /// `DestinationInstruction`: the station name filter (`*` any text).
    Destination(String),
    /// `DeliverPackagesInstruction`: to a station whose postboxes take the packages aboard.
    DeliverPackages,
    /// `FetchPackagesInstruction`: to a station whose postboxes hold packages for addresses
    /// matching the filter (`*` any text; empty: any).
    FetchPackages(String),
    /// `ChangeTitleInstruction`: the schedule's title shown on displays.
    Rename(String),
    /// `ChangeThrottleInstruction`: the top speed in percent, 5 to 100.
    Throttle(i32),
    /// An instruction not run by Create's built-in rules, kept as saved.
    Addon(Part),
}

impl Default for Instruction {
    fn default() -> Self {
        Instruction::Destination(String::new())
    }
}

impl Instruction {
    /// The types in the editor's order, as their ids.
    pub const IDS: [&'static str; 5] = [
        "destination",
        "package_delivery",
        "package_retrieval",
        "rename",
        "throttle",
    ];

    /// Its id: Create's without the `create:` namespace, an addon part's as saved.
    pub fn id(&self) -> &str {
        match self {
            Instruction::Destination(_) => "destination",
            Instruction::DeliverPackages => "package_delivery",
            Instruction::FetchPackages(_) => "package_retrieval",
            Instruction::Rename(_) => "rename",
            Instruction::Throttle(_) => "throttle",
            Instruction::Addon(p) => &p.id,
        }
    }

    /// The opaque part kept as saved, when not a built-in instruction.
    pub fn addon(&self) -> Option<&Part> {
        match self {
            Instruction::Addon(p) => Some(p),
            _ => None,
        }
    }

    /// A new instruction of type `id` with Create's defaults.
    pub fn of(id: &str) -> Option<Instruction> {
        Some(match id {
            "destination" => Instruction::Destination(String::new()),
            "package_delivery" => Instruction::DeliverPackages,
            "package_retrieval" => Instruction::FetchPackages(String::new()),
            "rename" => Instruction::Rename(String::new()),
            "throttle" => Instruction::Throttle(100),
            _ => return None,
        })
    }

    /// `supportsConditions`: a station (by name or for packages) has conditions to wait on.
    pub fn supports_conditions(&self) -> bool {
        matches!(
            self,
            Instruction::Destination(_)
                | Instruction::DeliverPackages
                | Instruction::FetchPackages(_)
        )
    }

    /// Like [`Self::supports_conditions`], with the instructions of other mods that run here.
    pub fn supports_conditions_with(&self, known: Known) -> bool {
        match self {
            Instruction::Addon(p) => (known.instruction)(&p.id) == Some(true),
            _ => self.supports_conditions(),
        }
    }

    /// Whether the glue must find out what it does before the tick ([`Probes`]).
    pub fn asked(&self) -> bool {
        self.packages() || self.addon().is_some()
    }

    /// Whether it goes to the stations the glue finds for packages.
    pub fn packages(&self) -> bool {
        matches!(
            self,
            Instruction::DeliverPackages | Instruction::FetchPackages(_)
        )
    }
}

/// `CargoThresholdCondition.Ops`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Op {
    #[default]
    Greater,
    Less,
    Equal,
}

impl Op {
    pub const ALL: [Op; 3] = [Op::Greater, Op::Less, Op::Equal];

    pub fn test(self, current: i32, target: i32) -> bool {
        match self {
            Op::Greater => current > target,
            Op::Less => current < target,
            Op::Equal => current == target,
        }
    }

    /// `formatted`.
    pub fn symbol(self) -> &'static str {
        match self {
            Op::Greater => ">",
            Op::Less => "<",
            Op::Equal => "=",
        }
    }

    /// Its lang key's last part (`schedule.condition.threshold.greater`).
    pub fn key(self) -> &'static str {
        match self {
            Op::Greater => "greater",
            Op::Less => "less",
            Op::Equal => "equal",
        }
    }

    pub fn ordinal(self) -> i32 {
        Op::ALL.iter().position(|o| *o == self).unwrap_or(0) as i32
    }

    pub fn from_ordinal(i: i32) -> Op {
        Op::ALL.get(i.max(0) as usize).copied().unwrap_or_default()
    }
}

/// Probe result codes for registered addon wait conditions (`Condition::Addon`).
pub const WAIT_PENDING: i32 = 0;
pub const WAIT_COMPLETE: i32 = 1;

/// A wait condition (`Schedule.CONDITION_TYPES`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Condition {
    /// `ScheduledDelay`: this long at the station.
    Delay { value: i32, unit: TimeUnit },
    /// `TimeOfDayCondition`: at this hour and minute, every `rotation` (an index of
    /// `getRotation`: 0 every day ... 9 every quarter hour).
    TimeOfDay {
        hour: i32,
        minute: i32,
        rotation: i32,
    },
    /// `FluidThresholdCondition`: the train holds more, less or exactly this many buckets of
    /// the fluid of `item` (a bucket or a filter; none: any).
    FluidThreshold { op: Op, threshold: i32, item: Stack },
    /// `ItemThresholdCondition`: the train holds more, less or exactly this many items (or
    /// full stacks) matching `item` (none: any).
    ItemThreshold {
        op: Op,
        threshold: i32,
        stacks: bool,
        item: Stack,
    },
    /// `RedstoneLinkCondition`: the network of these two frequency items is powered (or not,
    /// `inverted`).
    RedstoneLink { freq: [Stack; 2], inverted: bool },
    /// `PlayerPassengerCondition`: this many players seated, or more unless `exact`.
    PlayerCount { count: i32, exact: bool },
    /// `IdleCargoCondition`: no cargo moved in or out for longer than this.
    Idle { value: i32, unit: TimeUnit },
    /// `StationUnloadedCondition`: the station's block is not in a ticking chunk.
    Unloaded,
    /// `StationPoweredCondition`: the station block has a redstone signal.
    Powered,
    /// A wait condition not run by Create's built-in rules, kept as saved.
    Addon(Part),
}

impl Condition {
    /// The types in the editor's order, as their ids.
    pub const IDS: [&'static str; 9] = [
        "delay",
        "time_of_day",
        "fluid_threshold",
        "item_threshold",
        "redstone_link",
        "player_count",
        "idle",
        "unloaded",
        "powered",
    ];

    /// Its id: Create's without the `create:` namespace, an addon part's as saved.
    pub fn id(&self) -> &str {
        match self {
            Condition::Delay { .. } => "delay",
            Condition::TimeOfDay { .. } => "time_of_day",
            Condition::FluidThreshold { .. } => "fluid_threshold",
            Condition::ItemThreshold { .. } => "item_threshold",
            Condition::RedstoneLink { .. } => "redstone_link",
            Condition::PlayerCount { .. } => "player_count",
            Condition::Idle { .. } => "idle",
            Condition::Unloaded => "unloaded",
            Condition::Powered => "powered",
            Condition::Addon(p) => &p.id,
        }
    }

    /// The opaque part kept as saved, when not a built-in condition.
    pub fn addon(&self) -> Option<&Part> {
        match self {
            Condition::Addon(p) => Some(p),
            _ => None,
        }
    }

    /// `slotsTargeted`: the ghost item slots its editor offers.
    pub fn slots(&self) -> usize {
        match self {
            Condition::FluidThreshold { .. } | Condition::ItemThreshold { .. } => 1,
            Condition::RedstoneLink { .. } => 2,
            _ => 0,
        }
    }

    /// Ghost slot `i`'s stack (`getItem`).
    pub fn item(&self, i: usize) -> Option<&Stack> {
        match self {
            Condition::FluidThreshold { item, .. } | Condition::ItemThreshold { item, .. } => {
                (i == 0).then_some(item)
            }
            Condition::RedstoneLink { freq, .. } => freq.get(i),
            _ => None,
        }
    }

    /// `setItem`.
    pub fn set_item(&mut self, i: usize, stack: Stack) {
        match self {
            Condition::FluidThreshold { item, .. } | Condition::ItemThreshold { item, .. } => {
                if i == 0 {
                    *item = stack;
                }
            }
            Condition::RedstoneLink { freq, .. } => {
                if let Some(f) = freq.get_mut(i) {
                    *f = stack;
                }
            }
            _ => {}
        }
    }

    /// Whether it reads the world through [`Probes`].
    pub fn probed(&self) -> bool {
        self.probed_with(Known::NONE)
    }

    /// Whether it reads the world through [`Probes`], treating addon conditions matching
    /// `known` as runnable probes.
    pub fn probed_with(&self, known: Known) -> bool {
        match self {
            Condition::FluidThreshold { .. }
            | Condition::ItemThreshold { .. }
            | Condition::RedstoneLink { .. }
            | Condition::Unloaded => true,
            Condition::Addon(p) => (known.condition)(&p.id),
            _ => false,
        }
    }

    /// `LazyTickedScheduleCondition`'s rate: the cargo thresholds look every 20 ticks.
    pub fn lazy(&self) -> bool {
        matches!(
            self,
            Condition::FluidThreshold { .. } | Condition::ItemThreshold { .. }
        )
    }

    /// A new condition of type `id` with Create's defaults.
    pub fn of(id: &str) -> Option<Condition> {
        Some(match id {
            "delay" => Condition::Delay {
                value: 5,
                unit: TimeUnit::Seconds,
            },
            "time_of_day" => Condition::TimeOfDay {
                hour: 8,
                minute: 0,
                rotation: 5,
            },
            "fluid_threshold" => Condition::FluidThreshold {
                op: Op::Greater,
                threshold: 10,
                item: Stack::new(),
            },
            "item_threshold" => Condition::ItemThreshold {
                op: Op::Greater,
                threshold: 10,
                stacks: false,
                item: Stack::new(),
            },
            "redstone_link" => Condition::RedstoneLink {
                freq: [Stack::new(), Stack::new()],
                inverted: false,
            },
            "player_count" => Condition::PlayerCount {
                count: 1,
                exact: false,
            },
            "idle" => Condition::Idle {
                value: 5,
                unit: TimeUnit::Seconds,
            },
            "unloaded" => Condition::Unloaded,
            "powered" => Condition::Powered,
            _ => return None,
        })
    }

    /// `TimedWaitCondition.totalWaitTicks`.
    pub fn ticks(value: i32, unit: TimeUnit) -> i32 {
        value.wrapping_mul(unit.ticks_per())
    }
}

/// `TimeOfDayCondition.getRotation`: ticks between the times it is met.
pub fn rotation_ticks(index: i32) -> i64 {
    match index {
        9 => 250,
        8 => 500,
        7 => 750,
        6 => 1000,
        5 => 2000,
        4 => 3000,
        3 => 4000,
        2 => 6000,
        1 => 12000,
        _ => 24000,
    }
}

/// An entry: what to do and, for a station, the condition groups to wait on there (any
/// group, all its conditions in turn).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub instruction: Instruction,
    pub conditions: Vec<Vec<Condition>>,
}

impl Entry {
    /// Whether a train may run this entry: its instruction is executable by the port and, when
    /// that instruction takes conditions, every condition in every column is executable too.
    /// Any unknown or unavailable part pauses the train before the entry starts or is waited on,
    /// so no column wins merely because another column's condition is missing.
    pub fn runnable(&self) -> bool {
        self.runnable_with(Known::NONE)
    }

    /// Like [`Self::runnable`], allowing registered addon conditions where `known` is
    /// `true`.
    pub fn runnable_with(&self, known: Known) -> bool {
        (self.instruction.addon()).is_none_or(|p| (known.instruction)(&p.id).is_some())
            && (!self.instruction.supports_conditions_with(known)
                || self
                    .conditions
                    .iter()
                    .flatten()
                    .all(|c| c.addon().is_none_or(|p| (known.condition)(&p.id))))
    }

    /// Whether the entry has condition columns to display: an instruction that takes conditions,
    /// or any entry whose conditions include an unknown part (so unknown parts are never hidden
    /// from the editor).
    pub fn shows_conditions(&self, known: Known) -> bool {
        self.instruction.supports_conditions_with(known)
            || self
                .conditions
                .iter()
                .flatten()
                .any(|c| c.addon().is_some())
    }

    /// Every opaque addon part in this entry: instruction first, then conditions column by column.
    pub fn addon_parts(&self) -> impl Iterator<Item = &Part> {
        self.instruction.addon().into_iter().chain(
            self.conditions
                .iter()
                .flatten()
                .filter_map(Condition::addon),
        )
    }

    /// Whether a condition of group `col` can be taken off: the last one of a station stays
    /// (`ScheduleScreen.action`); an entry that waits for none needs none.
    pub fn can_remove_condition(&self, col: usize, known: Known) -> bool {
        !self.instruction.supports_conditions_with(known)
            || self.conditions.len() > 1
            || self.conditions.get(col).is_some_and(|g| g.len() > 1)
    }

    /// A station entry (`DestinationInstruction`).
    pub fn station(filter: &str, conditions: Vec<Vec<Condition>>) -> Entry {
        Entry {
            instruction: Instruction::Destination(filter.to_owned()),
            conditions,
        }
    }
}

impl Schedule {
    /// Every opaque addon part across all entries.
    pub fn addon_parts(&self) -> impl Iterator<Item = &Part> {
        self.entries.iter().flat_map(Entry::addon_parts)
    }

    /// Whether a client may have made `edited` of this schedule: every unknown part it holds is one
    /// of these, still an instruction or still a condition, none twice, and all that are gone are in
    /// `removed`, those the player took off. `read` is what a part says, whatever its bytes. The
    /// parts that `edits` takes, as an instruction or as a condition, are the client's to make,
    /// change and take off. One in `removed` that was never here was made and taken off again on the
    /// client.
    pub fn may_become<T: Eq + std::hash::Hash>(
        &self,
        edited: &Schedule,
        removed: &[Part],
        read: impl Fn(&Part) -> T,
        edits: impl Fn(PartKind, &Part) -> bool,
    ) -> bool {
        const KINDS: [PartKind; 2] = [PartKind::Instruction, PartKind::Condition];
        let edits = |kind: usize, p: &Part| edits(KINDS[kind], p);
        let key = |p: &Part| (p.raw_kind, read(p));
        // How many there are of each: instructions, conditions.
        let mut left: std::collections::HashMap<_, [usize; 2]> = Default::default();
        for (kind, p) in self.kinds_of_parts().filter(|&(k, p)| !edits(k, p)) {
            left.entry(key(p)).or_default()[kind] += 1;
        }
        let held: std::collections::HashSet<_> =
            self.kinds_of_parts().map(|(_, p)| key(p)).collect();
        let mut take = |p: &Part, kinds: &[usize]| {
            let Some(n) = left.get_mut(&key(p)) else {
                return false;
            };
            let Some(&kind) = kinds.iter().find(|&&k| n[k] > 0) else {
                return false;
            };
            n[kind] -= 1;
            true
        };
        edited
            .kinds_of_parts()
            .all(|(kind, p)| edits(kind, p) || take(p, &[kind]))
            && (removed.iter())
                .all(|p| take(p, &[0, 1]) || edits(0, p) || edits(1, p) || !held.contains(&key(p)))
            && left.values().all(|n| *n == [0, 0])
    }

    /// Every unknown part: 0 with an instruction, 1 with a condition.
    fn kinds_of_parts(&self) -> impl Iterator<Item = (usize, &Part)> {
        self.entries.iter().flat_map(|e| {
            let conditions = e.conditions.iter().flatten().filter_map(Condition::addon);
            (e.instruction.addon().into_iter().map(|p| (0, p))).chain(conditions.map(|p| (1, p)))
        })
    }

    /// The condition at `place` (its entry, column and row) takes `stacks` in its ghost slots;
    /// nothing changes where there is none, or one without slots.
    pub fn set_items(&mut self, place: [usize; 3], stacks: &[Stack]) {
        let [entry, col, row] = place;
        let column = self
            .entries
            .get_mut(entry)
            .and_then(|e| e.conditions.get_mut(col));
        if let Some(condition) = column.and_then(|c| c.get_mut(row)) {
            for (i, stack) in stacks.iter().enumerate() {
                condition.set_item(i, stack.clone());
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Schedule {
    pub entries: Vec<Entry>,
    pub cyclic: bool,
    /// `savedProgress`: the entry a train given this schedule starts at.
    pub saved_progress: usize,
}

/// `new Schedule()`: empty and cyclic.
impl Default for Schedule {
    fn default() -> Self {
        Schedule {
            entries: Vec::new(),
            cyclic: true,
            saved_progress: 0,
        }
    }
}

/// `ScheduleRuntime.State`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    PreTransit,
    InTransit,
    PostTransit,
}

/// What the train must do after a tick of its schedule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Order {
    Nothing,
    /// Find the nearest free station matching this filter and go there
    /// (`instruction.start` → `findPathTo`); answer with [`Runtime::started`],
    /// [`Runtime::already_there`] or [`Runtime::no_path`].
    Navigate(String),
    /// A package instruction: go to the nearest of these stations, answered the same way.
    NavigateTo(Vec<Place>),
    /// `ChangeThrottleInstruction`: the train's throttle is now this many percent.
    Throttle(i32),
    /// It is to go somewhere and waits: no conductor drives the train either way.
    NoConductor,
    /// `DeliverPackagesInstruction`: no station takes the packages aboard, the first of which
    /// goes to this address.
    NoPackageTarget(String),
}

/// What the glue measured for one train before the tick, for its current entry: each probed
/// condition's measure by (group, row) (items or full stacks, fluid in millibuckets, 1 for a
/// powered link network or an unloaded station, else 0), and for a package instruction the
/// stations it may go to and the address of the first package aboard, if any.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Probes {
    pub measures: Vec<((usize, usize), i32)>,
    pub packages: Option<(Vec<Place>, Option<String>)>,
    /// What the current entry's instruction of another mod does, when it was asked.
    pub start: Option<Start>,
}

/// What an instruction of another mod does (`ScheduleInstruction.start`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Start {
    /// It is done: on to the next entry.
    Next,
    /// It can't yet: asked again after [`INTERVAL`] (`startCooldown`). Nobody is told.
    Retry,
    /// To the nearest station matching this filter, or the nearest of these stations.
    Named(String),
    To(Vec<Place>),
}

impl Probes {
    fn measure(&self, at: (usize, usize)) -> i32 {
        self.measured(at).unwrap_or(0)
    }

    /// The measure taken at `at`, or `None` if the glue took none (an addon condition whose
    /// callback was not asked).
    fn measured(&self, at: (usize, usize)) -> Option<i32> {
        self.measures
            .iter()
            .find(|(k, _)| *k == at)
            .map(|(_, v)| *v)
    }
}

/// What the conditions read of the world each tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Inputs {
    /// Ticks since the train's carriages last exchanged cargo.
    pub idle_cargo: i32,
    /// The level's day time (`getDayTime`).
    pub day_time: i64,
    /// Players seated on the train (`countPlayerPassengers`).
    pub players: i32,
    /// The station it stands at has a redstone signal.
    pub powered: bool,
    /// A conductor drives it one way or the other (`hasForwardConductor() ||
    /// hasBackwardConductor()`); without one, no station instruction sets off.
    pub conductor: bool,
}

/// `ScheduleRuntime`: where the train is in its schedule.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Runtime {
    pub current: usize,
    pub state: State,
    pub paused: bool,
    pub completed: bool,
    pub cooldown: i32,
    /// Per condition group: how many of its conditions are met, and the current one's ticks.
    pub progress: Vec<(usize, i32)>,
    /// `CurrentDisplay`: what the first group's cargo threshold last counted, for display links.
    pub counted: Option<i32>,
    pub ticks_in_transit: i32,
    /// `currentTitle`: set by a title instruction.
    pub title: String,
    /// `isAutoSchedule`: given by a station, not by a player (it is not handed back).
    pub auto: bool,
    /// `predictionTicks`: each entry's last transit time in ticks ([`TBD`] until known).
    pub predictions: Vec<i32>,
    /// `displayLinkUpdateRequested`: the station's display links should refresh.
    pub display_update: bool,
}

/// `ScheduleRuntime.TBD` and `INVALID`: a transit time not known yet, and a time that cannot
/// be told.
pub const TBD: i32 = -1;
pub const INVALID: i32 = -2;

/// `TrainDeparturePrediction` (without its train): ticks until the train is at `destination`
/// (a station's name, or the filter of an entry to come), and the schedule's title then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prediction {
    pub ticks: i32,
    pub title: String,
    pub destination: String,
}

/// What `submitPredictions` reads of the train: the station it stands at, and its destination
/// with the distance left and the distance it set off with (`distanceStartedAt`), and its speed
/// (`min(throttle * maxSpeed, (maxSpeed + maxTurnSpeed) / 2)`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Whereabouts {
    pub station: Option<String>,
    pub destination: Option<(String, f64, f64)>,
    pub speed: f64,
}

impl Runtime {
    /// `setSchedule`: from its saved progress, running.
    pub fn new() -> Runtime {
        Runtime::default()
    }

    /// `setSchedule(schedule, auto)`.
    pub fn for_schedule(schedule: &Schedule, auto: bool) -> Runtime {
        Runtime {
            current: schedule
                .saved_progress
                .min(schedule.entries.len().saturating_sub(1)),
            auto,
            predictions: vec![TBD; schedule.entries.len()],
            display_update: true,
            ..Runtime::default()
        }
    }

    /// `submitPredictions`: when the train is next at each station of its schedule, from the
    /// transit times it measured and the delays it waits.
    pub fn predict(&self, schedule: &Schedule, at: &Whereabouts) -> Vec<Prediction> {
        self.predict_with(schedule, at, Known::NONE)
    }

    /// Like [`Self::predict`], counting entries with registered addon conditions where
    /// `known` is `true` as runnable.
    pub fn predict_with(
        &self,
        schedule: &Schedule,
        at: &Whereabouts,
        known: Known,
    ) -> Vec<Prediction> {
        let mut out: Vec<Option<Prediction>> = Vec::new();
        let count = schedule.entries.len();
        let mut time: i32 = 0;
        let current = self.current;
        if self.state == State::PostTransit || current >= count {
            if let Some(station) = &at.station {
                out.push(self.prediction(schedule, current, station, &self.title, 0));
            }
            let stay = stay_duration_with(schedule, current, known);
            time = if stay == INVALID {
                INVALID
            } else {
                time.wrapping_add(stay)
            };
        } else if let Some((name, distance, started)) = &at.destination {
            // `(int) (distance / speed) * 2`, in Java's arithmetic.
            let mut remaining = java_int(distance / at.speed).wrapping_mul(2);
            if self.predictions.len() > current && *started != 0.0 {
                let mut predicted = self.predictions[current] as f32;
                if predicted > 0.0 {
                    predicted *= (distance / started).clamp(0.0, 1.0) as f32;
                    remaining = remaining.wrapping_add(predicted as i32) / 2;
                }
            }
            time = time.wrapping_add(remaining);
            out.push(self.prediction(schedule, current, name, &self.title, time));
            let stay = stay_duration_with(schedule, current, known);
            time = if stay != INVALID {
                time.wrapping_add(stay)
            } else {
                INVALID
            };
        } else {
            time = self.predict_entry(schedule, current, &self.title, time, &mut out, known);
        }
        let mut title = self.title.clone();
        for i in 1..count {
            let index = (i + current) % count;
            if index == 0 && !schedule.cyclic {
                break;
            }
            // An unrunnable entry pauses the train here: no ETA can be predicted at or after it.
            if !schedule.entries[index].runnable_with(known) {
                time = INVALID;
                continue;
            }
            if let Instruction::Rename(t) = &schedule.entries[index].instruction {
                title.clone_from(t);
                continue;
            }
            time = self.predict_entry(schedule, index, &title, time, &mut out, known);
        }
        out.into_iter().flatten().collect()
    }

    /// `predictForEntry`.
    fn predict_entry(
        &self,
        schedule: &Schedule,
        index: usize,
        title: &str,
        mut time: i32,
        out: &mut Vec<Option<Prediction>>,
        known: Known,
    ) -> i32 {
        let Some(entry) = schedule.entries.get(index) else {
            return time;
        };
        if !entry.runnable_with(known) {
            return INVALID;
        }
        let Instruction::Destination(filter) = &entry.instruction else {
            return time;
        };
        if self.predictions.len() <= self.current {
            return time;
        }
        let stay = stay_duration_with(schedule, index, known);
        if time < 0 {
            out.push(self.prediction(schedule, index, filter, title, time));
            return time.min(stay);
        }
        let predicted = self.predictions.get(index).copied().unwrap_or(TBD);
        time = time.wrapping_add(predicted);
        if predicted == TBD {
            time = TBD;
        }
        out.push(self.prediction(schedule, index, filter, title, time));
        if time != TBD {
            time = time.wrapping_add(stay);
        }
        if stay == INVALID {
            time = INVALID;
        }
        time
    }

    /// `createPrediction`: none for an `INVALID` time; the title is the next station
    /// instruction's filter without its `*` when the schedule has none.
    fn prediction(
        &self,
        schedule: &Schedule,
        index: usize,
        destination: &str,
        title: &str,
        ticks: i32,
    ) -> Option<Prediction> {
        if ticks == INVALID {
            return None;
        }
        let size = schedule.entries.len();
        let mut index = index;
        if index >= size {
            if !schedule.cyclic {
                return Some(Prediction {
                    ticks,
                    title: " ".to_owned(),
                    destination: destination.to_owned(),
                });
            }
            index %= size.max(1);
        }
        let mut text = title.to_owned();
        if text.trim().is_empty() {
            for i in 1..size {
                let j = (index + i) % size;
                if let Instruction::Destination(f) = &schedule.entries[j].instruction {
                    text = f.replace('*', "").trim().to_owned();
                    break;
                }
            }
        }
        Some(Prediction {
            ticks,
            title: text,
            destination: destination.to_owned(),
        })
    }

    /// `tick`: `navigating` while the train has a destination.
    pub fn tick(
        &mut self,
        schedule: &Schedule,
        navigating: bool,
        inputs: Inputs,
        probes: &Probes,
    ) -> Order {
        self.tick_with(schedule, navigating, inputs, probes, Known::NONE)
    }

    /// Like [`Self::tick`], allowing registered addon conditions where `known` is
    /// `true`.
    pub fn tick_with(
        &mut self,
        schedule: &Schedule,
        navigating: bool,
        inputs: Inputs,
        probes: &Probes,
        known: Known,
    ) -> Order {
        if self.paused {
            return Order::Nothing;
        }
        if navigating {
            self.ticks_in_transit = self.ticks_in_transit.saturating_add(1);
            return Order::Nothing;
        }
        if self.end_reached(schedule) {
            return Order::Nothing;
        }
        let cooling = self.cooldown > 0;
        self.cooldown -= 1;
        if cooling {
            return Order::Nothing;
        }
        match self.state {
            State::InTransit => Order::Nothing,
            State::PostTransit => {
                self.tick_conditions_with(schedule, inputs, probes, known);
                Order::Nothing
            }
            State::PreTransit => self.start_current_with(schedule, inputs.conductor, probes, known),
        }
    }

    /// The conditions the glue must measure before this tick: (group, row) of each group's
    /// current condition that reads the world, when it will be looked at (a cargo threshold
    /// every 20 ticks, `LazyTickedScheduleCondition`).
    pub fn probes_wanted(&self, schedule: &Schedule) -> Vec<(usize, usize)> {
        self.probes_wanted_with(schedule, Known::NONE)
    }

    /// Like [`Self::probes_wanted`], also returning registered addon conditions where
    /// `known` is `true`.
    pub fn probes_wanted_with(&self, schedule: &Schedule, known: Known) -> Vec<(usize, usize)> {
        if self.paused || self.state != State::PostTransit || self.cooldown > 0 {
            return Vec::new();
        }
        let Some(entry) = schedule.entries.get(self.current) else {
            return Vec::new();
        };
        if !entry.runnable_with(known) || !entry.instruction.supports_conditions_with(known) {
            return Vec::new();
        }
        // `tickConditions` resets progress kept for another entry's columns.
        let fresh = self.progress.len() != entry.conditions.len();
        let mut wanted = Vec::new();
        for (g, group) in entry.conditions.iter().enumerate() {
            let (done, time) = if fresh { (0, 0) } else { self.progress[g] };
            // `tickConditions` moves on at the first completed group: no later group is looked
            // at this tick.
            let Some(c) = group.get(done) else {
                break;
            };
            if c.probed_with(known) && (!c.lazy() || time % LAZY == 0) {
                wanted.push((g, done));
            }
        }
        wanted
    }

    /// Whether the glue must find out what the current instruction does before this tick
    /// ([`Instruction::asked`]).
    pub fn start_wanted(&self, schedule: &Schedule) -> bool {
        self.start_wanted_with(schedule, Known::NONE)
    }

    /// Like [`Self::start_wanted`], allowing registered addon conditions where `known`
    /// is `true`.
    pub fn start_wanted_with(&self, schedule: &Schedule, known: Known) -> bool {
        !self.paused
            && self.state == State::PreTransit
            && self.cooldown <= 0
            && schedule
                .entries
                .get(self.current)
                .is_some_and(|e| e.instruction.asked() && e.runnable_with(known))
    }

    /// `startCurrentInstruction`: a station is looked for; a title or throttle takes effect
    /// and the next entry follows. A station or package instruction first wants a conductor
    /// (`status.missingConductor`): without one it waits and looks again (`startCooldown`).
    pub(crate) fn start_current_with(
        &mut self,
        schedule: &Schedule,
        conductor: bool,
        probes: &Probes,
        known: Known,
    ) -> Order {
        if self.end_reached(schedule) {
            return Order::Nothing;
        }
        // Pause before executing any entry that holds an unknown/unavailable part.
        if !schedule.entries[self.current].runnable_with(known) {
            self.paused = true;
            return Order::Nothing;
        }
        let instruction = &schedule.entries[self.current].instruction;
        if !conductor
            && matches!(
                instruction,
                Instruction::Destination(_)
                    | Instruction::DeliverPackages
                    | Instruction::FetchPackages(_)
            )
        {
            self.no_path();
            return Order::NoConductor;
        }
        match instruction {
            Instruction::Destination(filter) => Order::Navigate(filter.clone()),
            // `DeliverPackagesInstruction.start`: no station takes the packages aboard: wait
            // and look again, or with none aboard, on to the next entry.
            Instruction::DeliverPackages => match &probes.packages {
                Some((stations, _)) if !stations.is_empty() => Order::NavigateTo(stations.clone()),
                Some((_, Some(address))) => {
                    self.no_path();
                    Order::NoPackageTarget(address.clone())
                }
                None => {
                    self.no_path();
                    Order::Nothing
                }
                Some((_, None)) => {
                    self.state = State::PreTransit;
                    self.current += 1;
                    Order::Nothing
                }
            },
            // `FetchPackagesInstruction.start`: no station has packages for it: on to the
            // next entry after a wait.
            Instruction::FetchPackages(_) => match &probes.packages {
                Some((stations, _)) if !stations.is_empty() => Order::NavigateTo(stations.clone()),
                _ => {
                    self.no_path();
                    self.state = State::PreTransit;
                    self.current += 1;
                    Order::Nothing
                }
            },
            Instruction::Rename(title) => {
                self.title.clone_from(title);
                self.state = State::PreTransit;
                self.current += 1;
                Order::Nothing
            }
            Instruction::Throttle(p) => {
                self.state = State::PreTransit;
                self.current += 1;
                Order::Throttle(*p)
            }
            Instruction::Addon(_) => match &probes.start {
                Some(Start::Named(_) | Start::To(_)) if !conductor => {
                    self.no_path();
                    Order::NoConductor
                }
                Some(Start::Named(filter)) => Order::Navigate(filter.clone()),
                Some(Start::To(stations)) => Order::NavigateTo(stations.clone()),
                Some(Start::Next) => {
                    self.state = State::PreTransit;
                    self.current += 1;
                    Order::Nothing
                }
                Some(Start::Retry) => {
                    self.no_path();
                    Order::Nothing
                }
                None => Order::Nothing,
            },
        }
    }

    /// `checkEndOfScheduleReached`.
    fn end_reached(&mut self, schedule: &Schedule) -> bool {
        if self.current < schedule.entries.len() {
            return false;
        }
        self.current = 0;
        if !schedule.cyclic {
            self.paused = true;
            self.completed = true;
        }
        true
    }

    /// The train set off for the station it was told.
    pub fn started(&mut self) {
        self.state = State::InTransit;
        self.ticks_in_transit = 0;
    }

    /// The matching station is the one it stands at: arrived at once.
    pub fn already_there(&mut self, schedule: &Schedule) {
        self.state = State::InTransit;
        self.arrived(schedule);
    }

    /// No matching station could be reached: try again after [`INTERVAL`] (`startCooldown`).
    pub fn no_path(&mut self) {
        self.cooldown = INTERVAL;
    }

    /// `destinationReached`: wait on the entry's conditions.
    pub fn arrived(&mut self, schedule: &Schedule) {
        if self.state != State::InTransit {
            return;
        }
        self.state = State::PostTransit;
        self.progress.clear();
        self.counted = None;
        self.display_update = true;
        // The transit time measured, averaged with the last one.
        if self.ticks_in_transit > 0
            && let Some(p) = self.predictions.get_mut(self.current)
        {
            if *p > 0 {
                self.ticks_in_transit = (*p + self.ticks_in_transit) / 2;
            }
            *p = self.ticks_in_transit;
        }
        if let Some(entry) = schedule.entries.get(self.current) {
            self.progress = vec![(0, 0); entry.conditions.len()];
        }
    }

    /// `transitInterrupted`.
    pub fn interrupted(&mut self) {
        if self.state == State::InTransit {
            self.state = State::PreTransit;
            self.cooldown = 0;
        }
    }

    /// `tickConditions`: the first group whose conditions are all met moves on to the next
    /// entry; each group advances its current condition by one tick.
    fn tick_conditions_with(
        &mut self,
        schedule: &Schedule,
        inputs: Inputs,
        probes: &Probes,
        known: Known,
    ) {
        let entry = &schedule.entries[self.current];
        // Pause before evaluating conditions if any part in any column is unavailable;
        // preserve existing condition progress untouched.
        if !entry.runnable_with(known) {
            self.paused = true;
            return;
        }
        if !entry.instruction.supports_conditions_with(known) {
            self.state = State::PreTransit;
            self.current += 1;
            return;
        }
        if self.progress.len() != entry.conditions.len() {
            self.progress = vec![(0, 0); entry.conditions.len()];
            self.counted = None;
        }
        for (g, (group, (done, time))) in entry
            .conditions
            .iter()
            .zip(self.progress.iter_mut())
            .enumerate()
        {
            if *done >= group.len() {
                self.state = State::PreTransit;
                self.current += 1;
                return;
            }
            let measure = probes.measure((g, *done));
            // `requestDisplayIfNecessary`: the first group's status shows a new time.
            let timed = |time: i32, total: i32| {
                let left = total.wrapping_sub(time);
                (left < 20 * 60 && left % 100 == 0) || (left >= 20 * 60 && left % (20 * 60) == 0)
            };
            let first = g == 0;
            let met = match &group[*done] {
                Condition::Delay { value, unit } => {
                    let total = Condition::ticks(*value, *unit);
                    if *time >= total {
                        true
                    } else {
                        self.display_update |= first && timed(*time, total);
                        *time = time.saturating_add(1);
                        false
                    }
                }
                Condition::Idle { value, unit } => {
                    *time = inputs.idle_cargo;
                    let total = Condition::ticks(*value, *unit);
                    self.display_update |= first && timed(*time, total);
                    inputs.idle_cargo > total
                }
                Condition::TimeOfDay {
                    hour,
                    minute,
                    rotation,
                } => {
                    let r = rotation_ticks(*rotation);
                    let day = inputs.day_time.rem_euclid(r);
                    let target = ((i64::from((hour + 18) % 24)) * 1000
                        + (f64::from(*minute) / 60.0 * 1000.0).ceil() as i64)
                        % r;
                    let diff = day - target;
                    (0..=40).contains(&diff)
                }
                Condition::PlayerCount { count, exact } => {
                    // `PrevPlayerCount` (kept in the condition's time): a change shows.
                    self.display_update |= first && *time != inputs.players;
                    *time = inputs.players;
                    if *exact {
                        inputs.players == *count
                    } else {
                        inputs.players >= *count
                    }
                }
                Condition::Powered => inputs.powered,
                // `LazyTickedScheduleCondition`: looked at every 20 ticks.
                c @ (Condition::ItemThreshold { op, threshold, .. }
                | Condition::FluidThreshold { op, threshold, .. }) => {
                    let unit = if matches!(c, Condition::FluidThreshold { .. }) {
                        1000
                    } else {
                        1
                    };
                    let looked = *time % LAZY == 0;
                    let met = looked && op.test(measure, threshold.wrapping_mul(unit));
                    if first && looked && self.counted != Some(measure / unit) {
                        self.counted = Some(measure / unit);
                        self.display_update = true;
                    }
                    if !met {
                        *time = if looked { 1 } else { time.saturating_add(1) };
                    }
                    met
                }
                Condition::RedstoneLink { inverted, .. } => (measure != 0) != *inverted,
                Condition::Unloaded => measure != 0,
                // Registered (unregistered parts paused above). A condition the glue asked
                // nothing of this tick neither waits nor completes.
                Condition::Addon(_) => match probes.measured((g, *done)) {
                    Some(WAIT_COMPLETE) => true,
                    Some(_) => {
                        *time = time.saturating_add(1);
                        false
                    }
                    None => false,
                },
            };
            if met {
                *done += 1;
                *time = 0;
                if first {
                    self.counted = None;
                    self.display_update = true;
                }
            }
        }
    }
}

/// `estimateStayDuration`: the ticks the train waits at entry `index`: the first condition
/// group made only of delays (their sum), else [`INVALID`] (past the end: the first entry's of a
/// cyclic schedule).
pub fn stay_duration(schedule: &Schedule, index: usize) -> i32 {
    stay_duration_with(schedule, index, Known::NONE)
}

/// Like [`stay_duration`], counting entries with registered addon conditions where
/// `known` is `true` as runnable (their columns are not delays, so they are skipped).
pub fn stay_duration_with(schedule: &Schedule, index: usize, known: Known) -> i32 {
    let mut index = index;
    if index >= schedule.entries.len() {
        if !schedule.cyclic {
            return INVALID;
        }
        index = 0;
    }
    let Some(entry) = schedule.entries.get(index) else {
        return INVALID;
    };
    if !entry.runnable_with(known) {
        return INVALID;
    }
    'groups: for group in &entry.conditions {
        let mut total: i32 = 0;
        for c in group {
            let Condition::Delay { value, unit } = c else {
                continue 'groups;
            };
            total = total.wrapping_add(Condition::ticks(*value, *unit));
        }
        return total;
    }
    INVALID
}

/// How much of [`stay_duration`] a train waiting at its current entry has stayed: in the group
/// that is taken from, the delays it has met and the current one's ticks (`ConditionProgress`,
/// `ConditionContext`'s `Time`). `None` unless it waits there (`POST_TRANSIT`) and the entry has
/// a group made only of delays. Create's predictions leave this out (they count the whole stay);
/// a mod that counts the stay down reads it.
pub fn stayed(schedule: &Schedule, runtime: &Runtime) -> Option<i32> {
    stayed_with(schedule, runtime, Known::NONE)
}

/// Like [`stayed`], counting entries with registered addon conditions where `known` is
/// `true` as runnable.
pub fn stayed_with(schedule: &Schedule, runtime: &Runtime, known: Known) -> Option<i32> {
    if runtime.state != State::PostTransit {
        return None;
    }
    let entry = schedule.entries.get(runtime.current)?;
    if !entry.runnable_with(known) {
        return None;
    }
    let (g, group) = entry
        .conditions
        .iter()
        .enumerate()
        .find(|(_, group)| group.iter().all(|c| matches!(c, Condition::Delay { .. })))?;
    let (done, time) = runtime.progress.get(g).copied().unwrap_or((0, 0));
    let met = group.iter().take(done).fold(0i32, |sum, c| match c {
        Condition::Delay { value, unit } => sum.wrapping_add(Condition::ticks(*value, *unit)),
        _ => sum,
    });
    Some(if done < group.len() {
        met.wrapping_add(time)
    } else {
        met
    })
}

/// Java's `(int) d`: NaN is 0, out of range saturates.
fn java_int(d: f64) -> i32 {
    if d.is_nan() { 0 } else { d as i32 }
}

/// A station name filter as Create's schedule offers it ("Use * as a text wildcard"): `*`
/// stands for any text, everything else matches itself.
pub fn station_matches(filter: &str, name: &str) -> bool {
    let parts: Vec<&str> = filter.split('*').collect();
    if parts.len() == 1 {
        return filter == name;
    }
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !name.starts_with(first) || name.len() < first.len() + last.len() || !name.ends_with(last) {
        return false;
    }
    let mut rest = &name[first.len()..name.len() - last.len()];
    for part in &parts[1..parts.len() - 1] {
        match rest.find(part) {
            Some(i) => rest = &rest[i + part.len()..],
            None => return false,
        }
    }
    true
}

/// A station as the schedule's editor knows it: its name, how far it is from the player, and the
/// track network it is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownStation {
    pub name: String,
    pub distance: i32,
    pub network: u32,
}

/// `ScheduleScreen.getViableStations`: the stations offered for the stop `edited` (none for a new
/// one), nearest first. They are on the networks the schedule's other stops can all be found on,
/// or on any where there is no such network.
pub fn viable_stations(
    schedule: &Schedule,
    edited: Option<usize>,
    known: &[KnownStation],
) -> Vec<String> {
    let mut networks: BTreeSet<u32> = known.iter().map(|k| k.network).collect();
    for (i, e) in schedule.entries.iter().enumerate() {
        let Instruction::Destination(filter) = &e.instruction else {
            continue;
        };
        if edited == Some(i) || filter.trim().is_empty() {
            continue;
        }
        networks.retain(|n| {
            (known.iter()).any(|k| k.network == *n && station_matches(filter, &k.name))
        });
    }
    let mut viable: Vec<&KnownStation> = (known.iter())
        .filter(|k| networks.is_empty() || networks.contains(&k.network))
        .collect();
    viable.sort_by_key(|k| k.distance);
    let mut seen = BTreeSet::new();
    (viable.into_iter())
        .filter(|k| seen.insert(&k.name))
        .map(|k| k.name.clone())
        .collect()
}

/// `DestinationSuggestions.updateCommandInfo`: the names that go on from `typed`, the text before
/// the cursor.
pub fn suggested_stations<'a>(viable: &'a [String], typed: &str) -> Vec<&'a str> {
    let start = typed.to_lowercase();
    (viable.iter().map(String::as_str))
        .filter(|name| *name != typed && name.to_lowercase().starts_with(&start))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stations_are_offered_as_the_other_stops_allow() {
        let known: Vec<KnownStation> = [
            ("Mine", 90, 0),
            ("Mill", 40, 0),
            ("Mine", 10, 0),
            ("Market", 5, 1),
            ("mint", 7, 0),
        ]
        .into_iter()
        .map(|(name, distance, network)| KnownStation {
            name: name.to_owned(),
            distance,
            network,
        })
        .collect();
        let stops = |filters: &[&str]| Schedule {
            entries: (filters.iter())
                .map(|f| Entry {
                    instruction: Instruction::Destination((*f).to_owned()),
                    conditions: Vec::new(),
                })
                .collect(),
            ..Default::default()
        };
        let all = ["Market", "mint", "Mine", "Mill"];
        assert_eq!(viable_stations(&stops(&[]), None, &known), all);
        assert_eq!(viable_stations(&stops(&["Market"]), Some(0), &known), all);
        assert_eq!(viable_stations(&stops(&[" "]), None, &known), all);
        assert_eq!(viable_stations(&stops(&["Nowhere"]), None, &known), all);
        let viable = viable_stations(&stops(&["Mi*l"]), None, &known);
        assert_eq!(viable, ["mint", "Mine", "Mill"]);
        assert_eq!(suggested_stations(&viable, ""), ["mint", "Mine", "Mill"]);
        assert_eq!(suggested_stations(&viable, "MIN"), ["mint", "Mine"]);
        assert_eq!(suggested_stations(&viable, "Mine"), Vec::<&str>::new());
        assert_eq!(suggested_stations(&viable, "ine"), Vec::<&str>::new());
    }

    fn none() -> Probes {
        Probes::default()
    }

    #[test]
    fn stacks_go_into_the_condition_at_their_place_or_nowhere() {
        let mut s = Schedule {
            entries: vec![Entry::station(
                "A",
                vec![
                    vec![Condition::of("delay").unwrap()],
                    vec![
                        Condition::of("delay").unwrap(),
                        Condition::of("redstone_link").unwrap(),
                    ],
                ],
            )],
            ..Schedule::default()
        };
        let (before, stacks) = (s.clone(), [vec![1], vec![2], vec![3]].map(Stack::from));
        for place in [[1, 0, 0], [0, 2, 0], [0, 1, 2], [0, 1, 0], [usize::MAX; 3]] {
            s.set_items(place, &stacks);
            assert_eq!(s, before, "{place:?}");
        }
        s.set_items([0, 1, 1], &stacks);
        let link = &s.entries[0].conditions[1][1];
        let got = [0, 1, 2].map(|i| link.item(i));
        assert_eq!(got, [Some(&stacks[0]), Some(&stacks[1]), None]);
        assert_eq!(s.entries[0].conditions[0], before.entries[0].conditions[0]);
    }

    fn idle(n: i32) -> Inputs {
        Inputs {
            idle_cargo: n,
            conductor: true,
            ..Inputs::default()
        }
    }

    fn shuttle(cyclic: bool) -> Schedule {
        Schedule {
            entries: vec![
                Entry::station(
                    "Depot",
                    vec![vec![Condition::Delay {
                        value: 5,
                        unit: TimeUnit::Seconds,
                    }]],
                ),
                Entry::station(
                    "Mine, Platform *",
                    vec![
                        vec![Condition::Idle {
                            value: 3,
                            unit: TimeUnit::Seconds,
                        }],
                        vec![Condition::Delay {
                            value: 1,
                            unit: TimeUnit::Minutes,
                        }],
                    ],
                ),
            ],
            cyclic,
            saved_progress: 0,
        }
    }

    #[test]
    fn a_shuttle_goes_waits_and_starts_over() {
        let s = shuttle(true);
        let mut r = Runtime::new();
        assert_eq!(
            r.tick(&s, false, idle(0), &none()),
            Order::Navigate("Depot".into())
        );
        // No path: it looks again 40 ticks later.
        r.no_path();
        let asks = (0..41)
            .filter(|_| r.tick(&s, false, idle(0), &none()) != Order::Nothing)
            .count();
        assert_eq!(asks, 1);
        r.started();
        for _ in 0..30 {
            assert_eq!(r.tick(&s, true, idle(0), &none()), Order::Nothing);
        }
        assert_eq!(r.ticks_in_transit, 30);
        r.arrived(&s);
        // 5 s: 100 ticks counting, the 101st sees it done, the next moves on.
        let mut ticks = 0;
        while r.current == 0 {
            r.tick(&s, false, idle(0), &none());
            ticks += 1;
        }
        assert_eq!(ticks, 102);
        assert_eq!(
            r.tick(&s, false, idle(0), &none()),
            Order::Navigate("Mine, Platform *".into())
        );
        r.started();
        r.arrived(&s);
        // Cargo idle for more than 3 s ends the wait before the minute.
        let mut ticks = 0;
        while r.current == 1 {
            r.tick(&s, false, idle(ticks), &none());
            ticks += 1;
        }
        assert!(ticks < 70, "{ticks}");
        // Cyclic: back to the first entry.
        assert_eq!(r.tick(&s, false, idle(0), &none()), Order::Nothing);
        assert_eq!(r.current, 0);
        assert!(!r.paused);
        assert_eq!(
            r.tick(&s, false, idle(0), &none()),
            Order::Navigate("Depot".into())
        );
    }

    #[test]
    fn a_one_way_schedule_completes() {
        let s = shuttle(false);
        let mut r = Runtime {
            current: 2,
            ..Runtime::new()
        };
        assert_eq!(r.tick(&s, false, idle(0), &none()), Order::Nothing);
        assert!(r.paused && r.completed);
    }

    #[test]
    fn titles_and_throttles_take_effect_at_once() {
        let s = Schedule {
            entries: vec![
                Entry {
                    instruction: Instruction::Rename("Express".into()),
                    conditions: Vec::new(),
                },
                Entry {
                    instruction: Instruction::Throttle(50),
                    conditions: Vec::new(),
                },
                Entry::station("Depot", vec![vec![Condition::Powered]]),
            ],
            cyclic: false,
            saved_progress: 0,
        };
        let mut r = Runtime::new();
        assert_eq!(r.tick(&s, false, idle(0), &none()), Order::Nothing);
        assert_eq!(r.title, "Express");
        assert_eq!(r.tick(&s, false, idle(0), &none()), Order::Throttle(50));
        assert_eq!(
            r.tick(&s, false, idle(0), &none()),
            Order::Navigate("Depot".into())
        );
        r.already_there(&s);
        // Unpowered it waits; powered it is done.
        for _ in 0..10 {
            r.tick(&s, false, idle(0), &none());
        }
        assert_eq!(r.current, 2);
        let on = Inputs {
            powered: true,
            conductor: true,
            ..Inputs::default()
        };
        r.tick(&s, false, on, &none());
        r.tick(&s, false, on, &none());
        assert_eq!(r.current, 3);
    }

    #[test]
    fn time_of_day_and_passengers() {
        // 8:00 is day time 2000 (`(8 + 18) % 24 * 1000`), met for 40 ticks each day.
        let s = Schedule {
            entries: vec![Entry::station(
                "A",
                vec![
                    vec![Condition::TimeOfDay {
                        hour: 8,
                        minute: 0,
                        rotation: 0,
                    }],
                    vec![Condition::PlayerCount {
                        count: 2,
                        exact: true,
                    }],
                ],
            )],
            cyclic: true,
            saved_progress: 0,
        };
        let at = |day_time, players| Inputs {
            day_time,
            players,
            conductor: true,
            ..Inputs::default()
        };
        let mut r = Runtime::new();
        r.tick(&s, false, at(0, 0), &none());
        r.already_there(&s);
        r.tick(&s, false, at(1999, 3), &none());
        r.tick(&s, false, at(1999, 3), &none());
        assert_eq!(r.current, 0);
        r.tick(&s, false, at(24_000 + 2010, 0), &none());
        r.tick(&s, false, at(24_000 + 2011, 0), &none());
        assert_eq!(r.current, 1);
        let mut r = Runtime::new();
        r.tick(&s, false, at(0, 0), &none());
        r.already_there(&s);
        r.tick(&s, false, at(0, 2), &none());
        r.tick(&s, false, at(0, 2), &none());
        assert_eq!(r.current, 1);
    }

    #[test]
    fn cargo_thresholds_look_every_20_ticks() {
        let s = Schedule {
            entries: vec![Entry::station(
                "A",
                vec![
                    vec![Condition::ItemThreshold {
                        op: Op::Greater,
                        threshold: 10,
                        stacks: false,
                        item: Stack::new(),
                    }],
                    vec![Condition::FluidThreshold {
                        op: Op::Less,
                        threshold: 2,
                        item: Stack::new(),
                    }],
                ],
            )],
            cyclic: true,
            saved_progress: 0,
        };
        let mut r = Runtime::new();
        r.tick(&s, false, idle(0), &none());
        r.already_there(&s);
        // Looked at once at arrival: 5 items, 3000 mB: neither met.
        let at = |items, fluid| Probes {
            measures: vec![((0, 0), items), ((1, 0), fluid)],
            ..Probes::default()
        };
        assert_eq!(r.probes_wanted(&s), vec![(0, 0), (1, 0)]);
        r.tick(&s, false, idle(0), &at(5, 3000));
        assert_eq!(r.current, 0);
        // Not looked at again for 19 ticks, whatever the cargo.
        for _ in 0..19 {
            assert!(r.probes_wanted(&s).is_empty());
            r.tick(&s, false, idle(0), &at(11, 0));
        }
        assert_eq!(r.current, 0);
        assert_eq!(r.probes_wanted(&s), vec![(0, 0), (1, 0)]);
        r.tick(&s, false, idle(0), &at(11, 3000));
        r.tick(&s, false, idle(0), &none());
        assert_eq!(r.current, 1);
    }

    #[test]
    fn only_a_stations_last_condition_cannot_be_taken_off() {
        let unknown = || Condition::Addon(Part::new("mymod:wait", Vec::new()));
        let mut e = Entry::station("A", vec![vec![unknown()]]);
        assert!(!e.can_remove_condition(0, Known::NONE));
        e.instruction = Instruction::Rename("Express".into());
        assert!(e.can_remove_condition(0, Known::NONE), "it waits for none");
        e.instruction = Instruction::Destination("A".into());
        e.conditions[0].push(Condition::Powered);
        assert!(e.can_remove_condition(0, Known::NONE));
        e.conditions = vec![vec![unknown()], vec![Condition::Powered]];
        assert!(e.can_remove_condition(1, Known::NONE));

        // Another mod's instruction that takes conditions keeps its last one too.
        let waits = Known {
            instruction: &|id: &str| Some(id == "m:waits"),
            ..Known::NONE
        };
        let of = |id: &str| Entry {
            instruction: Instruction::Addon(Part::new(id, Vec::new())),
            conditions: vec![vec![Condition::Powered]],
        };
        assert!(!of("m:waits").can_remove_condition(0, waits));
        assert!(of("m:title").can_remove_condition(0, waits));
        assert!(of("m:waits").can_remove_condition(0, Known::NONE));
    }

    #[test]
    fn a_cargo_threshold_keeps_what_it_last_counted_for_display_links() {
        let threshold = Condition::ItemThreshold {
            op: Op::Greater,
            threshold: 10,
            stacks: false,
            item: Stack::new(),
        };
        let mut s = Schedule {
            entries: vec![Entry::station(
                "A",
                vec![vec![threshold, Condition::Powered]],
            )],
            cyclic: true,
            saved_progress: 0,
        };
        s.entries.push(Entry::station("B", Vec::new()));
        let mut r = Runtime::new();
        r.tick(&s, false, idle(0), &none());
        r.already_there(&s);
        let look = |r: &mut Runtime, items| {
            r.display_update = false;
            let probes = Probes {
                measures: vec![((0, 0), items)],
                ..Probes::default()
            };
            for _ in 0..20 {
                r.tick(&s, false, idle(0), &probes);
            }
            (r.counted, r.display_update)
        };
        assert_eq!(look(&mut r, 5), (Some(5), true));
        assert_eq!(look(&mut r, 5), (Some(5), false), "nothing new to show");
        assert_eq!(look(&mut r, 7), (Some(7), true));
        assert_eq!(look(&mut r, 11), (None, true), "on to the next condition");
    }

    #[test]
    fn a_delay_overflows_as_javas_int_does_and_then_ends_at_once() {
        // `getValue() * getUnit().ticksPer` wraps in Java: (2^31 - 1) * 1200 is -1200.
        assert_eq!(Condition::ticks(i32::MAX, TimeUnit::Minutes), -1200);
        assert_eq!(Condition::ticks(121, TimeUnit::Minutes), 145_200);
        let s = Schedule {
            entries: vec![Entry::station(
                "A",
                vec![vec![Condition::Delay {
                    value: i32::MAX,
                    unit: TimeUnit::Minutes,
                }]],
            )],
            cyclic: true,
            saved_progress: 0,
        };
        assert_eq!(stay_duration(&s, 0), -1200);
        let mut r = Runtime::new();
        r.tick(&s, false, idle(0), &none());
        r.already_there(&s);
        // `ScheduledDelay.tickCompletion`: 0 ticks waited is already past -1200.
        r.tick(&s, false, idle(0), &none());
        assert_eq!(r.progress[0].0, 1);
    }

    #[test]
    fn a_waiting_train_has_stayed_the_delays_met_and_the_current_ones_ticks() {
        let delay = |value| Condition::Delay {
            value,
            unit: TimeUnit::Ticks,
        };
        let s = Schedule {
            entries: vec![
                // The stay is the second group's, the first made only of delays: 2 + 3 ticks.
                Entry::station(
                    "A",
                    vec![vec![Condition::Powered], vec![delay(2), delay(3)]],
                ),
                Entry::station("B", vec![vec![Condition::Powered, delay(4)]]),
            ],
            cyclic: true,
            saved_progress: 0,
        };
        assert_eq!(stay_duration(&s, 0), 5);
        let mut r = Runtime::new();
        r.tick(&s, false, idle(0), &none());
        // Not there yet.
        assert_eq!(stayed(&s, &r), None);
        r.already_there(&s);
        let mut seen = vec![stayed(&s, &r)];
        while r.current == 0 {
            r.tick(&s, false, idle(0), &none());
            seen.push(stayed(&s, &r));
        }
        // `tickCompletion` counts a delay up to its total, and meets it on the tick after.
        let counted = [0, 1, 2, 2, 3, 4, 5, 5].map(Some);
        assert_eq!(seen[..8], counted);
        // All met: on to the next entry.
        assert_eq!(seen[8..], [None]);
        // An entry whose groups all wait on something else has no stay to count.
        r.state = State::PostTransit;
        r.current = 1;
        r.progress = vec![(1, 2)];
        assert_eq!(stayed(&s, &r), None);
        // Past the last entry (for one tick): none either.
        r.current = 2;
        assert_eq!(stayed(&s, &r), None);
    }

    #[test]
    fn links_and_unloaded_stations_are_read_each_tick() {
        let s = Schedule {
            entries: vec![Entry::station(
                "A",
                vec![vec![
                    Condition::RedstoneLink {
                        freq: [Stack::new(), Stack::new()],
                        inverted: true,
                    },
                    Condition::Unloaded,
                ]],
            )],
            cyclic: true,
            saved_progress: 0,
        };
        let mut r = Runtime::new();
        r.tick(&s, false, idle(0), &none());
        r.already_there(&s);
        let m = |v| Probes {
            measures: vec![((0, 0), v), ((0, 1), v)],
            ..Probes::default()
        };
        // A powered network does not meet an inverted link.
        r.tick(&s, false, idle(0), &m(1));
        assert_eq!(r.progress[0].0, 0);
        r.tick(&s, false, idle(0), &m(0));
        assert_eq!(r.progress[0].0, 1);
        assert_eq!(r.probes_wanted(&s), vec![(0, 1)]);
        r.tick(&s, false, idle(0), &m(0));
        assert_eq!(r.progress[0].0, 1);
        r.tick(&s, false, idle(0), &m(1));
        r.tick(&s, false, idle(0), &none());
        assert_eq!(r.current, 1);
    }

    #[test]
    fn package_instructions_go_where_the_glue_found() {
        let s = Schedule {
            entries: vec![
                Entry {
                    instruction: Instruction::DeliverPackages,
                    conditions: vec![vec![Condition::Powered]],
                },
                Entry {
                    instruction: Instruction::FetchPackages("Home*".into()),
                    conditions: vec![vec![Condition::Powered]],
                },
            ],
            cyclic: true,
            saved_progress: 0,
        };
        let place = Place {
            dim: 1,
            pos: [1, 2, 3],
        };
        let found = |stations: Vec<Place>, any: bool| Probes {
            packages: Some((stations, any.then(|| "Home".to_owned()))),
            ..Probes::default()
        };
        let mut r = Runtime::new();
        assert!(r.start_wanted(&s));
        // Packages aboard but no postbox for them: it waits and looks again.
        assert_eq!(
            r.tick(&s, false, idle(0), &found(vec![], true)),
            Order::NoPackageTarget("Home".into())
        );
        assert_eq!((r.current, r.cooldown), (0, INTERVAL));
        r.cooldown = 0;
        assert_eq!(
            r.tick(&s, false, idle(0), &found(vec![place], true)),
            Order::NavigateTo(vec![place])
        );
        // Nothing aboard: on to fetching; nothing to fetch: on again after a wait.
        let mut r = Runtime::new();
        r.tick(&s, false, idle(0), &found(vec![], false));
        assert_eq!(r.current, 1);
        r.tick(&s, false, idle(0), &found(vec![], false));
        assert_eq!((r.current, r.cooldown), (2, INTERVAL));
    }

    #[test]
    fn travel_instructions_wait_for_a_conductor_before_their_other_outcomes() {
        for instruction in [
            Instruction::Destination("A".into()),
            Instruction::DeliverPackages,
            Instruction::FetchPackages("A*".into()),
        ] {
            let s = Schedule {
                entries: vec![Entry {
                    instruction,
                    conditions: Vec::new(),
                }],
                cyclic: true,
                saved_progress: 0,
            };
            let mut r = Runtime::new();
            // No `Probes` stations or packages: a missing conductor still wins first.
            assert_eq!(
                r.tick(&s, false, Inputs::default(), &none()),
                Order::NoConductor
            );
            assert_eq!((r.current, r.cooldown), (0, INTERVAL));
            r.cooldown = 0;
            assert_eq!(
                r.tick(&s, false, idle(0), &none()),
                if matches!(s.entries[0].instruction, Instruction::Destination(_)) {
                    Order::Navigate("A".into())
                } else {
                    Order::Nothing
                }
            );
        }
    }

    #[test]
    fn station_filters_take_star_as_any_text() {
        assert!(station_matches("Mine, Platform *", "Mine, Platform 2"));
        assert!(station_matches("*Depot*", "North Depot East"));
        assert!(station_matches("Depot", "Depot"));
        assert!(!station_matches("Depot", "Depot 2"));
        assert!(!station_matches("Mine*2", "Mine 3"));
        assert!(station_matches("a*b*c", "a-b-b-c"));
    }

    fn delay(seconds: i32) -> Vec<Vec<Condition>> {
        vec![vec![Condition::Delay {
            value: seconds,
            unit: TimeUnit::Seconds,
        }]]
    }

    #[test]
    fn transit_times_are_measured_and_averaged() {
        let s = Schedule {
            entries: vec![Entry::station("A", delay(1)), Entry::station("B", delay(1))],
            ..Schedule::default()
        };
        let mut r = Runtime::for_schedule(&s, false);
        assert_eq!(r.predictions, vec![TBD, TBD]);
        r.started();
        r.ticks_in_transit = 100;
        r.arrived(&s);
        assert_eq!(r.predictions, vec![100, TBD]);
        assert!(r.display_update);
        r.state = State::InTransit;
        r.ticks_in_transit = 140;
        r.arrived(&s);
        assert_eq!(r.predictions[0], 120, "averaged with the last");
    }

    #[test]
    fn predictions_follow_create() {
        let s = Schedule {
            entries: vec![
                Entry::station("South", delay(10)),
                Entry::station("North", delay(10)),
            ],
            ..Schedule::default()
        };
        // Waiting at North (entry 1), both transits measured at 123 ticks.
        let mut r = Runtime::for_schedule(&s, false);
        r.current = 1;
        r.state = State::PostTransit;
        r.predictions = vec![123, 123];
        let at = Whereabouts {
            station: Some("North".into()),
            ..Whereabouts::default()
        };
        let p = r.predict(&s, &at);
        assert_eq!(
            p,
            vec![
                Prediction {
                    ticks: 0,
                    title: "South".into(),
                    destination: "North".into()
                },
                Prediction {
                    ticks: 200 + 123,
                    title: "North".into(),
                    destination: "South".into()
                },
            ]
        );
        // On its way to South, half way, at 0.7 blocks a tick: the estimate is averaged with the
        // measured time scaled by the distance left.
        r.state = State::InTransit;
        r.current = 0;
        let at = Whereabouts {
            station: None,
            destination: Some(("South".into(), 17.0, 34.0)),
            speed: 0.7,
        };
        let p = r.predict(&s, &at);
        let remaining = ((17.0f64 / 0.7) as i32) * 2;
        let first = (remaining + (123.0f32 * 0.5) as i32) / 2;
        assert_eq!(p[0].ticks, first);
        assert_eq!(p[1].ticks, first + 200 + 123);
        // Unknown transit times: TBD on, and a condition group that is no delay ends it.
        let mut r = Runtime::for_schedule(&s, false);
        r.current = 1;
        r.state = State::PostTransit;
        let p = r.predict(&s, &Whereabouts::default());
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].ticks, TBD);
        let s2 = Schedule {
            entries: vec![
                Entry::station("A", vec![vec![Condition::Powered]]),
                Entry::station("B", delay(1)),
            ],
            ..Schedule::default()
        };
        let mut r = Runtime::for_schedule(&s2, false);
        r.state = State::PostTransit;
        r.predictions = vec![50, 50];
        let at = Whereabouts {
            station: Some("A".into()),
            ..Whereabouts::default()
        };
        assert_eq!(r.predict(&s2, &at).len(), 1, "no stay is known after A");
    }

    fn addon_part(id: &str, data: &[u8]) -> Part {
        Part::new(id, data.to_vec())
    }

    #[test]
    fn two_competing_columns_advance_sequentially_and_reset_timers() {
        let ticks = |v| Condition::Delay {
            value: v,
            unit: TimeUnit::Ticks,
        };
        // Column 0: 5 ticks then 5 ticks. Column 1: 2 ticks then 1 tick (wins first).
        let s = Schedule {
            entries: vec![
                Entry::station(
                    "A",
                    vec![vec![ticks(5), ticks(5)], vec![ticks(2), ticks(1)]],
                ),
                Entry::station("B", delay(1)),
            ],
            cyclic: true,
            saved_progress: 0,
        };
        let mut r = Runtime::for_schedule(&s, false);
        assert_eq!(
            r.tick(&s, false, idle(0), &none()),
            Order::Navigate("A".into())
        );
        r.already_there(&s);
        assert_eq!(r.progress, vec![(0, 0), (0, 0)]);

        // Tick 1 & 2: both columns increment time once per tick.
        r.tick(&s, false, idle(0), &none());
        assert_eq!(r.progress, vec![(0, 1), (0, 1)]);
        r.tick(&s, false, idle(0), &none());
        assert_eq!(r.progress, vec![(0, 2), (0, 2)]);
        // Tick 3: col 1 row 0 meets (2 >= 2), advances to row 1 and resets timer to 0.
        r.tick(&s, false, idle(0), &none());
        assert_eq!(r.progress, vec![(0, 3), (1, 0)]);
        // Tick 4: col 1 row 1 counts to 1.
        r.tick(&s, false, idle(0), &none());
        assert_eq!(r.progress, vec![(0, 4), (1, 1)]);
        // Tick 5: col 1 row 1 meets (1 >= 1), advances to row 2 (done).
        r.tick(&s, false, idle(0), &none());
        assert_eq!(r.progress, vec![(0, 5), (2, 0)]);
        // Tick 6: col 1 is complete -> entry advances to 1.
        r.tick(&s, false, idle(0), &none());
        assert_eq!((r.current, r.state), (1, State::PreTransit));
    }

    #[test]
    fn timers_saturate_and_preserve_progress_across_pause_and_reload() {
        let ticks = |v| Condition::Delay {
            value: v,
            unit: TimeUnit::Ticks,
        };
        let s = Schedule {
            entries: vec![Entry::station("A", vec![vec![ticks(i32::MAX)]])],
            cyclic: true,
            saved_progress: 0,
        };
        let mut r = Runtime::for_schedule(&s, false);
        r.already_there(&s);
        r.progress = vec![(0, i32::MAX - 1)];
        // Pending increments once with saturation (no overflow).
        r.tick(&s, false, idle(0), &none());
        assert_eq!(r.progress, vec![(0, i32::MAX)]);

        // Pause freezes progress and suppresses probes; unpausing resumes from the same timer.
        let s2 = Schedule {
            entries: vec![Entry::station("A", vec![vec![ticks(4), ticks(2)]])],
            cyclic: true,
            saved_progress: 0,
        };
        let mut r2 = Runtime::for_schedule(&s2, false);
        r2.already_there(&s2);
        r2.tick(&s2, false, idle(0), &none());
        r2.tick(&s2, false, idle(0), &none());
        assert_eq!(r2.progress, vec![(0, 2)]);
        r2.paused = true;
        for _ in 0..5 {
            assert!(r2.probes_wanted(&s2).is_empty());
            assert_eq!(r2.tick(&s2, false, idle(0), &none()), Order::Nothing);
        }
        assert_eq!(r2.progress, vec![(0, 2)], "pause must not advance or reset");
        r2.paused = false;
        r2.tick(&s2, false, idle(0), &none());
        assert_eq!(r2.progress, vec![(0, 3)]);
    }

    #[test]
    fn no_double_evaluation_while_in_transit_paused_or_cooling() {
        let s = Schedule {
            entries: vec![Entry::station("A", vec![vec![Condition::Unloaded]])],
            cyclic: true,
            saved_progress: 0,
        };
        let mut r = Runtime::for_schedule(&s, false);
        // In transit: no probes wanted, tick only increments ticks_in_transit.
        r.started();
        assert!(r.probes_wanted(&s).is_empty());
        assert!(!r.start_wanted(&s));
        assert_eq!(r.tick(&s, true, idle(0), &none()), Order::Nothing);
        assert_eq!(r.ticks_in_transit, 1);

        // PostTransit with cooldown > 0: no probes wanted, condition not evaluated.
        r.arrived(&s);
        r.cooldown = 2;
        assert!(r.probes_wanted(&s).is_empty());
        let met = Probes {
            measures: vec![((0, 0), 1)],
            ..Probes::default()
        };
        r.tick(&s, false, idle(0), &met);
        assert_eq!(r.progress, vec![(0, 0)]);
        assert_eq!(r.cooldown, 1);
    }

    #[test]
    fn unknown_instruction_or_condition_in_any_column_pauses_and_never_invents_eta() {
        // Unknown instruction pauses before execution.
        let s_inst = Schedule {
            entries: vec![
                Entry {
                    instruction: Instruction::Addon(addon_part("railways:waypoint", &[1, 2])),
                    conditions: vec![vec![Condition::Powered]],
                },
                Entry::station("B", delay(5)),
            ],
            cyclic: true,
            saved_progress: 0,
        };
        assert!(!s_inst.entries[0].runnable());
        assert!(!s_inst.entries[0].shows_conditions(Known::NONE));
        assert_eq!(stay_duration(&s_inst, 0), INVALID);
        let mut r = Runtime::for_schedule(&s_inst, false);
        assert!(r.probes_wanted(&s_inst).is_empty());
        assert!(!r.start_wanted(&s_inst));
        assert_eq!(r.tick(&s_inst, false, idle(0), &none()), Order::Nothing);
        assert!(r.paused);
        assert_eq!(r.current, 0);
        // Even if manually unpaused while still missing, pauses again without advancing.
        r.paused = false;
        assert_eq!(r.tick(&s_inst, false, idle(0), &none()), Order::Nothing);
        assert!(r.paused);
        assert_eq!(r.current, 0);

        // Built-in destination with a satisfied col 0 (0-tick delay) and an unknown condition in
        // col 1: must pause BEFORE executing or letting col 0 win!
        let s_cond = Schedule {
            entries: vec![
                Entry::station(
                    "Alpha",
                    vec![
                        vec![Condition::Delay {
                            value: 0,
                            unit: TimeUnit::Ticks,
                        }],
                        vec![Condition::Addon(addon_part("railways:loaded", &[9]))],
                    ],
                ),
                Entry::station("Beta", delay(5)),
            ],
            cyclic: true,
            saved_progress: 0,
        };
        assert!(!s_cond.entries[0].runnable());
        assert_eq!(stay_duration(&s_cond, 0), INVALID);
        let mut r = Runtime::for_schedule(&s_cond, false);
        assert_eq!(r.tick(&s_cond, false, idle(0), &none()), Order::Nothing);
        assert!(r.paused);
        assert_eq!(r.current, 0);
        // If already in PostTransit (e.g. saved while waiting, addon then removed), pauses and
        // preserves progress; stayed() is None and predict() never invents an ETA of 0 for Beta.
        r.paused = false;
        r.state = State::PostTransit;
        r.progress = vec![(0, 12), (0, 34)];
        r.predictions = vec![100, 100];
        assert_eq!(stayed(&s_cond, &r), None);
        assert!(r.probes_wanted(&s_cond).is_empty());
        let preds = r.predict(
            &s_cond,
            &Whereabouts {
                station: Some("Alpha".into()),
                ..Whereabouts::default()
            },
        );
        // At most the current standing station (Alpha); never invents an ETA for Beta after the
        // unrunnable entry.
        assert!(preds.iter().all(|p| p.destination != "Beta"), "{preds:?}");
        r.tick(&s_cond, false, idle(0), &none());
        assert!(r.paused);
        assert_eq!(r.current, 0);
        assert_eq!(r.progress, vec![(0, 12), (0, 34)]);
    }

    #[test]
    fn marker_entries_ignore_saved_conditions_but_still_show_them() {
        let s = Schedule {
            entries: vec![
                Entry {
                    instruction: Instruction::Rename("Marker".into()),
                    conditions: vec![vec![Condition::Addon(addon_part("railways:loaded", &[1]))]],
                },
                Entry::station("Beta", delay(5)),
            ],
            cyclic: true,
            saved_progress: 0,
        };
        assert!(s.entries[0].runnable());
        assert!(s.entries[0].shows_conditions(Known::NONE));
        assert!(!s.entries[1].shows_conditions(Known::NONE) || s.entries[1].runnable());
        let mut r = Runtime::for_schedule(&s, false);
        assert_eq!(r.tick(&s, false, idle(0), &none()), Order::Nothing);
        assert_eq!(r.current, 1);
        assert_eq!(r.title, "Marker");
        assert!(!r.paused);

        // Built-in conditions on a marker instruction stay hidden, as in Java/main; an unknown
        // condition keeps them visible.
        let hidden = Entry {
            instruction: Instruction::Throttle(50),
            conditions: vec![vec![Condition::Delay {
                value: 5,
                unit: TimeUnit::Seconds,
            }]],
        };
        assert!(hidden.runnable());
        assert!(!hidden.shows_conditions(Known::NONE));
        let visible = Entry {
            instruction: Instruction::Rename("Marker".into()),
            conditions: vec![vec![
                Condition::Delay {
                    value: 5,
                    unit: TimeUnit::Seconds,
                },
                Condition::Addon(addon_part("railways:loaded", &[1])),
            ]],
        };
        assert!(visible.shows_conditions(Known::NONE));
    }

    #[test]
    fn cyclic_marker_only_loop_is_bounded_per_tick() {
        let s = Schedule {
            entries: vec![
                Entry {
                    instruction: Instruction::Rename("Loop".into()),
                    conditions: Vec::new(),
                },
                Entry {
                    instruction: Instruction::Throttle(60),
                    conditions: Vec::new(),
                },
            ],
            cyclic: true,
            saved_progress: 0,
        };
        let mut r = Runtime::for_schedule(&s, false);
        // Each tick executes at most one marker entry or wraps once.
        assert_eq!(r.tick(&s, false, idle(0), &none()), Order::Nothing);
        assert_eq!((r.current, r.title.as_str()), (1, "Loop"));
        assert_eq!(r.tick(&s, false, idle(0), &none()), Order::Throttle(60));
        assert_eq!(r.current, 2);
        assert_eq!(r.tick(&s, false, idle(0), &none()), Order::Nothing);
        assert_eq!(r.current, 0);
        assert!(!r.paused);
        // Predictions on a marker-only cyclic schedule also terminate with no ETA invented.
        assert!(r.predict(&s, &Whereabouts::default()).is_empty());
    }

    fn addon_probes(measures: &[((usize, usize), i32)]) -> Probes {
        Probes {
            measures: measures.to_vec(),
            ..Probes::default()
        }
    }

    #[test]
    fn registered_addon_condition_ticks_pending_and_complete() {
        let s = Schedule {
            entries: vec![
                Entry::station(
                    "Alpha",
                    vec![
                        vec![
                            Condition::Addon(addon_part("mymod:ready", &[1])),
                            Condition::Addon(addon_part("mymod:ready", &[3])),
                        ],
                        vec![Condition::Addon(addon_part("mymod:never", &[2]))],
                    ],
                ),
                Entry::station("Beta", delay(5)),
            ],
            cyclic: true,
            saved_progress: 0,
        };
        let known = |id: &str| id == "mymod:ready" || id == "mymod:never";
        let known = Known::conditions(&known);
        assert!(!s.entries[0].runnable());
        assert!(s.entries[0].runnable_with(known));
        assert!(!s.entries[0].runnable_with(Known::conditions(&|id: &str| id == "mymod:ready")));

        let mut r = Runtime {
            state: State::PostTransit,
            progress: vec![(0, 0), (0, 0)],
            ..Runtime::default()
        };
        // Unregistered: nothing is asked of the glue.
        assert!(r.probes_wanted(&s).is_empty());
        assert_eq!(r.probes_wanted_with(&s, known), vec![(0, 0), (1, 0)]);

        // Pending: each group's timer moves one tick; nothing completes and the train is held.
        let pending = addon_probes(&[((0, 0), WAIT_PENDING), ((1, 0), WAIT_PENDING)]);
        for _ in 0..3 {
            r.tick_with(&s, false, idle(0), &pending, known);
        }
        assert!(!r.paused);
        assert_eq!((r.current, r.state), (0, State::PostTransit));
        assert_eq!(r.progress, vec![(0, 3), (0, 3)]);

        // A group the glue asked nothing of neither waits nor completes.
        r.tick_with(
            &s,
            false,
            idle(0),
            &addon_probes(&[((1, 0), WAIT_PENDING)]),
            known,
        );
        assert_eq!(r.progress, vec![(0, 3), (0, 4)]);
        assert!(!r.paused);

        // Complete: its group moves to the next row and that row's timer starts at zero.
        let complete = addon_probes(&[((0, 0), WAIT_COMPLETE), ((1, 0), WAIT_PENDING)]);
        r.tick_with(&s, false, idle(0), &complete, known);
        assert_eq!(r.progress, vec![(1, 0), (0, 5)]);
        assert_eq!(r.probes_wanted_with(&s, known), vec![(0, 1), (1, 0)]);

        // Both groups complete in one tick: neither completion is lost to the other.
        let both = addon_probes(&[((0, 1), WAIT_COMPLETE), ((1, 0), WAIT_COMPLETE)]);
        r.tick_with(&s, false, idle(0), &both, known);
        assert_eq!(r.progress, vec![(2, 0), (1, 0)]);
        assert!(!r.paused);
        // `tickConditions` moves on at the first completed group: later groups are not looked at.
        assert!(r.probes_wanted_with(&s, known).is_empty());
        r.tick_with(&s, false, idle(0), &Probes::default(), known);
        assert_eq!((r.current, r.state), (1, State::PreTransit));

        // A later group completing while an earlier one is pending keeps its completion: the
        // earlier group is still asked next tick, and then the train moves on.
        let mut r = Runtime {
            state: State::PostTransit,
            progress: vec![(1, 2), (0, 2)],
            ..Runtime::default()
        };
        let late = addon_probes(&[((0, 1), WAIT_PENDING), ((1, 0), WAIT_COMPLETE)]);
        r.tick_with(&s, false, idle(0), &late, known);
        assert_eq!(r.progress, vec![(1, 3), (1, 0)]);
        assert_eq!(r.probes_wanted_with(&s, known), vec![(0, 1)]);
        r.tick_with(
            &s,
            false,
            idle(0),
            &addon_probes(&[((0, 1), WAIT_PENDING)]),
            known,
        );
        assert_eq!((r.current, r.state), (1, State::PreTransit));

        // Unregistered after all (a callback gone on a reload): pauses, progress kept.
        let mut r = Runtime {
            state: State::PostTransit,
            progress: vec![(1, 7), (0, 9)],
            ..Runtime::default()
        };
        r.tick_with(
            &s,
            false,
            idle(0),
            &pending,
            Known::conditions(&|id: &str| id == "mymod:ready"),
        );
        assert!(r.paused);
        assert_eq!(r.progress, vec![(1, 7), (0, 9)]);
        // Paused: nothing is asked and a tick changes nothing, whatever the glue measured.
        assert!(r.probes_wanted_with(&s, known).is_empty());
        r.tick_with(&s, false, idle(0), &both, known);
        assert_eq!((r.current, r.progress.clone()), (0, vec![(1, 7), (0, 9)]));
        // Resumed (the driver's `run_on`) with the condition registered: the wait goes on.
        r.paused = false;
        r.tick_with(&s, false, idle(0), &late, known);
        assert_eq!(r.progress, vec![(1, 8), (1, 0)]);
    }

    #[test]
    fn an_entry_with_a_registered_addon_condition_starts_and_an_unregistered_one_pauses() {
        let addon = || vec![vec![Condition::Addon(addon_part("m:c", &[]))]];
        let s = Schedule {
            entries: vec![Entry::station("Alpha", addon())],
            cyclic: true,
            saved_progress: 0,
        };
        let known = |id: &str| id == "m:c";
        let known = Known::conditions(&known);
        // Registered: the station entry looks for its station, as one of Create's own does.
        let mut r = Runtime::for_schedule(&s, false);
        assert_eq!(r.state, State::PreTransit);
        assert_eq!(
            r.tick_with(&s, false, idle(0), &none(), known),
            Order::Navigate("Alpha".into())
        );
        assert!(!r.paused);
        r.already_there(&s);
        assert_eq!(r.state, State::PostTransit);
        assert_eq!(r.probes_wanted_with(&s, known), vec![(0, 0)]);

        // Unregistered: paused before the entry starts; nothing is looked for.
        let mut r = Runtime::for_schedule(&s, false);
        assert_eq!(
            r.tick_with(&s, false, idle(0), &none(), Known::NONE),
            Order::Nothing
        );
        assert!(r.paused);
        assert_eq!((r.current, r.state), (0, State::PreTransit));
        assert_eq!(
            r.tick_with(&s, false, idle(0), &none(), known),
            Order::Nothing
        );

        // A package entry is looked up for only with its condition registered.
        let packages = Schedule {
            entries: vec![Entry {
                instruction: Instruction::DeliverPackages,
                conditions: addon(),
            }],
            cyclic: true,
            saved_progress: 0,
        };
        let r = Runtime::for_schedule(&packages, false);
        assert!(r.start_wanted_with(&packages, known));
        assert!(!r.start_wanted(&packages));
    }

    #[test]
    fn a_registered_addon_condition_is_not_asked_outside_its_wait() {
        let s = Schedule {
            entries: vec![
                Entry::station(
                    "Alpha",
                    vec![vec![Condition::Addon(addon_part("m:c", &[]))]],
                ),
                Entry {
                    instruction: Instruction::Rename("T".into()),
                    conditions: vec![vec![Condition::Addon(addon_part("m:c", &[]))]],
                },
            ],
            cyclic: true,
            saved_progress: 0,
        };
        let known = |id: &str| id == "m:c";
        let known = Known::conditions(&known);
        let wanted = |state, cooldown, paused, current| {
            Runtime {
                state,
                cooldown,
                paused,
                current,
                ..Runtime::default()
            }
            .probes_wanted_with(&s, known)
        };
        assert_eq!(wanted(State::PostTransit, 0, false, 0), vec![(0, 0)]);
        assert!(
            wanted(State::InTransit, 0, false, 0).is_empty(),
            "in transit"
        );
        assert!(
            wanted(State::PreTransit, 0, false, 0).is_empty(),
            "before transit"
        );
        assert!(
            wanted(State::PostTransit, 5, false, 0).is_empty(),
            "cooling down"
        );
        assert!(wanted(State::PostTransit, 0, true, 0).is_empty(), "paused");
        assert!(
            wanted(State::PostTransit, 0, false, 1).is_empty(),
            "an instruction without conditions"
        );
        // Progress kept from another entry reads as a fresh one.
        let r = Runtime {
            state: State::PostTransit,
            progress: vec![(3, 50), (1, 2)],
            ..Runtime::default()
        };
        assert_eq!(r.probes_wanted_with(&s, known), vec![(0, 0)]);
    }

    #[test]
    fn a_pending_addon_condition_s_timer_saturates() {
        let s = Schedule {
            entries: vec![Entry::station(
                "Alpha",
                vec![vec![Condition::Addon(addon_part("m:c", &[]))]],
            )],
            cyclic: true,
            saved_progress: 0,
        };
        let mut r = Runtime {
            state: State::PostTransit,
            progress: vec![(0, i32::MAX - 1)],
            ..Runtime::default()
        };
        let pending = addon_probes(&[((0, 0), WAIT_PENDING)]);
        for _ in 0..3 {
            r.tick_with(
                &s,
                false,
                idle(0),
                &pending,
                Known::conditions(&|_: &str| true),
            );
        }
        assert_eq!(r.progress, vec![(0, i32::MAX)]);
        assert!(!r.paused);
    }

    #[test]
    fn a_registered_addon_condition_keeps_predictions_and_the_delay_stay() {
        let s = Schedule {
            entries: vec![
                Entry::station(
                    "Alpha",
                    vec![
                        vec![Condition::Delay {
                            value: 10,
                            unit: TimeUnit::Ticks,
                        }],
                        vec![Condition::Addon(addon_part("m:c", &[]))],
                    ],
                ),
                Entry::station("Beta", delay(5)),
            ],
            cyclic: true,
            saved_progress: 0,
        };
        let known = |id: &str| id == "m:c";
        let known = Known::conditions(&known);
        assert_eq!(stay_duration(&s, 0), INVALID);
        assert_eq!(stay_duration_with(&s, 0, known), 10);
        let mut r = Runtime::for_schedule(&s, false);
        r.state = State::PostTransit;
        r.predictions = vec![100, 100];
        r.progress = vec![(0, 4), (0, 4)];
        assert_eq!(stayed(&s, &r), None);
        assert_eq!(stayed_with(&s, &r, known), Some(4));
        let at = Whereabouts {
            station: Some("Alpha".into()),
            ..Whereabouts::default()
        };
        assert!(r.predict(&s, &at).iter().all(|p| p.destination != "Beta"));
        let beta = r
            .predict_with(&s, &at, known)
            .into_iter()
            .find(|p| p.destination == "Beta")
            .map(|p| p.ticks);
        assert_eq!(beta, Some(10 + 100));
    }

    /// An addon's instruction `m:go`, which takes conditions, and `m:do`, which takes none.
    const RUNS: Known<'static> = Known {
        condition: &|_| false,
        instruction: &|id| match id {
            "m:go" => Some(true),
            "m:do" => Some(false),
            _ => None,
        },
    };

    fn addon_entry(id: &str, conditions: Vec<Vec<Condition>>) -> Entry {
        Entry {
            instruction: Instruction::Addon(addon_part(id, &[])),
            conditions,
        }
    }

    fn starts(start: Start) -> Probes {
        Probes {
            start: Some(start),
            ..Probes::default()
        }
    }

    #[test]
    fn a_registered_instruction_does_what_its_mod_answers() {
        let s = Schedule {
            entries: vec![addon_entry("m:go", delay(5)), Entry::station("B", delay(5))],
            ..Schedule::default()
        };
        let conductor = |conductor| Inputs {
            conductor,
            ..Inputs::default()
        };
        let run = |probes: &Probes, driven, known| {
            let mut r = Runtime::for_schedule(&s, false);
            assert_eq!(
                r.start_wanted_with(&s, known),
                (known.instruction)("m:go").is_some()
            );
            let order = r.tick_with(&s, false, conductor(driven), probes, known);
            (order, r)
        };
        let to = vec![crate::network::Place {
            dim: 0,
            pos: [1, 2, 3],
        }];

        let (order, r) = run(&starts(Start::Named("A*".into())), true, RUNS);
        assert_eq!(order, Order::Navigate("A*".into()));
        assert_eq!((r.current, r.paused), (0, false));
        let (order, _) = run(&starts(Start::To(to.clone())), true, RUNS);
        assert_eq!(order, Order::NavigateTo(to.clone()));

        // Only what goes somewhere needs a driver.
        for driven in [true, false] {
            let (order, r) = run(&starts(Start::Next), driven, RUNS);
            assert_eq!((order, r.current), (Order::Nothing, 1));
            assert_eq!((r.state, r.cooldown), (State::PreTransit, -1));
            let (order, mut r) = run(&starts(Start::Retry), driven, RUNS);
            assert_eq!((order, r.current, r.cooldown), (Order::Nothing, 0, 40));
            // Not asked again before the wait is over.
            for left in (0..40).rev() {
                assert!(!r.start_wanted_with(&s, RUNS));
                r.tick_with(&s, false, idle(0), &none(), RUNS);
                assert_eq!(r.cooldown, left);
            }
            assert!(r.start_wanted_with(&s, RUNS));
        }
        for start in [Start::Named("A".into()), Start::To(to)] {
            let (order, r) = run(&starts(start), false, RUNS);
            assert_eq!((order, r.current, r.cooldown), (Order::NoConductor, 0, 40));
        }

        // Not answered (its mod's callback was dropped as it ran): nothing yet, then the pause of
        // an unknown one.
        let (order, mut r) = run(&none(), true, RUNS);
        assert_eq!((order, r.current, r.paused), (Order::Nothing, 0, false));
        let known = Known::conditions(&|_: &str| true);
        assert!(!r.start_wanted_with(&s, known));
        r.tick_with(&s, false, idle(0), &none(), known);
        assert!(r.paused);
    }

    /// Create predicts its `DestinationInstruction` alone: another mod's entry is shown while the train
    /// is on its way for it or waits there, not ahead, where it takes no time.
    #[test]
    fn an_entry_of_another_mod_is_predicted_on_its_way_and_not_ahead() {
        let s = Schedule {
            entries: vec![addon_entry("m:go", delay(5)), Entry::station("B", delay(5))],
            ..Schedule::default()
        };
        let mut r = Runtime::for_schedule(&s, false);
        r.predictions = vec![100, 100];
        let shown = |r: &Runtime, at: &Whereabouts, known| -> Vec<(String, i32)> {
            let all = r.predict_with(&s, at, known).into_iter();
            all.map(|p| (p.destination, p.ticks)).collect()
        };
        let of = |name: &str, ticks| (name.to_owned(), ticks);
        r.state = State::InTransit;
        let way = Whereabouts {
            destination: Some(("A".into(), 50.0, 100.0)),
            speed: 1.0,
            ..Whereabouts::default()
        };
        assert_eq!(
            shown(&r, &way, RUNS),
            [of("A", 75), of("B", 75 + 100 + 100)]
        );
        r.state = State::PostTransit;
        let there = |name: &str| Whereabouts {
            station: Some(name.into()),
            ..Whereabouts::default()
        };
        assert_eq!(
            shown(&r, &there("A"), RUNS),
            [of("A", 0), of("B", 100 + 100)]
        );
        r.current = 1;
        assert_eq!(shown(&r, &there("B"), RUNS), [of("B", 0)]);
        // Before it is asked nothing is known of where it goes.
        (r.current, r.state) = (0, State::PreTransit);
        assert_eq!(shown(&r, &there("B"), RUNS), [of("B", 100)]);
        assert_eq!(shown(&r, &there("B"), Known::NONE), []);
    }

    #[test]
    fn a_train_waits_on_the_conditions_of_an_instruction_that_takes_them() {
        let s = Schedule {
            entries: vec![
                addon_entry("m:go", delay(5)),
                addon_entry("m:do", delay(5)),
                addon_entry("m:gone", delay(5)),
            ],
            ..Schedule::default()
        };
        let takes = |i: usize, k| s.entries[i].instruction.supports_conditions_with(k);
        assert_eq!([0, 1, 2].map(|i| takes(i, RUNS)), [true, false, false]);
        assert_eq!([0, 1, 2].map(|i| takes(i, Known::NONE)), [false; 3]);
        assert_eq!(
            [0, 1, 2].map(|i| s.entries[i].runnable_with(RUNS)),
            [true, true, false]
        );
        let shows = |i: usize, k| s.entries[i].shows_conditions(k);
        assert_eq!([0, 1, 2].map(|i| shows(i, RUNS)), [true, false, false]);
        assert_eq!([0, 1, 2].map(|i| shows(i, Known::NONE)), [false; 3]);
        assert_eq!(stay_duration_with(&s, 0, RUNS), 100);

        // As long as at a station of Create's own.
        let own = Schedule {
            entries: vec![Entry::station("A", delay(5)), Entry::station("B", delay(5))],
            ..Schedule::default()
        };
        let waited = |s: &Schedule| {
            let mut r = Runtime::for_schedule(s, false);
            r.already_there(s);
            assert_eq!(r.state, State::PostTransit);
            let left = (0..200).position(|_| {
                r.tick_with(s, false, idle(0), &none(), RUNS);
                r.current == 1
            });
            (left, r.state)
        };
        assert_eq!(waited(&s), waited(&own));
        assert!(waited(&s).0.is_some_and(|n| n >= 100));
    }

    #[test]
    fn a_client_changes_only_the_parts_it_has_an_editor_for() {
        let part = |id: &str, data: &[u8]| addon_part(id, data);
        let schedule = |i: Part, c: Part| Schedule {
            entries: vec![Entry {
                instruction: Instruction::Addon(i),
                conditions: vec![vec![Condition::Addon(c)]],
            }],
            ..Schedule::default()
        };
        // An editor for instruction `m:go` and one for condition `m:when`.
        let edits = |kind, p: &Part| match kind {
            PartKind::Instruction => p.id == "m:go",
            PartKind::Condition => p.id == "m:when",
        };
        let may = |from: &Schedule, to: &Schedule, removed: &[Part]| {
            from.may_become(to, removed, |p| (p.id.clone(), p.data.clone()), edits)
        };
        let from = schedule(part("m:go", &[1]), part("m:when", &[1]));
        assert!(may(
            &from,
            &schedule(part("m:go", &[2]), part("m:when", &[3])),
            &[]
        ));
        assert!(may(&from, &Schedule::default(), &[]), "taken off unlisted");
        assert!(may(&Schedule::default(), &from, &[]), "made anew");
        assert!(may(&from, &Schedule::default(), &[part("m:go", &[1])]));
        let mut twice = from.clone();
        twice.entries.extend(from.entries.clone());
        assert!(may(&from, &twice, &[]));

        // Its id's editor for the other kind doesn't count, nor one for another id.
        assert!(!may(
            &Schedule::default(),
            &schedule(part("m:when", &[]), part("m:when", &[])),
            &[]
        ));
        assert!(!may(
            &Schedule::default(),
            &schedule(part("m:go", &[]), part("m:go", &[])),
            &[]
        ));
        let other = schedule(part("m:go", &[1]), part("m:other", &[1]));
        assert!(may(
            &other,
            &schedule(part("m:go", &[2]), part("m:other", &[1])),
            &[]
        ));
        assert!(!may(
            &other,
            &schedule(part("m:go", &[1]), part("m:other", &[2])),
            &[]
        ));
        assert!(!may(&other, &Schedule::default(), &[]));
    }
}
