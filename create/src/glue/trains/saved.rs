//! The railway as saved data (`RailwaySavedData`): the trains, and the track, signals, stations and
//! curves they run on. A column's compound may still hold `trains`, `station_names` and
//! `track_curves` from before the railway was kept with the level.

use crate::api::trains::bogeys::BOGEY_DATA_KEY;
use crate::glue::logistics::names;
use crate::glue::world::{level_id, level_index, with_world};
use crate::platform::{Compound, Host, Tag};
use create_engine::graph::NodeAt;
use create_engine::network::{NodeKey, Place, PointPenalty, SignalType, Target};
use create_engine::schedule::{
    Condition, Entry, Instruction, Op, Part, RawKind, Runtime, Schedule, Stack, State, TimeUnit,
};
use create_engine::track::TrackShape;
use create_engine::track_curves::Saved;
use create_engine::trains::{
    AddonBogey, Announce, AwaitedStation, Bogey, BogeySize, CarriageShape, Dimensional, Nav,
    Placed, SavedMotion, SavedStation, Status, Train, TrainOnTrack,
};
use create_engine::world::CreateWorld;
use std::collections::BTreeSet;

/// A train's schedule.
pub(super) const SCHEDULE: &str = "schedule2";
/// Its carriages' blocks.
pub(super) const CARS: &str = "cars";
/// What its carriages carry (`cargo`).
pub(super) const CARGO: &str = "cargo";
/// A trip's numbers, its path and the sections held on it.
const TRIP: &str = "trip";
const PATH: &str = "path";
const HELD: &str = "held";
/// What the cargo threshold a train waits on last counted.
const COUNTED: &str = "counted";
/// Which carriages have conducting blocks, by the end they drive from.
const BLOCK_CONDUCTORS: &str = "block_conductors";

fn ints<'a>(c: &'a Compound, k: &str) -> Option<&'a Vec<i32>> {
    match c.get(&k.into()) {
        Some(Tag::IntArray(v)) => Some(v),
        _ => None,
    }
}

/// Trains as saved (`Train.write`): their points by the graph's nodes (and where they were),
/// bogeys, carriages and their spacing, motion, destination, schedule, each carriage's blocks and
/// the way it faced when assembled. A train with a level the server no longer names is left out.
pub fn trains_to_nbt(
    host: &dyn Host,
    all: &[TrainOnTrack],
    riders: &mut dyn FnMut(u32) -> Riders,
    cargo: &dyn Fn(&TrainOnTrack) -> Option<Tag>,
) -> Tag {
    let trains = all.iter().filter_map(|t| {
        let mut c = train_to_nbt(t, || riders(t.id))?;
        if let Some(cargo) = cargo(t) {
            c.insert(CARGO.into(), cargo);
        }
        c.insert(CARS.into(), cars_to_nbt(host, &t.cars));
        Some(Tag::Compound(c))
    });
    Tag::List(trains.collect())
}

/// Each carriage's blocks.
pub(super) fn cars_to_nbt(host: &dyn Host, cars: &[Vec<([i32; 3], u32)>]) -> Tag {
    let cars = cars.iter().map(|car| {
        // A block whose state this side can't name is left out.
        let named: Vec<([i32; 3], String)> = car
            .iter()
            .filter_map(|(o, s)| Some((*o, super::car_text(host, *s)?)))
            .collect();
        let states = named.iter().map(|(_, s)| Tag::String(s.as_str().into()));
        Tag::Compound(Compound::from([
            (
                "blocks".into(),
                Tag::IntArray(named.iter().flat_map(|(o, _)| *o).collect()),
            ),
            ("states".into(), Tag::List(states.collect())),
        ]))
    });
    Tag::List(cars.collect())
}

/// A train as [`trains_to_nbt`] saves it, but for its blocks ([`CARS`]) and what they hold
/// ([`CARGO`]).
pub(super) fn train_to_nbt(t: &TrainOnTrack, riders: impl FnOnce() -> Riders) -> Option<Compound> {
    let f = |v: f64| (v as f32).to_bits() as i32;
    // Levels are named by id (their index changes between runs). After each point's
    // two nodes come the station it stands at and the one it navigates to (-1: none).
    let mut palette = Palette::default();
    let mut dims: Vec<i32> = Vec::with_capacity(t.train.placed.len() * 2 + 2);
    // `Navigation.read`: a station that's gone is no destination.
    let nav = t.train.nav.as_ref().filter(|n| n.gone.is_none());
    for p in &t.train.placed {
        dims.push(palette.index(p.from.dim)?);
        dims.push(palette.index(p.to.dim)?);
    }
    for station in [t.train.at_station, nav.map(|n| n.station)] {
        dims.push(match station {
            Some(s) => palette.index(s.dim)?,
            None => -1,
        });
    }
    // `Pivot` of each `DimensionalCarriageEntity`: the carriage, the level and the
    // portal's node it crosses by there.
    let mut pivots = Vec::new();
    for (car, d) in (0..)
        .zip(&t.train.presence)
        .flat_map(|(car, l)| l.iter().map(move |d| (car, d)))
    {
        if let Some(pivot) = d.pivot {
            pivots.extend([car, palette.index(d.dim)?]);
            pivots.extend(pivot.at.map(f));
        }
    }
    let mut c = Compound::new();
    if t.key != 0 {
        c.insert("key".into(), Tag::IntArray(key_to_ints(t.key).to_vec()));
    }
    if let Some(owner) = t.train.status.owner {
        c.insert("owner".into(), Tag::IntArray(key_to_ints(owner).to_vec()));
    }
    if !pivots.is_empty() {
        c.insert("pivots".into(), Tag::IntArray(pivots));
    }
    c.insert(
        "points".into(),
        Tag::IntArray(
            t.train
                .placed
                .iter()
                .flat_map(|p| {
                    let mut v = Vec::with_capacity(10);
                    v.extend(p.from.key);
                    v.extend(p.to.key);
                    v.push(f(p.position));
                    v.extend(p.at.map(f));
                    v
                })
                .collect(),
        ),
    );
    c.insert(
        "bogeys".into(),
        Tag::IntArray(
            t.train
                .bogeys
                .iter()
                .map(|b| i32::from(b.size == BogeySize::Large))
                .collect(),
        ),
    );
    // Other mods' bogeys (`CarriageBogey.write`: its block and `BogeyData`), each
    // with its place among the bogeys, its style as read, its block's state as
    // assembled and its geometry, kept whether its mod is here or not.
    let addons = addon_bogeys_to_nbt(&t.train.bogeys);
    if !addons.is_empty() {
        c.insert("addon_bogeys".into(), Tag::List(addons));
    }
    c.insert(
        "carriages".into(),
        Tag::IntArray(
            t.train
                .carriages
                .iter()
                .flat_map(|s| [s.first as i32, i32::from(s.two), s.bogey_spacing])
                .collect(),
        ),
    );
    c.insert("spacing".into(), Tag::IntArray(t.train.spacing.clone()));
    let motion = SavedMotion {
        speed: t.train.speed,
        double_ended: t.train.double_ended,
        heading: t.heading,
        at_station: t.train.at_station.map(|p| p.pos),
        nav: nav.map(|n| n.station.pos),
        behind: nav.is_some_and(|n| n.behind),
        throttle: t.train.throttle,
    };
    c.insert("motion".into(), Tag::IntArray(motion.encode()));
    // `Navigation.write`: nothing without a destination.
    if let Some(nav) = nav {
        // `AnnounceArrival`.
        if t.train.announce != Announce::No {
            c.insert("announce".into(), Tag::Byte(1));
        }
        // `DistanceStartedAt`, `DistanceToDestination` and `TicksWaitingForSignal`.
        let trip = vec![f(nav.started_at), f(nav.distance), nav.ticks_waiting];
        c.insert(TRIP.into(), Tag::IntArray(trip));
        // `Path`: the two nodes of each edge.
        let mut path = Vec::with_capacity(nav.route.len() * 8);
        for n in nav.route.iter().flatten() {
            path.push(palette.index(n.dim)?);
            path.extend(n.key);
        }
        c.insert(PATH.into(), Tag::IntArray(path));
    }
    // `ReservedSignalBlocks`: by the signals that lead into each section.
    if !t.train.reserved.is_empty() {
        let mut held = Vec::with_capacity(t.train.reserved.len() * 4);
        for p in &t.train.reserved {
            held.extend(palette.place(*p)?);
        }
        c.insert(HELD.into(), Tag::IntArray(held));
    }
    c.insert("dimensions".into(), palette.names());
    c.insert("dims".into(), Tag::IntArray(dims));
    // `Derailed`.
    if t.train.derailed {
        c.insert("derailed".into(), Tag::Byte(1));
        // `Train.write` saves the graph (`Graph` null once crashed); the port saves
        // whether it crashed.
        c.insert("crashed".into(), Tag::Byte(i8::from(t.train.crashed)));
    }
    // `Fuel`.
    if t.train.fuel.left > 0 {
        c.insert("fuel".into(), Tag::Int(t.train.fuel.left));
    }
    if !t.name.is_empty() {
        c.insert("name".into(), Tag::String(t.name.as_str().into()));
    }
    c.insert("icon".into(), Tag::Int(i32::from(t.icon)));
    riders_to_nbt(&mut c, &riders());
    // `FrontConductor` and `BackConductor` of each carriage, as bit 0 and bit 1, and
    // `CarriageContraption`'s `FrontBlazeConductor` and `BackBlazeConductor`.
    for (key, of) in [
        ("conductors", &t.conductors),
        (BLOCK_CONDUCTORS, &t.block_conductors),
    ] {
        let bits = of
            .iter()
            .map(|[f, b]| i32::from(*f) | i32::from(*b) << 1)
            .collect();
        c.insert(key.into(), Tag::IntArray(bits));
    }
    if let Some(s) = &t.schedule {
        c.insert(SCHEDULE.into(), Tag::Compound(schedule_to_nbt(s)));
        c.insert(
            "runtime".into(),
            Tag::IntArray(vec![
                i32::from(t.runtime.auto),
                t.runtime.current as i32,
                t.runtime.state as i32,
                i32::from(t.runtime.paused),
                // `Completed`.
                i32::from(t.runtime.completed),
            ]),
        );
        // `ConditionProgress` and `ConditionContext`: per group, the conditions met
        // and the current one's ticks.
        if !t.runtime.progress.is_empty() {
            c.insert(
                "conditions".into(),
                Tag::IntArray(
                    t.runtime
                        .progress
                        .iter()
                        .flat_map(|&(done, time)| [done as i32, time])
                        .collect(),
                ),
            );
        }
        // `CurrentDisplay`.
        if let Some(counted) = t.runtime.counted {
            c.insert(COUNTED.into(), Tag::Int(counted));
        }
        if !t.runtime.title.is_empty() {
            c.insert("title".into(), Tag::String(t.runtime.title.as_str().into()));
        }
        // `TransitTimes`.
        c.insert(
            "transit".into(),
            Tag::IntArray(t.runtime.predictions.clone()),
        );
    }
    Some(c)
}

/// A ghost slot's stack as Create saves it (`ItemStack.saveOptional`: an empty compound for
/// none), from the bytes the engine keeps (the stack's network NBT).
fn stack_tag(s: &Stack) -> Tag {
    if s.is_empty() {
        return Tag::Compound(Compound::new());
    }
    Tag::Compound(names::kept(s).unwrap_or_default())
}

/// The bytes the engine keeps for a saved stack (empty for an empty compound).
fn stack_of_tag(t: Option<&Tag>) -> Stack {
    match t {
        Some(t @ Tag::Compound(c)) if !c.is_empty() => t.to_network_bytes().unwrap_or_default(),
        _ => Stack::new(),
    }
}

/// Each of `bogeys` that is another mod's, as [`trains_to_nbt`] keeps it.
fn addon_bogeys_to_nbt(bogeys: &[Bogey]) -> Vec<Tag> {
    bogeys
        .iter()
        .enumerate()
        .filter_map(|(i, b)| {
            let a = b.addon.as_deref()?;
            let mut k = Compound::new();
            k.insert("Index".into(), Tag::Int(i32::try_from(i).ok()?));
            k.insert("Block".into(), Tag::String(a.block.as_str().into()));
            k.insert("Style".into(), Tag::String(a.style.as_str().into()));
            k.insert("State".into(), Tag::String(a.state.as_str().into()));
            k.insert("Model".into(), Tag::String(a.model.as_str().into()));
            k.insert(
                BOGEY_DATA_KEY.into(),
                Tag::Compound(compound_from_bytes(&a.data)),
            );
            k.insert("Radius".into(), Tag::Double(b.radius.to_bits()));
            k.insert("Spacing".into(), Tag::Double(b.spacing.to_bits()));
            Some(Tag::Compound(k))
        })
        .collect()
}

/// The bogeys of a saved train: Create's by `sizes` (`bogeys`: 1 large), and each other mod's
/// its `addon_bogeys` record has, its geometry as registered now or, with its mod gone, as saved
/// (the train then stands). A record that doesn't read, or names no bogey of the train, is left
/// out, its bogey read as Create's.
fn bogeys_from_nbt(host: &dyn Host, sizes: &[i32], c: &Compound) -> Vec<Bogey> {
    let size = |l: i32| {
        if l != 0 {
            BogeySize::Large
        } else {
            BogeySize::Small
        }
    };
    let mut bogeys: Vec<Bogey> = sizes.iter().map(|&l| Bogey::stock(size(l))).collect();
    let Some(Tag::List(records)) = c.get(&"addon_bogeys".into()) else {
        return bogeys;
    };
    for k in records {
        let Tag::Compound(k) = k else { continue };
        let text = |key: &str| match k.get(&key.into()) {
            Some(Tag::String(s)) => Some(s.to_string_lossy()),
            _ => None,
        };
        let number = |key: &str| match k.get(&key.into()) {
            Some(Tag::Double(v)) => f64::from_bits(*v),
            _ => f64::NAN,
        };
        let (Some(Tag::Int(i)), Some(block), Some(style), Some(state)) = (
            k.get(&"Index".into()),
            text("Block"),
            text("Style"),
            text("State"),
        ) else {
            continue;
        };
        let Some(slot) = usize::try_from(*i).ok().filter(|&i| i < bogeys.len()) else {
            continue;
        };
        let data = match k.get(&BOGEY_DATA_KEY.into()) {
            Some(Tag::Compound(d)) => compound_to_bytes(d),
            _ => Vec::new(),
        };
        // The state drawn for it; the placed one where none was saved.
        let model = text("Model").unwrap_or_else(|| state.clone());
        let record = AddonBogey {
            block,
            style,
            state,
            carried: None,
            model,
            shown: None,
            data,
            physical: false,
        };
        let s = bogeys[slot].size;
        bogeys[slot] = super::bogeys::loaded(host, s, number("Radius"), number("Spacing"), record);
    }
    bogeys
}

/// The carriages' blocks of a loaded train `t` with each other mod's bogey's block where it rode,
/// put back from its record where the carriage lost it (a save made while its mod was gone, which
/// kept no block it could not name).
pub(super) fn restore_bogey_blocks(t: &mut TrainOnTrack) {
    for (c, shape) in t.train.carriages.iter().enumerate() {
        let second = [
            -t.heading[0] * shape.bogey_spacing,
            0,
            -t.heading[1] * shape.bogey_spacing,
        ];
        let Some(car) = t.cars.get_mut(c) else {
            continue;
        };
        for (b, o) in [(shape.first, [0; 3]), (shape.first + 1, second)]
            .into_iter()
            .take(1 + usize::from(shape.two))
        {
            let Some(id) = (t.train.bogeys.get(b))
                .and_then(|k| k.addon.as_ref())
                .and_then(|a| a.carried)
            else {
                continue;
            };
            if !car.iter().any(|(at, _)| *at == o) {
                car.push((o, id));
            }
        }
    }
}

/// Encodes a `Compound` as network NBT bytes; an empty compound encodes as empty bytes.
pub(crate) fn compound_to_bytes(c: &Compound) -> Vec<u8> {
    if c.is_empty() {
        return Vec::new();
    }
    Tag::Compound(c.clone())
        .to_network_bytes()
        .unwrap_or_default()
}

/// Decodes a `Compound` from network NBT bytes; empty or invalid bytes decode as an empty compound.
pub(crate) fn compound_from_bytes(b: &[u8]) -> Compound {
    names::kept(b).unwrap_or_default()
}

pub(super) fn key_to_ints(key: u128) -> [i32; 4] {
    [
        (key >> 96) as i32,
        (key >> 64) as i32,
        (key >> 32) as i32,
        key as i32,
    ]
}

/// The lasting key of the train saved as `train`.
pub(super) fn key_of(train: &Compound) -> Option<u128> {
    match train.get(&"key".into()) {
        Some(Tag::IntArray(ints)) => ints_to_key(ints),
        _ => None,
    }
}

pub(super) fn ints_to_key(ints: &[i32]) -> Option<u128> {
    if ints.len() != 4 {
        return None;
    }
    let key = (u128::from(ints[0] as u32) << 96)
        | (u128::from(ints[1] as u32) << 64)
        | (u128::from(ints[2] as u32) << 32)
        | u128::from(ints[3] as u32);
    (key != 0).then_some(key)
}

/// Trains' keys, four ints each.
pub(super) fn keys_to_nbt(keys: &BTreeSet<u128>) -> Tag {
    Tag::IntArray(keys.iter().flat_map(|key| key_to_ints(*key)).collect())
}

/// What [`keys_to_nbt`] wrote.
pub(super) fn keys_from_nbt(tag: &Tag) -> BTreeSet<u128> {
    let Tag::IntArray(v) = tag else {
        return BTreeSet::new();
    };
    let keys = v.as_chunks::<4>().0.iter();
    keys.filter_map(|key| ints_to_key(key)).collect()
}

fn builtin_instruction_data(instruction: &Instruction) -> Option<(&'static str, Compound)> {
    let mut data = Compound::new();
    let id = match instruction {
        Instruction::Destination(t) => {
            data.insert("Text".into(), Tag::String(t.as_str().into()));
            "destination"
        }
        Instruction::DeliverPackages => "package_delivery",
        Instruction::FetchPackages(t) => {
            data.insert("Text".into(), Tag::String(t.as_str().into()));
            "package_retrieval"
        }
        Instruction::Rename(t) => {
            data.insert("Text".into(), Tag::String(t.as_str().into()));
            "rename"
        }
        Instruction::Throttle(v) => {
            data.insert("Value".into(), Tag::Int(*v));
            "throttle"
        }
        Instruction::Addon(_) => return None,
    };
    Some((id, data))
}

fn builtin_condition_data(condition: &Condition) -> Option<(&'static str, Compound)> {
    let mut d = Compound::new();
    let mut int = |k: &str, v: i32| {
        d.insert(k.into(), Tag::Int(v));
    };
    let id = match condition {
        Condition::Delay { value, unit } => {
            int("Value", *value);
            int("TimeUnit", unit.ordinal());
            "delay"
        }
        Condition::Idle { value, unit } => {
            int("Value", *value);
            int("TimeUnit", unit.ordinal());
            "idle"
        }
        Condition::TimeOfDay {
            hour,
            minute,
            rotation,
        } => {
            int("Hour", *hour);
            int("Minute", *minute);
            int("Rotation", *rotation);
            "time_of_day"
        }
        Condition::PlayerCount { count, exact } => {
            int("Count", *count);
            int("Exact", i32::from(*exact));
            "player_count"
        }
        Condition::ItemThreshold {
            op,
            threshold,
            stacks,
            item,
        } => {
            int("Operator", op.ordinal());
            int("Measure", i32::from(*stacks));
            d.insert(
                "Threshold".into(),
                Tag::String(threshold.to_string().as_str().into()),
            );
            d.insert("Item".into(), stack_tag(item));
            "item_threshold"
        }
        Condition::FluidThreshold {
            op,
            threshold,
            item,
        } => {
            int("Operator", op.ordinal());
            int("Measure", 0);
            d.insert(
                "Threshold".into(),
                Tag::String(threshold.to_string().as_str().into()),
            );
            d.insert("Bucket".into(), stack_tag(item));
            "fluid_threshold"
        }
        Condition::RedstoneLink { freq, inverted } => {
            int("Inverted", i32::from(*inverted));
            d.insert(
                "Frequency".into(),
                Tag::List(freq.iter().map(stack_tag).collect()),
            );
            "redstone_link"
        }
        Condition::Unloaded => "unloaded",
        Condition::Powered => "powered",
        Condition::Addon(_) => return None,
    };
    Some((id, d))
}

/// Owned definition view `(id, data, available)` for an instruction, used by
/// `create::api::trains::schedule::entries`.
pub(crate) fn instruction_view(instruction: &Instruction) -> (String, Compound, bool) {
    match builtin_instruction_data(instruction) {
        Some((id, data)) => (format!("create:{id}"), data, true),
        None => match instruction {
            Instruction::Addon(p) => (p.id.clone(), compound_from_bytes(&p.data), false),
            _ => unreachable!(),
        },
    }
}

/// Owned definition view `(id, data, available)` for a wait condition, used by
/// `create::api::trains::schedule::entries`.
pub(crate) fn condition_view(condition: &Condition) -> (String, Compound, bool) {
    match builtin_condition_data(condition) {
        Some((id, data)) => (format!("create:{id}"), data, true),
        None => match condition {
            Condition::Addon(p) => (p.id.clone(), compound_from_bytes(&p.data), false),
            _ => unreachable!(),
        },
    }
}

fn tag_bytes(t: &Tag) -> Vec<u8> {
    t.to_network_bytes().unwrap_or_default()
}

fn tag_from_bytes(b: &[u8]) -> Option<Tag> {
    if b.is_empty() {
        return None;
    }
    names::kept_tag(b)
}

/// The NBT tag written for an opaque part: its original tag verbatim when read from a save, else
/// `{Id, Data}` built in code (Create writes no `Version` sibling).
pub(crate) fn part_tag(p: &Part) -> Tag {
    if let Some(t) = tag_from_bytes(&p.raw) {
        return t;
    }
    let mut c = Compound::new();
    c.insert("Id".into(), Tag::String(p.id.as_str().into()));
    c.insert("Data".into(), Tag::Compound(compound_from_bytes(&p.data)));
    Tag::Compound(c)
}

/// What an opaque part is saved as, whatever the order of its compounds' keys.
pub(crate) fn part_read(p: &Part) -> Vec<u8> {
    fn sorted(t: Tag) -> Tag {
        match t {
            Tag::Compound(c) => {
                let mut fields: Vec<_> = c.into_iter().collect();
                fields.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
                Tag::Compound(fields.into_iter().map(|(k, v)| (k, sorted(v))).collect())
            }
            Tag::List(l) => Tag::List(l.into_iter().map(sorted).collect()),
            t => t,
        }
    }
    tag_bytes(&sorted(part_tag(p)))
}

fn part_from_tag(t: &Tag) -> Part {
    let (id, data) = match t {
        Tag::Compound(p) => {
            let id = match p.get(&"Id".into()) {
                Some(Tag::String(s)) => s.to_string_lossy(),
                _ => String::new(),
            };
            let data = match p.get(&"Data".into()) {
                Some(Tag::Compound(d)) => compound_to_bytes(d),
                _ => Vec::new(),
            };
            (id, data)
        }
        _ => (String::new(), Vec::new()),
    };
    Part {
        id,
        data,
        raw: tag_bytes(t),
        raw_kind: RawKind::Part,
    }
}

fn version_of(p: &Compound) -> Option<u16> {
    match p.get(&"Version".into()) {
        Some(Tag::Int(v)) => u16::try_from(*v).ok(),
        Some(Tag::Short(v)) => u16::try_from(*v).ok(),
        Some(Tag::Byte(v)) => u16::try_from(*v).ok(),
        Some(Tag::Long(v)) => u16::try_from(*v).ok(),
        _ => None,
    }
}

/// The built-in id of a compound part, when it is a readable Create built-in: `Id` is a
/// `create:` string, `Data` is a compound, and there is no unreadable/nonzero `Version` sibling.
fn builtin_id(p: &Compound) -> Option<String> {
    if p.get(&"Version".into()).is_some() && version_of(p) != Some(0) {
        return None;
    }
    if !matches!(p.get(&"Data".into()), Some(Tag::Compound(_))) {
        return None;
    }
    let Tag::String(s) = p.get(&"Id".into())? else {
        return None;
    };
    let raw = s.to_string_lossy();
    raw.strip_prefix("create:").map(str::to_owned)
}

fn condition_from_tag(t: &Tag) -> Condition {
    let Tag::Compound(p) = t else {
        return Condition::Addon(part_from_tag(t));
    };
    let d = match p.get(&"Data".into()) {
        Some(Tag::Compound(d)) => d,
        _ => return Condition::Addon(part_from_tag(t)),
    };
    let int = |k: &str| match d.get(&k.into()) {
        Some(Tag::Int(i)) => *i,
        Some(Tag::Byte(b)) => i32::from(*b),
        _ => 0,
    };
    let text = |k: &str| match d.get(&k.into()) {
        Some(Tag::String(s)) => s.to_string_lossy(),
        _ => String::new(),
    };
    let unit = TimeUnit::from_ordinal(int("TimeUnit"));
    match builtin_id(p).as_deref() {
        Some("delay") => Condition::Delay {
            value: int("Value"),
            unit,
        },
        Some("idle") => Condition::Idle {
            value: int("Value"),
            unit,
        },
        Some("time_of_day") => Condition::TimeOfDay {
            hour: int("Hour"),
            minute: int("Minute"),
            rotation: int("Rotation"),
        },
        Some("player_count") => Condition::PlayerCount {
            count: int("Count"),
            exact: int("Exact") != 0,
        },
        Some("item_threshold") => Condition::ItemThreshold {
            op: Op::from_ordinal(int("Operator") % 3),
            threshold: text("Threshold").trim().parse().unwrap_or(0),
            stacks: int("Measure") == 1,
            item: stack_of_tag(d.get(&"Item".into())),
        },
        Some("fluid_threshold") => Condition::FluidThreshold {
            op: Op::from_ordinal(int("Operator") % 3),
            threshold: text("Threshold").trim().parse().unwrap_or(0),
            item: stack_of_tag(d.get(&"Bucket".into())),
        },
        Some("redstone_link") => {
            let mut freq = [Stack::new(), Stack::new()];
            if let Some(Tag::List(l)) = d.get(&"Frequency".into()) {
                for (f, t) in freq.iter_mut().zip(l) {
                    *f = stack_of_tag(Some(t));
                }
            }
            Condition::RedstoneLink {
                freq,
                inverted: int("Inverted") == 1,
            }
        }
        Some("unloaded") => Condition::Unloaded,
        Some("powered") => Condition::Powered,
        _ => Condition::Addon(part_from_tag(t)),
    }
}

/// A schedule as Create writes it (`Schedule.write`): `Entries`, each with its `Instruction`
/// and `Conditions` (groups of `{Id, Data}` for built-ins; opaque parts keep their original saved
/// compound verbatim), `Cyclic` and `Progress`. Built-in bytes are preserved unchanged.
pub fn schedule_to_nbt(s: &Schedule) -> Compound {
    let builtin_part = |id: &str, data: Compound| {
        let mut c = Compound::new();
        c.insert(
            "Id".into(),
            Tag::String(format!("create:{id}").as_str().into()),
        );
        c.insert("Data".into(), Tag::Compound(data));
        Tag::Compound(c)
    };
    let mut entries = Vec::new();
    for e in &s.entries {
        if let Instruction::Addon(p) = &e.instruction
            && p.raw_kind == RawKind::Entry
        {
            entries.push(part_tag(p));
            continue;
        }
        let instruction_tag = match builtin_instruction_data(&e.instruction) {
            Some((id, data)) => builtin_part(id, data),
            None => match &e.instruction {
                Instruction::Addon(p) => part_tag(p),
                _ => unreachable!(),
            },
        };
        let mut entry = Compound::new();
        entry.insert("Instruction".into(), instruction_tag);
        let mut groups = Vec::new();
        for g in &e.conditions {
            if let [Condition::Addon(p)] = g.as_slice()
                && p.raw_kind == RawKind::Column
            {
                groups.push(part_tag(p));
                continue;
            }
            groups.push(Tag::List(
                g.iter()
                    .map(|c| match builtin_condition_data(c) {
                        Some((id, d)) => builtin_part(id, d),
                        None => match c {
                            Condition::Addon(p) => part_tag(p),
                            _ => unreachable!(),
                        },
                    })
                    .collect(),
            ));
        }
        // Java omits `Conditions` for Rename/Throttle entries that have none.
        let marker = matches!(
            e.instruction,
            Instruction::Rename(_) | Instruction::Throttle(_)
        );
        if !marker || !e.conditions.is_empty() {
            entry.insert("Conditions".into(), Tag::List(groups));
        }
        entries.push(Tag::Compound(entry));
    }
    let mut c = Compound::new();
    c.insert("Entries".into(), Tag::List(entries));
    c.insert("Cyclic".into(), Tag::Byte(i8::from(s.cyclic)));
    c.insert("Progress".into(), Tag::Int(s.saved_progress as i32));
    c
}

/// A schedule as [`schedule_to_nbt`] wrote it. Unknown, addon, versioned or malformed parts and
/// columns are kept intact as [`Instruction::Addon`] / [`Condition::Addon`] rather than dropped
/// or coerced.
pub fn schedule_from_nbt(c: &Compound) -> Schedule {
    let int = |c: &Compound, k: &str| match c.get(&k.into()) {
        Some(Tag::Int(i)) => *i,
        Some(Tag::Byte(b)) => i32::from(*b),
        _ => 0,
    };
    let text = |c: &Compound, k: &str| match c.get(&k.into()) {
        Some(Tag::String(s)) => s.to_string_lossy(),
        _ => String::new(),
    };
    let mut entries = Vec::new();
    let raw_entry = |tag: &Tag| Entry {
        instruction: Instruction::Addon(Part {
            raw: tag_bytes(tag),
            raw_kind: RawKind::Entry,
            ..Part::default()
        }),
        conditions: Vec::new(),
    };
    if let Some(Tag::List(list)) = c.get(&"Entries".into()) {
        for tag in list {
            let Tag::Compound(e) = tag else {
                entries.push(raw_entry(tag));
                continue;
            };
            let instruction = match e.get(&"Instruction".into()) {
                Some(Tag::Compound(p)) => match p.get(&"Data".into()) {
                    Some(Tag::Compound(d)) => match builtin_id(p).as_deref() {
                        Some("destination") => Instruction::Destination(text(d, "Text")),
                        Some("package_delivery") => Instruction::DeliverPackages,
                        Some("package_retrieval") => Instruction::FetchPackages(text(d, "Text")),
                        Some("rename") => Instruction::Rename(text(d, "Text")),
                        Some("throttle") => Instruction::Throttle(int(d, "Value").clamp(5, 100)),
                        _ => Instruction::Addon(part_from_tag(&Tag::Compound(p.clone()))),
                    },
                    _ => Instruction::Addon(part_from_tag(&Tag::Compound(p.clone()))),
                },
                _ => {
                    entries.push(raw_entry(tag));
                    continue;
                }
            };
            let conditions_tag = e.get(&"Conditions".into());
            let malformed_conditions = match conditions_tag {
                Some(Tag::List(_)) => false,
                Some(_) => true,
                // Java omits the list for instructions that take no conditions.
                None => instruction.supports_conditions(),
            };
            if malformed_conditions {
                entries.push(raw_entry(tag));
                continue;
            }
            let mut conditions = Vec::new();
            if let Some(Tag::List(groups)) = conditions_tag {
                for g in groups {
                    match g {
                        Tag::List(items) => {
                            conditions.push(items.iter().map(condition_from_tag).collect());
                        }
                        other => {
                            conditions.push(vec![Condition::Addon(Part {
                                raw: tag_bytes(other),
                                raw_kind: RawKind::Column,
                                ..Part::default()
                            })]);
                        }
                    }
                }
            }
            entries.push(Entry {
                instruction,
                conditions,
            });
        }
    }
    Schedule {
        saved_progress: int(c, "Progress").max(0) as usize,
        cyclic: int(c, "Cyclic") != 0,
        entries,
    }
}

/// Who sits on a train's seats, into its saved `c`: carriage, seat, UUID as four ints; a mob's
/// data (`Passengers`) by its place in that list.
pub(super) fn riders_to_nbt(c: &mut Compound, riders: &[super::riding::Rider]) {
    let kept: Vec<Tag> = riders
        .iter()
        .enumerate()
        .filter_map(|(i, r)| {
            let mut p = Compound::new();
            p.insert("Rider".into(), Tag::Int(i as i32));
            p.insert("Data".into(), Tag::Compound(r.3.clone()?));
            Some(Tag::Compound(p))
        })
        .collect();
    crate::glue::put_or_remove(
        c,
        "passengers",
        (!kept.is_empty()).then_some(Tag::List(kept)),
    );
    let seated: Vec<i32> = riders
        .iter()
        .flat_map(|&(car, l, u, _)| {
            [
                i32::from(car),
                l[0],
                l[1],
                l[2],
                (u >> 96) as i32,
                (u >> 64) as i32,
                (u >> 32) as i32,
                u as i32,
            ]
        })
        .collect();
    crate::glue::put_or_remove(
        c,
        "riders",
        (!seated.is_empty()).then_some(Tag::IntArray(seated)),
    );
}

/// A train's riders as saved: carriage, local seat, the rider's uuid and a mob's data.
pub type Riders = Vec<super::riding::Rider>;

pub(super) fn riders_from_nbt(c: &Compound) -> Riders {
    let mut riders: Riders = ints(c, "riders").map_or_else(Vec::new, |v| {
        v.as_chunks::<8>()
            .0
            .iter()
            .map(|r| {
                let u = (u128::from(r[4] as u32) << 96)
                    | (u128::from(r[5] as u32) << 64)
                    | (u128::from(r[6] as u32) << 32)
                    | u128::from(r[7] as u32);
                (r[0] as u16, [r[1], r[2], r[3]], u, None)
            })
            .collect()
    });
    if let Some(Tag::List(kept)) = c.get(&"passengers".into()) {
        for p in kept {
            let Tag::Compound(p) = p else { continue };
            if let (Some(Tag::Int(i)), Some(Tag::Compound(d))) =
                (p.get(&"Rider".into()), p.get(&"Data".into()))
                && let Some(r) = usize::try_from(*i).ok().and_then(|i| riders.get_mut(i))
            {
                r.3 = Some(d.clone());
            }
        }
    }
    riders
}

/// Trains saved (`trains_to_nbt`), each with its riders and its cargo as saved with it; saves
/// from before carriages (one block list, no `carriages`) and trains that do not read are dropped
/// whole, so what a train keeps is always its own. A column's older save names no levels: its
/// trains are in `dim`, the column's.
pub fn trains_from_nbt(
    host: &dyn Host,
    dim: usize,
    data: &Compound,
) -> Vec<(TrainOnTrack, Riders, Option<Tag>)> {
    let Some(Tag::List(list)) = data.get(&"trains".into()) else {
        return Vec::new();
    };
    let f = |v: i32| f64::from(crate::glue::f32_from_int_bits(v));
    list.iter()
        .filter_map(|c| {
            let Tag::Compound(c) = c else { return None };
            let (Some(p), Some(m), Some(b), Some(k), Some(sp), Some(Tag::List(cars))) = (
                ints(c, "points"),
                ints(c, "motion"),
                ints(c, "bogeys"),
                ints(c, "carriages"),
                ints(c, "spacing"),
                c.get(&"cars".into()),
            ) else {
                return None;
            };
            let m = SavedMotion::decode(m)?;
            if p.len() < 20 || p.len() != b.len() * 20 {
                return None;
            }
            // Where each node and station is: `dim` unless the save names levels (`dimensions`,
            // `dims`; see `trains_to_nbt`).
            let palette: Vec<usize> = match c.get(&"dimensions".into()) {
                Some(Tag::List(l)) => l
                    .iter()
                    .map(|t| match t {
                        Tag::String(id) => crate::glue::world::level_index(&id.to_string_lossy()),
                        _ => None,
                    })
                    .collect::<Option<_>>()?,
                _ => Vec::new(),
            };
            let named = ints(c, "dims").filter(|_| !palette.is_empty());
            let level = |i: usize| match named {
                Some(d) => match d.get(i) {
                    Some(&k) if k < 0 => Some(None),
                    Some(&k) => palette.get(k as usize).map(|d| Some(*d)),
                    None => None,
                },
                None => Some(Some(dim)),
            };
            let placed: Vec<Placed> = p
                .as_chunks::<10>()
                .0
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    Some(Placed {
                        from: NodeKey {
                            dim: level(2 * i)??,
                            key: [v[0], v[1], v[2]],
                        },
                        to: NodeKey {
                            dim: level(2 * i + 1)??,
                            key: [v[3], v[4], v[5]],
                        },
                        position: f(v[6]),
                        at: [f(v[7]), f(v[8]), f(v[9])],
                    })
                })
                .collect::<Option<_>>()?;
            let tail = placed.len() * 2;
            let station_dim = |slot: usize| level(tail + slot).flatten().unwrap_or(dim);
            let carriages: Vec<CarriageShape> = k
                .as_chunks::<3>()
                .0
                .iter()
                .map(|v| CarriageShape {
                    first: v[0].max(0) as usize,
                    two: v[1] != 0,
                    bogey_spacing: v[2],
                })
                .collect();
            if carriages.is_empty()
                || carriages
                    .iter()
                    .any(|s| s.first + usize::from(s.two) >= b.len())
            {
                return None;
            }
            let mut presence = vec![Vec::new(); carriages.len()];
            if placed.len() == b.len() * 2 {
                for v in ints(c, "pivots").map_or(&[][..], |v| v).as_chunks::<5>().0 {
                    let (Some(car), Some(&dim)) = (
                        presence.get_mut(v[0] as usize),
                        usize::try_from(v[1]).ok().and_then(|i| palette.get(i)),
                    ) else {
                        continue;
                    };
                    let at = [f(v[2]), f(v[3]), f(v[4])];
                    car.push(Dimensional::across(dim, Some(NodeAt { dim, at })));
                }
            }
            let cars: Vec<Vec<([i32; 3], u32)>> = cars
                .iter()
                .map(|car| {
                    let Tag::Compound(car) = car else {
                        return Vec::new();
                    };
                    let (Some(Tag::IntArray(o)), Some(Tag::List(s))) =
                        (car.get(&"blocks".into()), car.get(&"states".into()))
                    else {
                        return Vec::new();
                    };
                    o.as_chunks::<3>()
                        .0
                        .iter()
                        .zip(s)
                        .filter_map(|(o, s)| {
                            let Tag::String(s) = s else { return None };
                            Some((
                                [o[0], o[1], o[2]],
                                super::car_of_text(host, &s.to_string_lossy())?,
                            ))
                        })
                        .collect()
                })
                .collect();
            let schedule = match c.get(&SCHEDULE.into()) {
                Some(Tag::Compound(s)) => Some(schedule_from_nbt(s)),
                _ => None,
            };
            let mut runtime = Runtime::new();
            if let Some(Tag::String(t)) = c.get(&"title".into()) {
                runtime.title = t.to_string_lossy();
            }
            if let (Some(s), Some(r)) = (&schedule, ints(c, "runtime"))
                && r.len() >= 4
            {
                runtime.auto = r[0] != 0;
                runtime.current = r[1].max(0) as usize;
                // An older save has no `Completed`.
                runtime.completed = r.get(4).is_some_and(|&c| c != 0);
                // In transit it goes on along its path (`ticksInTransit` starts again, as in
                // Create); waiting, it keeps how far its conditions are.
                runtime.state = match r[2] {
                    2 => State::PostTransit,
                    1 if m.nav.is_some() => State::InTransit,
                    _ => State::PreTransit,
                };
                runtime.paused = r[3] != 0;
                // `TransitTimes`, kept when there is one an entry.
                runtime.predictions = vec![create_engine::schedule::TBD; s.entries.len()];
                if let Some(t) = ints(c, "transit")
                    && t.len() == s.entries.len()
                {
                    runtime.predictions.clone_from(t);
                }
                if runtime.state == State::PostTransit {
                    let groups = s
                        .entries
                        .get(runtime.current)
                        .map_or(0, |e| e.conditions.len());
                    runtime.progress = match ints(c, "conditions") {
                        Some(p) if p.len() == groups * 2 => p
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .map(|&[done, time]| (done.max(0) as usize, time))
                            .collect(),
                        // An older save, or one that doesn't fit the entry: from the start.
                        _ => vec![(0, 0); groups],
                    };
                    runtime.counted = match c.get(&COUNTED.into()) {
                        Some(Tag::Int(n)) => Some(*n),
                        _ => None,
                    };
                }
            }
            // `[level, x, y, z]` each.
            let places = |key: &str| -> Vec<Place> {
                let places = ints(c, key).map_or(&[][..], |v| v).as_chunks::<4>().0;
                let place = |v: &[i32; 4]| {
                    Some(Place {
                        dim: *palette.get(usize::try_from(v[0]).ok()?)?,
                        pos: [v[1], v[2], v[3]],
                    })
                };
                // One that isn't read, of a level that is gone: none are.
                (places.iter().map(place).collect::<Option<_>>()).unwrap_or_default()
            };
            let node = |p: Place| NodeKey {
                dim: p.dim,
                key: p.pos,
            };
            // An older save has no path: a way is looked for.
            let trip = ints(c, TRIP).filter(|t| t.len() >= 3);
            let nav = m.nav.map(|station| Nav {
                station: Place {
                    dim: station_dim(1),
                    pos: station,
                },
                distance: trip.map_or(f64::MAX, |t| f(t[1])),
                started_at: trip.map_or(0.0, |t| f(t[0])),
                path: Vec::new(),
                route: (places(PATH).as_chunks::<2>().0.iter())
                    .map(|edge| edge.map(node))
                    .collect(),
                behind: m.behind,
                signal: None,
                cross: false,
                at_signal: false,
                ticks_waiting: trip.map_or(0, |t| t[2]),
                gone: None,
            });
            let derailed = matches!(c.get(&"derailed".into()), Some(Tag::Byte(1)));
            let conductor_count = carriages.len();
            // `CarriageContraption.assemble` counted them, and an addon's may look different since.
            // Older saves have no count.
            let conducting = |bits: &i32| [bits & 1 != 0, bits & 2 != 0];
            let block_conductors = match ints(c, BLOCK_CONDUCTORS) {
                Some(bits) if bits.len() == cars.len() => bits.iter().map(conducting).collect(),
                _ => super::conductor::block_conductors(host, &cars, m.heading),
            };
            let key = ints(c, "key").and_then(|v| ints_to_key(v)).unwrap_or(0);
            let train = TrainOnTrack {
                id: 0,
                key,
                train: Train {
                    paces: Default::default(),
                    points: Vec::new(),
                    bogeys: bogeys_from_nbt(host, b, c),
                    carriages,
                    spacing: sp.clone(),
                    double_ended: m.double_ended,
                    speed: m.speed,
                    nav,
                    announce: match c.get(&"announce".into()) {
                        Some(Tag::Byte(1)) => Announce::Loaded,
                        _ => Announce::No,
                    },
                    status: Status::of(ints(c, "owner").and_then(|v| ints_to_key(v))),
                    at_station: m.at_station.map(|pos| Place {
                        dim: station_dim(0),
                        pos,
                    }),
                    manual: None,
                    throttle: m.throttle,
                    reserved: places(HELD),
                    placed,
                    bound: false,
                    stalled: false,
                    speed_before_stall: None,
                    waiting: false,
                    derailed,
                    // `Train.read` loads the graph if it was saved: a crashed train comes back
                    // graphless. A derailed train saved without the key crashed, as every
                    // derailment did before stress derailments.
                    crashed: derailed && !matches!(c.get(&"crashed".into()), Some(Tag::Byte(0))),
                    fuel: create_engine::trains::Fuel::of(match c.get(&"fuel".into()) {
                        Some(Tag::Int(ticks)) => *ticks,
                        _ => 0,
                    }),
                    backwards: false,
                    ran_red: false,
                    presence,
                },
                cars,
                heading: m.heading,
                schedule,
                runtime,
                idle: 0,
                sent: Default::default(),
                way: Default::default(),
                fresh: true,
                name: match c.get(&"name".into()) {
                    Some(Tag::String(n)) => n.to_string_lossy(),
                    _ => String::new(),
                },
                icon: match c.get(&"icon".into()) {
                    Some(Tag::Int(i)) => (*i).clamp(0, 2) as u8,
                    _ => 0,
                },
                players: 0,
                probes: Default::default(),
                // As `Carriage.read`: none where the save has none (`getBoolean`).
                conductors: (0..conductor_count)
                    .map(|k| {
                        ints(c, "conductors")
                            .and_then(|v| v.get(k))
                            .map_or([false; 2], conducting)
                    })
                    .collect(),
                block_conductors,
            };
            let mut train = train;
            restore_bogey_blocks(&mut train);
            Some((train, riders_from_nbt(c), c.get(&"cargo".into()).cloned()))
        })
        .collect()
}

/// Stations: position, name, the assembly direction while in assembly mode (`assembling`), the
/// name of the train last taken apart there (`prev_train`) and the schedule they hold.
pub fn stations_to_nbt(list: &[SavedStation]) -> Tag {
    Tag::List(
        list.iter()
            .map(|s| {
                let mut c = Compound::new();
                c.insert("pos".into(), Tag::IntArray(s.pos.to_vec()));
                c.insert("name".into(), Tag::String(s.name.as_str().into()));
                if let Some(d) = s.assembling {
                    c.insert("assembling".into(), Tag::IntArray(d.to_vec()));
                }
                if let Some(n) = &s.prev_train {
                    c.insert("prev_train".into(), Tag::String(n.as_str().into()));
                }
                if let Some(a) = &s.auto_schedule {
                    c.insert("auto_schedule".into(), Tag::Compound(schedule_to_nbt(a)));
                }
                Tag::Compound(c)
            })
            .collect(),
    )
}

/// Stations in `tag` (`stations_to_nbt`'s list).
pub fn stations_of(tag: Option<&Tag>) -> Vec<SavedStation> {
    let Some(Tag::List(list)) = tag else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|t| {
            let Tag::Compound(c) = t else { return None };
            let (Some(p), Some(Tag::String(n))) = (ints(c, "pos"), c.get(&"name".into())) else {
                return None;
            };
            let pos: [i32; 3] = p.as_slice().try_into().ok()?;
            Some(SavedStation {
                pos,
                name: n.to_string_lossy(),
                assembling: ints(c, "assembling").and_then(|d| d.as_slice().try_into().ok()),
                prev_train: match c.get(&"prev_train".into()) {
                    Some(Tag::String(n)) => Some(n.to_string_lossy()),
                    _ => None,
                },
                auto_schedule: match c.get(&"auto_schedule".into()) {
                    Some(Tag::Compound(a)) => Some(schedule_from_nbt(a)),
                    _ => None,
                },
            })
        })
        .collect()
}

/// Curves as saved (`TrackBlockEntity.write`'s `Connections`): ends, numbers, girder and
/// material id (always written, stock as `create:andesite`).
pub fn curves_to_nbt(list: &[Saved]) -> Tag {
    Tag::List(list.iter().map(|s| Tag::Compound(curve_tag(s))).collect())
}

fn curve_tag(s: &Saved) -> Compound {
    let (i, f) = s.numbers();
    let mut c = Compound::new();
    c.insert("ends".into(), Tag::IntArray(i.to_vec()));
    c.insert(
        "curve".into(),
        Tag::List(f.iter().map(|v| Tag::Double(v.to_bits())).collect()),
    );
    c.insert("Material".into(), Tag::String(s.material.as_str().into()));
    if s.girder {
        c.insert("Girder".into(), Tag::Byte(1));
    }
    c
}

/// Curves in `tag` (`curves_to_nbt`'s list).
pub fn curves_of(tag: Option<&Tag>) -> Vec<Saved> {
    listed(tag, true)
}

const PRIMARY: &str = "Primary";

/// The entry for curve `s` that a schematic's print gives the track at its other end: Java's `writeSafe`
/// writes every curve a track holds (`writeTurns`), this copy with `Primary` false.
pub fn secondary_to_nbt(s: &Saved) -> Tag {
    let mut c = curve_tag(&s.clone().secondary());
    c.insert(PRIMARY.into(), Tag::Byte(0));
    Tag::Compound(c)
}

/// Adds to a track's `data` its copies of the curves drawn from other tracks, as a schematic's file
/// holds them (`writeTurns`): `Connections` has the ones it draws itself.
pub fn list_far_copies(dim: usize, pos: [i32; 3], data: &mut Compound) {
    let far = with_world(|w| w.dims[dim].track_curves.drawn_to(pos)).unwrap_or_default();
    if far.is_empty() {
        return;
    }
    let mut list = match data.remove(&"Connections".into()) {
        Some(Tag::List(list)) => list,
        _ => Vec::new(),
    };
    list.extend(far.iter().map(secondary_to_nbt));
    data.insert("Connections".into(), Tag::List(list));
}

/// The copies in `tag` of curves drawn from another track ([`secondary_to_nbt`]).
pub fn secondaries_of(tag: Option<&Tag>) -> Vec<Saved> {
    listed(tag, false)
}

fn listed(tag: Option<&Tag>, primary: bool) -> Vec<Saved> {
    let Some(Tag::List(list)) = tag else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|t| {
            let Tag::Compound(c) = t else { return None };
            if matches!(c.get(&PRIMARY.into()), Some(Tag::Byte(0))) == primary {
                return None;
            }
            let i: [i32; 6] = ints(c, "ends")?.as_slice().try_into().ok()?;
            let Some(Tag::List(f)) = c.get(&"curve".into()) else {
                return None;
            };
            let f: Vec<f64> = f
                .iter()
                .filter_map(|v| match v {
                    Tag::Double(b) => Some(f64::from_bits(*b)),
                    _ => None,
                })
                .collect();
            let mut s = Saved::from_numbers(i, f.try_into().ok()?);
            s.girder = matches!(c.get(&"Girder".into()), Some(Tag::Byte(1)));
            // Legacy curves without Material (or blank, Create 0.5) read as stock andesite, as
            // does one that is no id or is too long to keep (`TrackMaterial.deserialize`). A
            // well-formed id no active material has is kept as written, in saves too; while it
            // is unknown or inactive the curve is crossed, drawn, dropped and refunded as
            // Create's own track.
            let material = match c.get(&"Material".into()) {
                Some(Tag::String(id)) => id.to_string_lossy(),
                _ => String::new(),
            };
            s.material = create_engine::track::curve_material(Some(&material)).to_owned();
            Some(s)
        })
        .collect()
}

/// The levels a save names, by the order they were first written (`DimensionPalette`): a level
/// is saved as its index here.
#[derive(Default)]
struct Palette(Vec<usize>);

impl Palette {
    /// The index of level `dim`; none for a level the server no longer names.
    fn index(&mut self, dim: usize) -> Option<i32> {
        level_id(dim)?;
        let i = match self.0.iter().position(|d| *d == dim) {
            Some(i) => i,
            None => {
                self.0.push(dim);
                self.0.len() - 1
            }
        };
        Some(i as i32)
    }

    /// `[level, x, y, z]`.
    fn place(&mut self, p: Place) -> Option<[i32; 4]> {
        Some([self.index(p.dim)?, p.pos[0], p.pos[1], p.pos[2]])
    }

    fn names(&self) -> Tag {
        Tag::List(
            self.0
                .iter()
                .filter_map(|d| level_id(*d))
                .map(|id| Tag::String(id.as_str().into()))
                .collect(),
        )
    }
}

/// The parts of Create for Java's railway file this one has taken in ([`JAVAS_POINTS`]).
const JAVAS_READ: &str = "JavasRead";
/// The points of Java's `RailGraphs`.
pub(super) const JAVAS_POINTS: &str = "points";
/// The stations of Java's file whose column hasn't come since (`Railway::awaited`).
const AWAITED: &str = "Awaited";
/// The trains of Java's file that came, four ints each (`Railway::javas_trains`).
pub(super) const JAVAS_TRAINS: &str = "JavasTrains";
/// The railway file's stations, by level.
pub(super) const STATIONS: &str = "Stations";

/// The track, signals, observers, other mods' edge points, stations and curves of every level, as
/// the railway keeps them (`RailGraphs`; the port builds its graph from them). Levels are named
/// once, in `Dimensions`.
pub fn structure_to_nbt(w: &CreateWorld) -> Compound {
    let r = &w.railway;
    let mut palette = Palette::default();
    let mut data = Compound::new();

    let mut tracks: Vec<_> = r.tracks.iter().collect();
    tracks.sort_by_key(|(p, _)| **p);
    let tracks = tracks
        .into_iter()
        .filter_map(|(p, shape)| {
            let [d, x, y, z] = palette.place(*p)?;
            Some([
                d,
                x,
                y,
                z,
                TrackShape::ALL.iter().position(|s| s == shape)? as i32,
            ])
        })
        .flatten()
        .collect();
    data.insert("Tracks".into(), Tag::IntArray(tracks));

    // Other mods' track by its material (`TrackEdge.write`), the materials named once.
    let mut laid: Vec<_> = r.track_materials().iter().collect();
    laid.sort_by_key(|(p, _)| **p);
    if !laid.is_empty() {
        let mut materials: Vec<&str> = Vec::new();
        let mut rows = Vec::new();
        for (p, id) in laid {
            let Some(place) = palette.place(*p) else {
                continue;
            };
            let known = materials.iter().position(|m| **m == **id);
            let i = known.unwrap_or_else(|| {
                materials.push(id);
                materials.len() - 1
            });
            rows.extend(place);
            rows.push(i as i32);
        }
        let names = materials.into_iter().map(|m| Tag::String(m.into()));
        data.insert("TrackMaterials".into(), Tag::List(names.collect()));
        data.insert("TracksLaid".into(), Tag::IntArray(rows));
    }

    let mut portals: Vec<_> = r.portals.iter().collect();
    portals.sort_by_key(|(p, _)| **p);
    let portals = portals
        .into_iter()
        .filter_map(|(a, b)| Some([palette.place(*a)?, palette.place(*b)?].concat()))
        .flatten()
        .collect();
    data.insert("Portals".into(), Tag::IntArray(portals));

    let mut signals: Vec<_> = r.signals.iter().collect();
    signals.sort_by_key(|(p, _)| **p);
    let signals = signals
        .into_iter()
        .filter_map(|(p, s)| {
            let [d, x, y, z] = palette.place(*p)?;
            Some([
                d,
                x,
                y,
                z,
                i32::from(s.kind == SignalType::Cross),
                i32::from(s.powered),
            ])
        })
        .flatten()
        .collect();
    data.insert("Signals".into(), Tag::IntArray(signals));

    let mut targets: Vec<_> = r.targets.iter().collect();
    targets.sort_by_key(|(p, _)| **p);
    let targets = targets
        .into_iter()
        .filter_map(|(p, t)| {
            let [d, x, y, z] = palette.place(*p)?;
            let b = t.bezier;
            Some([
                d,
                x,
                y,
                z,
                t.track[0],
                t.track[1],
                t.track[2],
                i32::from(t.front),
                i32::from(b.is_some()),
                b.map_or(0, |b| b.key[0]),
                b.map_or(0, |b| b.key[1]),
                b.map_or(0, |b| b.key[2]),
                b.map_or(0, |b| b.segment),
            ])
        })
        .flatten()
        .collect();
    data.insert("Targets".into(), Tag::IntArray(targets));

    let mut observers: Vec<_> = r.observers.iter().collect();
    observers.sort_by_key(|(p, _)| **p);
    let observers = observers
        .into_iter()
        .filter_map(|(p, o)| {
            let [d, x, y, z] = palette.place(*p)?;
            Some([d, x, y, z, i32::from(o.filtered), i32::from(o.lit)])
        })
        .flatten()
        .collect();
    data.insert("Observers".into(), Tag::IntArray(observers));

    // Other mods' edge points, by the block each is (named once, in `PointBlocks`): its cost, and
    // whether it stood on the graph, so it binds first again.
    let mut points: Vec<_> = r.points.iter().collect();
    points.sort_by_key(|(p, _)| **p);
    let mut blocks: Vec<&str> = Vec::new();
    let points = points
        .into_iter()
        .filter_map(|(p, e)| {
            let [d, x, y, z] = palette.place(*p)?;
            let block = match blocks.iter().position(|b| *b == e.block) {
                Some(i) => i,
                None => {
                    blocks.push(&e.block);
                    blocks.len() - 1
                }
            };
            Some([
                d,
                x,
                y,
                z,
                block as i32,
                e.cost.penalty as i32,
                i32::from(e.cost.directional),
                i32::from(e.held),
            ])
        })
        .flatten()
        .collect();
    if !blocks.is_empty() {
        data.insert("Points".into(), Tag::IntArray(points));
        let names = blocks.iter().map(|b| Tag::String((*b).into())).collect();
        data.insert("PointBlocks".into(), Tag::List(names));
    }

    let mut by_level: Vec<(usize, Vec<SavedStation>)> = Vec::new();
    for (dim, station) in r.saved_stations() {
        match by_level.last_mut() {
            Some((d, list)) if *d == dim => list.push(station),
            _ => by_level.push((dim, vec![station])),
        }
    }
    let stations = by_level
        .iter()
        .filter_map(|(dim, list)| {
            Some(Tag::Compound(Compound::from([
                ("Dim".into(), Tag::Int(palette.index(*dim)?)),
                ("Stations".into(), stations_to_nbt(list)),
            ])))
        })
        .collect();
    data.insert(STATIONS.into(), Tag::List(stations));

    if !r.javas_read.is_empty() {
        let parts = r.javas_read.iter().map(|p| Tag::String(p.as_str().into()));
        data.insert(JAVAS_READ.into(), Tag::List(parts.collect()));
    }
    if let Some(trains) = &r.javas_trains {
        data.insert(JAVAS_TRAINS.into(), keys_to_nbt(trains));
    }
    let mut awaited: Vec<_> = r.awaited.iter().collect();
    awaited.sort_by_key(|(p, _)| **p);
    let awaited: Vec<Tag> = awaited
        .into_iter()
        .filter_map(|(p, s)| {
            let mut c = Compound::from([
                ("Pos".into(), Tag::IntArray(palette.place(*p)?.to_vec())),
                ("Assembling".into(), Tag::Byte(i8::from(s.assembling))),
            ]);
            if let Some(name) = &s.name {
                c.insert("Name".into(), Tag::String(name.as_str().into()));
            }
            Some(Tag::Compound(c))
        })
        .collect();
    if !awaited.is_empty() {
        data.insert(AWAITED.into(), Tag::List(awaited));
    }

    let curves = w
        .dims
        .iter()
        .enumerate()
        .filter_map(|(dim, d)| {
            let list = d.track_curves.primaries();
            if list.is_empty() {
                return None;
            }
            Some(Tag::Compound(Compound::from([
                ("Dim".into(), Tag::Int(palette.index(dim)?)),
                ("Curves".into(), curves_to_nbt(&list)),
            ])))
        })
        .collect();
    data.insert("Curves".into(), Tag::List(curves));
    data.insert("Dimensions".into(), palette.names());
    // The id counter, so a train assembled after a reload never takes a gone train's id.
    data.insert("TrainId".into(), Tag::Int(r.last_train_id as i32));
    if r.train_key_salt != 0 {
        data.insert("TrainKeySalt".into(), Tag::Long(r.train_key_salt as i64));
    }
    if r.last_train_key != 0 {
        data.insert("TrainKeySeq".into(), Tag::Long(r.last_train_key as i64));
    }
    data
}

fn int_rows(data: &Compound, key: &str) -> Vec<i32> {
    crate::glue::packages::ints(data.get(&key.into()))
}

/// The engine's levels for the names [`structure_to_nbt`] saved, in the order it saved them; a
/// level is `None` only while no world is open. Asked before the world is borrowed: naming a level
/// may add it to the world.
pub fn structure_levels(data: &Compound) -> Vec<Option<usize>> {
    match data.get(&"Dimensions".into()) {
        Some(Tag::List(names)) => names
            .iter()
            .map(|t| match t {
                Tag::String(id) => level_index(&id.to_string_lossy()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// What [`structure_to_nbt`] saved, put into the railway. A level the server lacks keeps its place
/// in the world, as in Create (`DimensionPalette.decode`); what is in it comes back with the level.
pub fn structure_from_nbt(w: &mut CreateWorld, levels: &[Option<usize>], data: &Compound) {
    if let Some(Tag::Int(last)) = data.get(&"TrainId".into()) {
        w.railway.last_train_id = *last as u32;
    }
    if let Some(Tag::Long(salt)) = data.get(&"TrainKeySalt".into()) {
        w.railway.train_key_salt = *salt as u64;
    }
    if let Some(Tag::Long(seq)) = data.get(&"TrainKeySeq".into()) {
        w.railway.last_train_key = *seq as u64;
    }
    let level = |i: i32| usize::try_from(i).ok().and_then(|i| *levels.get(i)?);
    let place = |row: &[i32]| {
        Some(Place {
            dim: level(row[0])?,
            pos: [row[1], row[2], row[3]],
        })
    };
    let materials: Vec<Option<std::sync::Arc<str>>> = match data.get(&"TrackMaterials".into()) {
        Some(Tag::List(names)) => names
            .iter()
            .map(|t| match t {
                Tag::String(id) => Some(id.to_string_lossy()),
                _ => None,
            })
            .map(|id| {
                Some(
                    id.filter(|id| create_engine::track::is_material_id(id))?
                        .into(),
                )
            })
            .collect(),
        _ => Vec::new(),
    };
    let laid: std::collections::HashMap<Place, std::sync::Arc<str>> = int_rows(data, "TracksLaid")
        .as_chunks::<5>()
        .0
        .iter()
        .filter_map(|row| {
            let i = usize::try_from(row[4]).ok()?;
            Some((place(&row[..4])?, materials.get(i)?.clone()?))
        })
        .collect();
    for row in int_rows(data, "Tracks").as_chunks::<5>().0 {
        let shape = usize::try_from(row[4])
            .ok()
            .and_then(|i| TrackShape::ALL.get(i));
        if let (Some(at), Some(shape)) = (place(&row[..4]), shape) {
            w.railway.lay_track(at, *shape, laid.get(&at).cloned());
        }
    }
    for row in int_rows(data, "Portals").as_chunks::<8>().0 {
        if let (Some(a), Some(b)) = (place(&row[..4]), place(&row[4..])) {
            w.railway.set_portal(a, Some(b));
        }
    }
    for row in int_rows(data, "Signals").as_chunks::<6>().0 {
        if let Some(at) = place(&row[..4]) {
            let kind = if row[4] != 0 {
                SignalType::Cross
            } else {
                SignalType::Entry
            };
            w.railway.add_signal(at, kind, row[5] != 0);
        }
    }
    // Saved before stations and observers kept their pick: signals' picks, on straight track.
    for row in int_rows(data, "SignalTargets").as_chunks::<8>().0 {
        if let Some(at) = place(&row[..4]) {
            let target = Target {
                track: [row[4], row[5], row[6]],
                front: row[7] != 0,
                bezier: None,
            };
            w.railway.set_target(at, Some(target));
        }
    }
    for row in int_rows(data, "Targets").as_chunks::<13>().0 {
        if let Some(at) = place(&row[..4]) {
            let target = Target {
                track: [row[4], row[5], row[6]],
                front: row[7] != 0,
                bezier: (row[8] != 0).then_some(create_engine::network::Bezier {
                    key: [row[9], row[10], row[11]],
                    segment: row[12],
                }),
            };
            w.railway.set_target(at, Some(target));
        }
    }
    for row in int_rows(data, "Observers").as_chunks::<6>().0 {
        if let Some(at) = place(&row[..4]) {
            w.railway.add_observer(at, row[5] != 0);
            w.railway.set_observer_filtered(at, row[4] != 0);
        }
    }
    // Other mods' edge points whose block is registered now (a removed addon's are left out);
    // their block entities correct cost and pick as they load.
    let blocks: Vec<String> = match data.get(&"PointBlocks".into()) {
        Some(Tag::List(names)) => names
            .iter()
            .map(|t| match t {
                Tag::String(id) => id.to_string_lossy(),
                _ => String::new(),
            })
            .collect(),
        _ => Vec::new(),
    };
    for row in int_rows(data, "Points").as_chunks::<8>().0 {
        let block = usize::try_from(row[4]).ok().and_then(|i| blocks.get(i));
        if let (Some(at), Some(block)) = (place(&row[..4]), block) {
            if !crate::glue::trains::points::is_registered_id(block) {
                // Its block may go while its mod is away, and nothing would take the row off
                // then: the next save is without it.
                super::railway_data::mark_unsaved();
                continue;
            }
            let cost = PointPenalty {
                penalty: row[5] as u32,
                directional: row[6] != 0,
            };
            w.railway.load_point(at, block, cost, row[7] != 0);
        }
    }
    let levelled = |key: &str| -> Vec<(usize, Compound)> {
        let Some(Tag::List(list)) = data.get(&key.into()) else {
            return Vec::new();
        };
        list.iter()
            .filter_map(|t| {
                let Tag::Compound(c) = t else { return None };
                let Some(Tag::Int(i)) = c.get(&"Dim".into()) else {
                    return None;
                };
                Some((level(*i)?, c.clone()))
            })
            .collect()
    };
    for (dim, c) in levelled(STATIONS) {
        w.railway
            .load_stations(dim, stations_of(c.get(&"Stations".into())));
    }
    let listed = |key: &str| match data.get(&key.into()) {
        Some(Tag::List(list)) => list.as_slice(),
        _ => &[],
    };
    for part in listed(JAVAS_READ) {
        if let Tag::String(part) = part {
            w.railway.javas_read.insert(part.to_string_lossy());
        }
    }
    w.railway.javas_trains = data.get(&JAVAS_TRAINS.into()).map(keys_from_nbt);
    for t in listed(AWAITED) {
        let Tag::Compound(c) = t else { continue };
        let at = ints(c, "Pos").filter(|p| p.len() == 4);
        if let Some(at) = at.and_then(|p| place(p)) {
            let station = AwaitedStation {
                name: match c.get(&"Name".into()) {
                    Some(Tag::String(name)) => Some(name.to_string_lossy()),
                    _ => None,
                },
                assembling: matches!(c.get(&"Assembling".into()), Some(Tag::Byte(1))),
            };
            w.railway.awaited.insert(at, station);
        }
    }
    for (dim, c) in levelled("Curves") {
        for curve in curves_of(c.get(&"Curves".into())) {
            // A track read from its own save already draws what it holds.
            let track = create_engine::Block::Track;
            if !crate::glue::entity_data::known(dim, curve.from, track) {
                w.dims[dim].track_curves.restore(curve);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_server::{TestServer, isolated_assembly};
    use super::{curves_of, curves_to_nbt, schedule_from_nbt, schedule_to_nbt};
    use super::{trains_from_nbt, trains_to_nbt};

    /// What an addon's schedule part or a ghost slot holds is kept, whatever its size.
    #[test]
    fn big_data_in_a_schedule_is_kept() {
        use super::{part_from_tag, part_tag, stack_of_tag, stack_tag};
        use crate::glue::logistics::names::{testing::shulker, to_nbt};
        let item = Tag::Compound(to_nbt(&shulker()));
        assert_eq!(stack_tag(&stack_of_tag(Some(&item))), item);
        let part = Tag::Compound(Compound::from([
            ("Id".into(), Tag::String("addon:part".into())),
            ("Data".into(), item),
            ("Version".into(), Tag::Int(2)),
        ]));
        assert_eq!(part_tag(&part_from_tag(&part)), part);
    }

    #[test]
    fn a_printed_curve_s_copy_at_its_other_end_is_read_as_that_end_s_alone() {
        use super::{secondaries_of, secondary_to_nbt};
        use crate::platform::Tag;
        use create_engine::track_curves::Saved;
        let mut s = Saved::from_numbers([1, 2, 3, 9, 2, 8], std::array::from_fn(|i| i as f64));
        s.material = "mymod:oak".to_owned();
        let Tag::List(mut list) = curves_to_nbt(std::slice::from_ref(&s)) else {
            panic!("a list")
        };
        list.push(secondary_to_nbt(&s));
        let tag = Some(Tag::List(list));
        assert_eq!(curves_of(tag.as_ref()), vec![s.clone()]);
        assert_eq!(secondaries_of(tag.as_ref()), vec![s.secondary()]);
    }
    use crate::glue::world::with_test_world;
    use crate::platform::{Compound, Tag};
    use create_engine::graph::NodeAt;
    use create_engine::network::{NodeKey, Place};
    use create_engine::schedule::Runtime;
    use create_engine::schedule::State;
    use create_engine::schedule::{Condition, Entry, Instruction, Schedule, TimeUnit};
    use create_engine::track_curves::Saved;
    use create_engine::trains::{
        Announce, Bogey, CarriageShape, Dimensional, Nav, Placed, Train, TrainOnTrack,
    };

    /// A one-bogey train whose two placed points are in levels `at[0]` and `at[1]`.
    fn train(at: [usize; 2], station: Option<Place>) -> TrainOnTrack {
        let placed = at
            .map(|dim| Placed {
                from: NodeKey {
                    dim,
                    key: [0, 64, 0],
                },
                to: NodeKey {
                    dim,
                    key: [8, 64, 0],
                },
                position: 1.5,
                at: [1.5, 64.0, 0.5],
            })
            .to_vec();
        TrainOnTrack {
            id: 1,
            key: 1,
            train: Train {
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
                speed: 0.0,
                nav: None,
                announce: Default::default(),
                status: Default::default(),
                at_station: station,
                manual: None,
                throttle: 1.0,
                reserved: Vec::new(),
                placed,
                bound: false,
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
            cars: vec![Vec::new()],
            heading: [1, 0],
            schedule: None,
            runtime: Runtime::new(),
            idle: 0,
            sent: Default::default(),
            way: Default::default(),
            fresh: true,
            name: String::new(),
            icon: 0,
            players: 0,
            probes: Default::default(),
            conductors: vec![[true, false]],
            block_conductors: Vec::new(),
        }
    }

    fn saved(train: &TrainOnTrack, host: &dyn crate::platform::Host) -> Compound {
        let list = trains_to_nbt(
            host,
            std::slice::from_ref(train),
            &mut |_| Vec::new(),
            &|_| None,
        );
        Compound::from([("trains".into(), list)])
    }

    #[test]
    fn a_train_still_to_announce_itself_does_when_it_is_read_back() {
        isolated_assembly(
            "glue::trains::saved::tests::a_train_still_to_announce_itself_does_when_it_is_read_back",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let lv = s.level();
                    for (was, on_its_way, now) in [
                        (Announce::No, true, Announce::No),
                        (Announce::Yes, true, Announce::Loaded),
                        (Announce::Loaded, true, Announce::Loaded),
                        // `Navigation.write` saves nothing without a destination.
                        (Announce::Yes, false, Announce::No),
                    ] {
                        let mut t = train([0, 0], None);
                        t.train.announce = was;
                        t.train.nav = on_its_way.then(trip);
                        let read = trains_from_nbt(&*lv.host, 0, &saved(&t, &*lv.host));
                        assert_eq!(read[0].0.train.announce, now);
                    }
                });
            },
        );
    }

    #[test]
    fn a_train_keeps_who_assembled_it_and_an_older_one_has_nobody() {
        isolated_assembly(
            "glue::trains::saved::tests::a_train_keeps_who_assembled_it_and_an_older_one_has_nobody",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let lv = s.level();
                    for owner in [Some(0x1234_5678_9ABC_DEF0_0FED_CBA9_8765_4321), None] {
                        let mut t = train([0, 0], None);
                        t.train.status.owner = owner;
                        let data = saved(&t, &*lv.host);
                        let Some(Tag::List(list)) = data.get(&"trains".into()) else {
                            panic!("no trains");
                        };
                        let Tag::Compound(c) = &list[0] else {
                            panic!("not a train");
                        };
                        assert_eq!(c.contains_key(&"owner".into()), owner.is_some());
                        let read = trains_from_nbt(&*lv.host, 0, &data);
                        assert_eq!(read[0].0.train.status.owner, owner);
                    }
                });
            },
        );
    }

    #[test]
    fn a_train_keeps_the_fuel_it_burns_and_an_older_one_has_none() {
        isolated_assembly(
            "glue::trains::saved::tests::a_train_keeps_the_fuel_it_burns_and_an_older_one_has_none",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let lv = s.level();
                    for (left, saves) in [(1234, true), (0, false)] {
                        let mut t = train([0, 0], None);
                        t.train.fuel.left = left;
                        let data = saved(&t, &*lv.host);
                        let Some(Tag::List(list)) = data.get(&"trains".into()) else {
                            panic!("no trains");
                        };
                        let Tag::Compound(c) = &list[0] else {
                            panic!("not a train");
                        };
                        assert_eq!(c.contains_key(&"fuel".into()), saves);
                        let read = trains_from_nbt(&*lv.host, 0, &data);
                        assert_eq!(read[0].0.train.fuel.left, left);
                    }
                });
            },
        );
    }

    /// To a station in level 1, by a path across the portal there.
    fn trip() -> Nav {
        let node = |dim, x| NodeKey {
            dim,
            key: [x, 64, 0],
        };
        Nav {
            station: Place {
                dim: 1,
                pos: [30, 64, 1],
            },
            distance: 150.5,
            started_at: 320.25,
            path: Vec::new(),
            route: vec![[node(0, 8), node(0, 40)], [node(0, 40), node(1, 16)]],
            behind: true,
            signal: None,
            cross: false,
            at_signal: false,
            ticks_waiting: 37,
            gone: None,
        }
    }

    #[test]
    fn a_train_on_its_way_keeps_its_path_and_the_sections_it_holds() {
        isolated_assembly(
            "glue::trains::saved::tests::a_train_on_its_way_keeps_its_path_and_the_sections_it_holds",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let lv = s.level();
                    let mut t = train([0, 0], None);
                    t.schedule = Some(Schedule {
                        entries: vec![Entry::station("A", Vec::new())],
                        cyclic: true,
                        saved_progress: 0,
                    });
                    t.runtime.state = State::InTransit;
                    t.train.nav = Some(trip());
                    t.train.reserved = [0, 1]
                        .map(|dim| Place {
                            dim,
                            pos: [20, 64, 1],
                        })
                        .to_vec();
                    let mut data = saved(&t, &*lv.host);
                    let read = trains_from_nbt(&*lv.host, 0, &data).remove(0).0;
                    assert_eq!(read.runtime.state, State::InTransit);
                    assert_eq!(read.train.reserved, t.train.reserved);
                    assert_eq!(read.train.nav, t.train.nav);
                    // An older save says only where it goes.
                    let Some(Tag::List(list)) = data.get_mut(&"trains".into()) else {
                        panic!("no trains");
                    };
                    let Tag::Compound(c) = &mut list[0] else {
                        panic!("not a train");
                    };
                    for key in [super::TRIP, super::PATH, super::HELD] {
                        assert!(c.remove(&key.into()).is_some(), "{key}");
                    }
                    let read = trains_from_nbt(&*lv.host, 0, &data).remove(0).0;
                    assert_eq!(read.runtime.state, State::InTransit);
                    let nav = read.train.nav.unwrap();
                    assert_eq!((nav.station, nav.behind), (trip().station, true));
                    assert!(nav.route.is_empty() && read.train.reserved.is_empty());
                    // Nor to a station that's gone.
                    t.train.nav.as_mut().unwrap().gone = Some("A".into());
                    let read = trains_from_nbt(&*lv.host, 0, &saved(&t, &*lv.host))
                        .remove(0)
                        .0;
                    assert_eq!(read.runtime.state, State::PreTransit);
                    assert_eq!(read.train.nav, None);
                    // None without a destination.
                    t.train.nav = None;
                    let read = trains_from_nbt(&*lv.host, 0, &saved(&t, &*lv.host));
                    assert_eq!(read[0].0.runtime.state, State::PreTransit);
                });
            },
        );
    }

    #[test]
    fn a_train_saves_its_levels_and_an_older_columns_save_reads_in_the_columns_level() {
        isolated_assembly(
            "glue::trains::saved::tests::a_train_saves_its_levels_and_an_older_columns_save_reads_in_the_columns_level",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let lv = s.level();
                    let station = Place {
                        dim: 0,
                        pos: [3, 64, 1],
                    };
                    let mut data = saved(&train([0, 0], Some(station)), &*lv.host);
                    let read = trains_from_nbt(&*lv.host, 2, &data);
                    assert_eq!(read[0].0.train.at_station, Some(station));
                    // A column's save from before levels were named is the column's level
                    // throughout.
                    let Some(Tag::List(list)) = data.get_mut(&"trains".into()) else {
                        panic!("no trains");
                    };
                    let Tag::Compound(c) = &mut list[0] else {
                        panic!("not a train");
                    };
                    assert!(
                        c.remove(&"dimensions".into()).is_some()
                            && c.remove(&"dims".into()).is_some()
                    );
                    let read = trains_from_nbt(&*lv.host, 2, &data);
                    assert_eq!(read.len(), 1);
                    let t = &read[0].0;
                    assert!(
                        t.train
                            .placed
                            .iter()
                            .all(|p| p.from.dim == 2 && p.to.dim == 2)
                    );
                    assert_eq!(
                        t.train.at_station,
                        Some(Place {
                            dim: 2,
                            pos: [3, 64, 1]
                        })
                    );
                });
            },
        );
    }

    #[test]
    fn a_crashed_train_reads_back_crashed_and_one_derailed_by_stress_does_not() {
        isolated_assembly(
            "glue::trains::saved::tests::a_crashed_train_reads_back_crashed_and_one_derailed_by_stress_does_not",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let lv = s.level();
                    let station = Place {
                        dim: 0,
                        pos: [3, 64, 1],
                    };
                    let mut crashed = train([0, 0], Some(station));
                    crashed.train.derailed = true;
                    crashed.train.crashed = true;
                    let mut stressed = train([0, 0], Some(station));
                    stressed.train.derailed = true;
                    let mut data = saved(&crashed, &*lv.host);
                    let read = &trains_from_nbt(&*lv.host, 0, &data)[0].0.train;
                    assert!(read.derailed && read.crashed);
                    assert_eq!(read.at_station, Some(station));
                    let read = &trains_from_nbt(&*lv.host, 0, &saved(&stressed, &*lv.host))[0]
                        .0
                        .train;
                    assert!(read.derailed && !read.crashed);
                    assert_eq!(read.at_station, Some(station));
                    // A save from before stress derailments has no key: it crashed.
                    let Some(Tag::List(list)) = data.get_mut(&"trains".into()) else {
                        panic!("no trains");
                    };
                    let Tag::Compound(c) = &mut list[0] else {
                        panic!("not a train");
                    };
                    c.remove(&"crashed".into());
                    assert!(trains_from_nbt(&*lv.host, 0, &data)[0].0.train.crashed);
                });
            },
        );
    }

    #[test]
    fn a_train_that_does_not_read_takes_no_riders_or_cargo_from_the_next() {
        isolated_assembly(
            "glue::trains::saved::tests::a_train_that_does_not_read_takes_no_riders_or_cargo_from_the_next",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let lv = s.level();
                    let all = [train([0, 0], None), train([0, 0], None)];
                    let list = trains_to_nbt(
                        &*lv.host,
                        &all,
                        &mut |_| vec![(0, [1, 2, 3], 7, None)],
                        &|_| Some(Tag::Int(42)),
                    );
                    let Tag::List(mut list) = list else {
                        panic!("not a list");
                    };
                    // The first does not read (no points).
                    let Tag::Compound(first) = &mut list[0] else {
                        panic!("not a train");
                    };
                    assert!(first.remove(&"points".into()).is_some());
                    let Tag::Compound(second) = &mut list[1] else {
                        panic!("not a train");
                    };
                    second.insert("riders".into(), Tag::IntArray(vec![0, 4, 5, 6, 0, 0, 0, 9]));
                    second.insert("cargo".into(), Tag::Int(99));
                    let data = Compound::from([("trains".into(), Tag::List(list))]);
                    let read = trains_from_nbt(&*lv.host, 0, &data);
                    assert_eq!(read.len(), 1);
                    assert_eq!(read[0].1, vec![(0, [4, 5, 6], 9, None)]);
                    assert_eq!(read[0].2, Some(Tag::Int(99)));
                });
            },
        );
    }

    #[test]
    fn a_mob_s_data_is_saved_with_its_seat_and_read_back() {
        isolated_assembly(
            "glue::trains::saved::tests::a_mob_s_data_is_saved_with_its_seat_and_read_back",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let lv = s.level();
                    let mob = Compound::from([
                        ("id".into(), Tag::String("minecraft:villager".into())),
                        ("Health".into(), Tag::Int(7)),
                    ]);
                    let riders = vec![
                        (0, [1, 2, 3], 7, None),
                        (1, [0, 1, 0], 8, Some(mob.clone())),
                    ];
                    let list = trains_to_nbt(
                        &*lv.host,
                        &[train([0, 0], None)],
                        &mut |_| riders.clone(),
                        &|_| None,
                    );
                    let data = Compound::from([("trains".into(), list)]);
                    // `Carriage.read`'s `Passengers`: the player by UUID, the mob with its data.
                    let read = trains_from_nbt(&*lv.host, 0, &data);
                    assert_eq!(read[0].1, riders);
                });
            },
        );
    }

    #[test]
    fn points_and_stations_in_other_levels_are_named_and_read_back() {
        isolated_assembly(
            "glue::trains::saved::tests::points_and_stations_in_other_levels_are_named_and_read_back",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let lv = s.level();
                    let station = Place {
                        dim: 1,
                        pos: [3, 64, 1],
                    };
                    let data = saved(&train([0, 1], Some(station)), &*lv.host);
                    let Some(Tag::List(list)) = data.get(&"trains".into()) else {
                        panic!("no trains");
                    };
                    let Tag::Compound(c) = &list[0] else {
                        panic!("not a train");
                    };
                    let Some(Tag::List(names)) = c.get(&"dimensions".into()) else {
                        panic!("no dimensions");
                    };
                    assert_eq!(names.len(), 2);
                    let read = trains_from_nbt(&*lv.host, 0, &data);
                    assert_eq!(read.len(), 1);
                    let dims: Vec<usize> =
                        read[0].0.train.placed.iter().map(|p| p.from.dim).collect();
                    assert_eq!(dims, [0, 1]);
                    assert_eq!(read[0].0.train.at_station, Some(station));
                });
            },
        );
    }

    #[test]
    fn a_waiting_train_keeps_its_condition_progress_and_a_finished_one_stays_completed() {
        isolated_assembly(
            "glue::trains::saved::tests::a_waiting_train_keeps_its_condition_progress_and_a_finished_one_stays_completed",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let lv = s.level();
                    let wait = |value| Condition::Delay {
                        value,
                        unit: TimeUnit::Seconds,
                    };
                    let schedule = Schedule {
                        entries: vec![Entry::station(
                            "Beta",
                            vec![vec![wait(30)], vec![wait(5), wait(5)]],
                        )],
                        cyclic: false,
                        saved_progress: 0,
                    };
                    let mut t = train([0, 0], None);
                    t.schedule = Some(schedule.clone());
                    t.runtime.state = create_engine::schedule::State::PostTransit;
                    t.runtime.progress = vec![(0, 240), (1, 37)];
                    t.runtime.predictions = vec![69];
                    let mut data = saved(&t, &*lv.host);
                    let read = &trains_from_nbt(&*lv.host, 0, &data)[0].0.runtime;
                    assert_eq!(read.progress, [(0, 240), (1, 37)]);
                    assert!(!read.completed);
                    // A save from before has neither: the wait starts again.
                    let Some(Tag::List(list)) = data.get_mut(&"trains".into()) else {
                        panic!("no trains");
                    };
                    let Tag::Compound(c) = &mut list[0] else {
                        panic!("not a train");
                    };
                    c.remove(&"conditions".into());
                    c.insert("runtime".into(), Tag::IntArray(vec![0, 0, 2, 0]));
                    let read = &trains_from_nbt(&*lv.host, 0, &data)[0].0.runtime;
                    assert_eq!(read.progress, [(0, 0), (0, 0)]);
                    assert!(!read.completed);
                    // Finished: paused and completed, so a conductor can't start it again.
                    let mut done = train([0, 0], None);
                    done.schedule = Some(schedule);
                    done.runtime.paused = true;
                    done.runtime.completed = true;
                    let read = &trains_from_nbt(&*lv.host, 0, &saved(&done, &*lv.host))[0]
                        .0
                        .runtime;
                    assert!(read.paused && read.completed);
                    assert!(read.progress.is_empty());
                });
            },
        );
    }

    #[test]
    fn schedules_keep_their_entries_and_conditions() {
        let s = Schedule {
            entries: vec![
                Entry::station(
                    "Mine*",
                    vec![
                        vec![Condition::Delay {
                            value: 5,
                            unit: TimeUnit::Seconds,
                        }],
                        vec![
                            Condition::Idle {
                                value: 2,
                                unit: TimeUnit::Minutes,
                            },
                            Condition::TimeOfDay {
                                hour: 13,
                                minute: 30,
                                rotation: 2,
                            },
                            Condition::PlayerCount {
                                count: 3,
                                exact: true,
                            },
                            Condition::Powered,
                        ],
                    ],
                ),
                Entry {
                    instruction: Instruction::Throttle(40),
                    conditions: Vec::new(),
                },
                Entry {
                    instruction: Instruction::Rename("Express".into()),
                    conditions: Vec::new(),
                },
            ],
            cyclic: true,
            saved_progress: 1,
        };
        assert_eq!(schedule_from_nbt(&schedule_to_nbt(&s)), s);
    }

    #[test]
    fn a_trains_conductors_survive_a_save_and_an_older_save_has_none() {
        isolated_assembly(
            "glue::trains::saved::tests::a_trains_conductors_survive_a_save_and_an_older_save_has_none",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let lv = s.level();
                    let mut data = saved(&train([0, 0], None), &*lv.host);
                    let read = trains_from_nbt(&*lv.host, 0, &data);
                    assert_eq!(read[0].0.conductors, [[true, false]]);
                    let Some(Tag::List(list)) = data.get_mut(&"trains".into()) else {
                        panic!("no trains");
                    };
                    let Tag::Compound(c) = &mut list[0] else {
                        panic!("not a train");
                    };
                    c.remove(&"conductors".into());
                    let read = trains_from_nbt(&*lv.host, 0, &data);
                    assert_eq!(read[0].0.conductors, [[false, false]]);
                });
            },
        );
    }

    #[test]
    fn curves_keep_their_ends_and_numbers() {
        let s = Saved {
            from: [0, 64, 0],
            to: [8, 64, 8],
            starts: [[0.5, 64.0, 1.0], [8.0, 64.0, 8.5]],
            axes: [[0.0, 0.0, 1.0], [-1.0, 0.0, 0.0]],
            normals: [[0.0, 1.0, 0.0], [0.0, 1.0, 0.0]],
            girder: true,
            material: "mymod:oak".to_owned(),
        };
        let back = curves_of(Some(&curves_to_nbt(std::slice::from_ref(&s))));
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].numbers(), s.numbers());
        assert!(back[0].girder);
        assert_eq!(back[0].material, "mymod:oak");
    }

    #[test]
    fn legacy_untyped_curves_read_as_stock_and_unknown_materials_stay() {
        let s = Saved {
            from: [0, 64, 0],
            to: [8, 64, 8],
            starts: [[0.5, 64.0, 1.0], [8.0, 64.0, 8.5]],
            axes: [[0.0, 0.0, 1.0], [-1.0, 0.0, 0.0]],
            normals: [[0.0, 1.0, 0.0]; 2],
            girder: false,
            material: "mymod:missing".to_owned(),
        };
        let written = curves_to_nbt(&[s]);
        let Tag::List(list) = &written else {
            panic!("list")
        };
        let Tag::Compound(tag) = &list[0] else {
            panic!("compound")
        };
        assert_eq!(
            tag.get(&"Material".into()),
            Some(&Tag::String("mymod:missing".into()))
        );
        assert_eq!(curves_of(Some(&written))[0].material, "mymod:missing");
        let mut legacy = tag.clone();
        legacy.remove(&"Material".into());
        let legacy = Tag::List(vec![Tag::Compound(legacy)]);
        assert_eq!(
            curves_of(Some(&legacy))[0].material,
            create_engine::track::STOCK_MATERIAL
        );
        let mut blank = tag.clone();
        blank.insert("Material".into(), Tag::String("".into()));
        assert_eq!(
            curves_of(Some(&Tag::List(vec![Tag::Compound(blank)])))[0].material,
            create_engine::track::STOCK_MATERIAL
        );
        // What is no id, or too long to keep, reads (and is saved again) as Create's track; a
        // well-formed id no material has stays.
        let long = format!("mymod:{}", "a".repeat(create_engine::track::MATERIAL_MAX));
        let read = |material: &str| {
            let mut file = tag.clone();
            file.insert("Material".into(), Tag::String(material.into()));
            curves_of(Some(&Tag::List(vec![Tag::Compound(file)])))
        };
        for bad in [
            "copper",
            "MyMod:Copper",
            "mymod:copper track",
            "mymod:a:b",
            &long,
        ] {
            let curves = read(bad);
            let stock = create_engine::track::STOCK_MATERIAL;
            assert_eq!(curves[0].material, stock, "{bad:?}");
            let Tag::List(again) = curves_to_nbt(&curves) else {
                panic!("list")
            };
            let Tag::Compound(again) = &again[0] else {
                panic!("compound")
            };
            let saved = Tag::String(stock.into());
            assert_eq!(again.get(&"Material".into()), Some(&saved), "{bad:?}");
        }
        assert_eq!(read("mymod:removed")[0].material, "mymod:removed");
    }

    #[test]
    fn the_portal_a_carriage_crosses_by_reads_back() {
        isolated_assembly(
            "glue::trains::saved::tests::the_portal_a_carriage_crosses_by_reads_back",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let lv = s.level();
                    let mut t = train([0, 1], None);
                    let nodes = [(0, [41.0, 64.0, 0.5]), (1, [99.0, 64.0, 0.5])];
                    t.train.presence = vec![
                        nodes
                            .map(|(dim, at)| Dimensional::across(dim, Some(NodeAt { dim, at })))
                            .to_vec(),
                    ];
                    let read = trains_from_nbt(&*lv.host, 0, &saved(&t, &*lv.host));
                    assert_eq!(read[0].0.train.presence, t.train.presence);
                    let whole = train([0, 0], None);
                    let read = trains_from_nbt(&*lv.host, 0, &saved(&whole, &*lv.host));
                    assert!(read[0].0.train.presence.iter().all(Vec::is_empty));
                });
            },
        );
    }

    #[test]
    fn addon_and_unknown_schedule_parts_round_trip_without_altering_builtins() {
        use super::{compound_from_bytes, compound_to_bytes, stations_of, stations_to_nbt};
        use create_engine::schedule::{Part, RawKind};

        let mut custom_data = Compound::new();
        custom_data.insert("section".into(), Tag::String("express".into()));
        custom_data.insert("priority".into(), Tag::Int(7));
        let mut extra_sibling = Compound::new();
        extra_sibling.insert("VendorFlag".into(), Tag::Byte(1));
        let mut inst_compound = extra_sibling.clone();
        inst_compound.insert(
            "Id".into(),
            Tag::String("railways:waypoint_destination".into()),
        );
        inst_compound.insert("Version".into(), Tag::Int(3));
        inst_compound.insert("Data".into(), Tag::Compound(custom_data.clone()));
        let addon_inst = Part {
            id: "railways:waypoint_destination".into(),
            data: compound_to_bytes(&custom_data),
            raw: Tag::Compound(inst_compound).to_network_bytes().unwrap(),
            raw_kind: RawKind::Part,
        };
        let addon_cond = Part::new(
            "railways:loaded",
            compound_to_bytes(&Compound::from([("radius".into(), Tag::Int(2))])),
        );
        let namespaced_dest = Part::new(
            "myaddon:destination",
            compound_to_bytes(&Compound::from([("Text".into(), Tag::String("X".into()))])),
        );
        let mut future_compound = Compound::new();
        future_compound.insert("Id".into(), Tag::String("create:destination".into()));
        future_compound.insert("Version".into(), Tag::Int(2));
        future_compound.insert(
            "Data".into(),
            Tag::Compound(Compound::from([("Text".into(), Tag::String("Y".into()))])),
        );
        let future_create = Part {
            id: "create:destination".into(),
            data: compound_to_bytes(&Compound::from([("Text".into(), Tag::String("Y".into()))])),
            raw: Tag::Compound(future_compound).to_network_bytes().unwrap(),
            raw_kind: RawKind::Part,
        };

        let s = Schedule {
            entries: vec![
                Entry::station(
                    "Alpha",
                    vec![
                        vec![Condition::Delay {
                            value: 5,
                            unit: TimeUnit::Seconds,
                        }],
                        vec![Condition::Addon(addon_cond.clone())],
                    ],
                ),
                Entry {
                    instruction: Instruction::Addon(addon_inst.clone()),
                    conditions: vec![vec![Condition::Powered, Condition::Addon(addon_cond)]],
                },
                Entry {
                    instruction: Instruction::Addon(namespaced_dest),
                    conditions: Vec::new(),
                },
                Entry {
                    instruction: Instruction::Addon(future_create),
                    conditions: Vec::new(),
                },
            ],
            cyclic: true,
            saved_progress: 1,
        };

        let nbt = schedule_to_nbt(&s);
        // Built-in part bytes must have Id "create:destination" and NO Version sibling.
        let Tag::List(entries) = nbt.get(&"Entries".into()).unwrap() else {
            panic!("missing Entries");
        };
        let Tag::Compound(e0) = &entries[0] else {
            panic!("entry 0 not compound");
        };
        let Tag::Compound(i0) = e0.get(&"Instruction".into()).unwrap() else {
            panic!("instruction 0 not compound");
        };
        assert_eq!(
            i0.get(&"Id".into()),
            Some(&Tag::String("create:destination".into()))
        );
        assert_eq!(i0.get(&"Version".into()), None);

        // A part built in code writes Id and Data, with no Version sibling.
        let Tag::List(c0) = e0.get(&"Conditions".into()).unwrap() else {
            panic!("conditions 0 not list");
        };
        let Tag::List(g1) = &c0[1] else {
            panic!("condition column 1 not list");
        };
        let Tag::Compound(cond) = &g1[0] else {
            panic!("addon condition not compound");
        };
        assert_eq!(cond.get(&"Version".into()), None);

        // Addon part writes its original compound verbatim (Version and extra siblings kept).
        let Tag::Compound(e1) = &entries[1] else {
            panic!("entry 1 not compound");
        };
        let Tag::Compound(i1) = e1.get(&"Instruction".into()).unwrap() else {
            panic!("instruction 1 not compound");
        };
        assert_eq!(
            i1.get(&"Id".into()),
            Some(&Tag::String("railways:waypoint_destination".into()))
        );
        assert_eq!(i1.get(&"Version".into()), Some(&Tag::Int(3)));
        assert_eq!(i1.get(&"VendorFlag".into()), Some(&Tag::Byte(1)));
        assert_eq!(i1.get(&"Data".into()), Some(&Tag::Compound(custom_data)));

        // Direct NBT round-trip preserves everything, including column layout and extra fields.
        let back = schedule_from_nbt(&nbt);
        assert_eq!(back, s);
        if let Instruction::Addon(p) = &back.entries[1].instruction {
            assert_eq!(
                compound_from_bytes(&p.data).get(&"priority".into()),
                Some(&Tag::Int(7))
            );
        } else {
            panic!("expected Addon instruction");
        }

        // Station auto-schedule round-trip preserves unknown parts identically.
        let station = create_engine::trains::SavedStation {
            pos: [1, 64, 2],
            name: "Hub".into(),
            assembling: None,
            prev_train: None,
            auto_schedule: Some(s.clone()),
        };
        let back_stations = stations_of(Some(&stations_to_nbt(&[station])));
        assert_eq!(back_stations.len(), 1);
        assert_eq!(back_stations[0].auto_schedule, Some(s));
    }

    #[test]
    fn marker_entries_without_a_conditions_list_run_and_round_trip() {
        let rename = Compound::from([(
            "Instruction".into(),
            Tag::Compound(Compound::from([
                ("Id".into(), Tag::String("create:rename".into())),
                (
                    "Data".into(),
                    Tag::Compound(Compound::from([(
                        "Text".into(),
                        Tag::String("Express".into()),
                    )])),
                ),
            ])),
        )]);
        let throttle = Compound::from([(
            "Instruction".into(),
            Tag::Compound(Compound::from([
                ("Id".into(), Tag::String("create:throttle".into())),
                (
                    "Data".into(),
                    Tag::Compound(Compound::from([("Value".into(), Tag::Int(50))])),
                ),
            ])),
        )]);
        let raw = Compound::from([
            (
                "Entries".into(),
                Tag::List(vec![Tag::Compound(rename), Tag::Compound(throttle)]),
            ),
            ("Cyclic".into(), Tag::Byte(1)),
            ("Progress".into(), Tag::Int(0)),
        ]);
        let loaded = schedule_from_nbt(&raw);
        assert_eq!(loaded.entries.len(), 2);
        assert_eq!(
            loaded.entries[0].instruction,
            Instruction::Rename("Express".into())
        );
        assert_eq!(loaded.entries[1].instruction, Instruction::Throttle(50));
        assert!(loaded.entries[0].conditions.is_empty());
        assert!(loaded.entries[1].conditions.is_empty());
        assert!(loaded.entries[0].runnable());
        assert!(loaded.entries[1].runnable());
        assert!(!loaded.entries[0].shows_conditions(create_engine::schedule::Known::NONE));
        assert!(!loaded.entries[1].shows_conditions(create_engine::schedule::Known::NONE));

        let saved = schedule_to_nbt(&loaded);
        let Tag::List(entries) = saved.get(&"Entries".into()).unwrap() else {
            panic!("missing Entries");
        };
        for entry in entries {
            let Tag::Compound(entry) = entry else {
                panic!("entry not compound");
            };
            assert_eq!(entry.get(&"Conditions".into()), None);
        }
        assert_eq!(schedule_from_nbt(&saved), loaded);
    }

    #[test]
    fn malformed_and_versioned_parts_round_trip_verbatim_without_versions() {
        use create_engine::schedule::RawKind;

        let part_compound = |id: Tag, version: Option<Tag>, data: Tag| {
            let mut c = Compound::new();
            c.insert("Id".into(), id);
            if let Some(v) = version {
                c.insert("Version".into(), v);
            }
            c.insert("Data".into(), data);
            c.insert("VendorFlag".into(), Tag::Byte(1));
            Tag::Compound(c)
        };
        let dest_data = Tag::Compound(Compound::from([("Text".into(), Tag::String("X".into()))]));
        let future_int = part_compound(
            Tag::String("create:destination".into()),
            Some(Tag::Int(70_000)),
            dest_data.clone(),
        );
        let future_string = part_compound(
            Tag::String("create:destination".into()),
            Some(Tag::String("2.0".into())),
            dest_data.clone(),
        );
        let bad_id_and_data =
            part_compound(Tag::Int(7), None, Tag::String("not a compound".into()));
        let no_version_addon = part_compound(
            Tag::String("railways:loaded".into()),
            None,
            Tag::Compound(Compound::from([("radius".into(), Tag::Int(2))])),
        );
        let column_not_list = Tag::Int(5);
        let column_with_non_compound = Tag::List(vec![Tag::String("raw".into())]);
        let entry_not_compound = Tag::Int(9);

        let mut entries = Vec::new();
        for inst in [future_int, future_string, bad_id_and_data, no_version_addon] {
            let mut e = Compound::new();
            e.insert("Instruction".into(), inst);
            e.insert("Conditions".into(), Tag::List(Vec::new()));
            entries.push(Tag::Compound(e));
        }
        let mut e = Compound::new();
        e.insert(
            "Instruction".into(),
            part_compound(Tag::String("create:destination".into()), None, dest_data),
        );
        e.insert(
            "Conditions".into(),
            Tag::List(vec![
                column_not_list.clone(),
                column_with_non_compound.clone(),
            ]),
        );
        entries.push(Tag::Compound(e));
        entries.push(entry_not_compound.clone());
        let mut raw = Compound::new();
        raw.insert("Entries".into(), Tag::List(entries.clone()));
        raw.insert("Cyclic".into(), Tag::Byte(1));
        raw.insert("Progress".into(), Tag::Int(0));

        let loaded = schedule_from_nbt(&raw);
        assert!(matches!(
            loaded.entries[0].instruction,
            Instruction::Addon(_)
        ));
        assert!(matches!(
            loaded.entries[1].instruction,
            Instruction::Addon(_)
        ));
        assert!(matches!(
            loaded.entries[2].instruction,
            Instruction::Addon(_)
        ));
        assert!(matches!(
            loaded.entries[3].instruction,
            Instruction::Addon(_)
        ));
        assert_eq!(
            loaded.entries[4].conditions[0][0].addon().unwrap().raw_kind,
            RawKind::Column
        );
        assert_eq!(
            loaded.entries[4].conditions[1][0].addon().unwrap().raw_kind,
            RawKind::Part
        );
        assert_eq!(loaded.entries[5].conditions.len(), 0);
        if let Instruction::Addon(p) = &loaded.entries[5].instruction {
            assert_eq!(p.raw_kind, RawKind::Entry);
        } else {
            panic!("expected raw entry");
        }

        let saved = schedule_to_nbt(&loaded);
        let Tag::List(saved_entries) = saved.get(&"Entries".into()).unwrap() else {
            panic!("missing Entries");
        };
        assert_eq!(saved_entries.len(), entries.len());
        // Every raw part, malformed column and malformed entry is written back exactly, and no
        // synthetic Version appears on the unversioned addon.
        assert_eq!(saved_entries[0], entries[0]);
        assert_eq!(saved_entries[1], entries[1]);
        assert_eq!(saved_entries[2], entries[2]);
        assert_eq!(saved_entries[3], entries[3]);
        let Tag::Compound(e4) = &saved_entries[4] else {
            panic!("entry 4 not compound");
        };
        assert_eq!(
            e4.get(&"Conditions".into()),
            Some(&Tag::List(vec![
                column_not_list.clone(),
                column_with_non_compound.clone()
            ]))
        );
        assert_eq!(saved_entries[5], entry_not_compound);
        let Tag::Compound(e3) = &saved_entries[3] else {
            panic!("entry 3 not compound");
        };
        let Tag::Compound(i3) = e3.get(&"Instruction".into()).unwrap() else {
            panic!("instruction 3 not compound");
        };
        assert_eq!(i3.get(&"Version".into()), None);

        // A future create:destination stays unknown on reload instead of becoming a built-in.
        let reloaded = schedule_from_nbt(&saved);
        assert!(matches!(
            reloaded.entries[0].instruction,
            Instruction::Addon(_)
        ));
        assert!(matches!(
            reloaded.entries[1].instruction,
            Instruction::Addon(_)
        ));
    }

    #[test]
    fn remove_reinstall_keeps_unknown_schedule_paused_and_preserves_progress_and_key() {
        use create_engine::schedule::{Inputs, Part, Probes, State};

        isolated_assembly(
            "glue::trains::saved::tests::remove_reinstall_keeps_unknown_schedule_paused_and_preserves_progress_and_key",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let lv = s.level();
                    let mut t = train([0, 0], None);
                    t.key = 0x0123_4567_89ab_cdef_fedc_ba98_7654_3210;
                    t.schedule = Some(Schedule {
                        entries: vec![Entry::station(
                            "Alpha",
                            vec![
                                vec![Condition::Delay {
                                    value: 10,
                                    unit: TimeUnit::Seconds,
                                }],
                                vec![Condition::Addon(Part::new("railways:loaded", Vec::new()))],
                            ],
                        )],
                        cyclic: true,
                        saved_progress: 0,
                    });
                    t.runtime.current = 0;
                    t.runtime.state = State::PostTransit;
                    t.runtime.paused = false;
                    t.runtime.progress = vec![(0, 77), (0, 15)];

                    // Save & reload with addon missing.
                    let data = saved(&t, &*lv.host);
                    let mut loaded = trains_from_nbt(&*lv.host, 0, &data).pop().unwrap().0;
                    assert_eq!(loaded.key, t.key);
                    assert_eq!(loaded.schedule, t.schedule);
                    assert_eq!(loaded.runtime.progress, vec![(0, 77), (0, 15)]);
                    assert!(!loaded.runtime.paused);

                    // Ticking pauses before executing/evaluating and preserves progress.
                    let sc = loaded.schedule.clone().unwrap();
                    loaded.runtime.tick(
                        &sc,
                        false,
                        Inputs {
                            conductor: true,
                            ..Inputs::default()
                        },
                        &Probes::default(),
                    );
                    assert!(loaded.runtime.paused);
                    assert_eq!(loaded.runtime.progress, vec![(0, 77), (0, 15)]);

                    // Save & reload again (simulating reinstall/reconnect): remains paused (no
                    // silent auto-resume) and keeps progress + opaque addon part intact.
                    let data2 = saved(&loaded, &*lv.host);
                    let loaded2 = trains_from_nbt(&*lv.host, 0, &data2).pop().unwrap().0;
                    assert!(loaded2.runtime.paused);
                    assert_eq!(loaded2.key, t.key);
                    assert_eq!(loaded2.schedule, t.schedule);
                    assert_eq!(loaded2.runtime.progress, vec![(0, 77), (0, 15)]);
                });
            },
        );
    }
}
