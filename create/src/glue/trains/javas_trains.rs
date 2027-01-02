//! The trains of a world Create for Java made. They are only in its own file (`create_tracks.dat`),
//! which is never written: each waits there until the columns it stands in are here, and comes once,
//! with all it had.
//!
//! In a world that opens here for the first time nothing was touched since Java's Create saved it, so
//! a train comes as it was: driving, in the middle of a wait, or, where its track is gone, off the
//! track where it stood. A world that was played here before, by a version that left its trains out,
//! may have anything in their place: there a train comes only onto its own track, with no block and no
//! train in its way, standing, its schedule paused until somebody tells its conductor to go on.
//!
//! Which trains came is kept twice. The railway's file has it together with the trains, so neither is
//! on disk without the other; an older version drops what it doesn't know of that file, so
//! [`FILE`] has it too.

use super::super::server::ServerLevel;
use super::super::world::{level_id, level_index, with_world};
use super::super::world_data;
use super::bogeys::{self, Placed as PlacedBogey};
use super::{cargo, left_over, railway, railway_data, saved};
use crate::api::trains::bogeys::BOGEY_DATA_KEY;
use crate::glue::contraptions::{self, CarriageOfJava, Missing, carriage_from_java, say_missing};
use crate::glue::schematics;
use crate::platform::serde_json::{self, Value};
use crate::platform::{Compound, Host, ItemStack, NbtDataType, ServerHost, Tag};
use create_engine::java_railway::{Railway, tree};
use create_engine::java_train::{self, CONTENTS, Train as JavasTrain, fits};
use create_engine::network::{NodeKey, Place, key_position};
use create_engine::schedule::Schedule;
use create_engine::schematic::Nbt;
use create_engine::train_controls::Frame;
use create_engine::trains::{
    AddonBogey, Announce, Bogey, BogeySize, CarriageShape, Fuel, Nav, Placed, Status, Train,
    TrainOnTrack, block_coord,
};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::time::{Duration, Instant};

/// What this world knows of Java's trains, which older versions leave alone.
const FILE: &str = "java_trains.nbt";
/// The trains that came.
const CAME: &str = "Came";
/// The world was played here before its trains could come.
const PLAYED: &str = "Played";
/// The trains whose place was here in part for a while before they came.
const LOOKED: &str = "Looked";

/// Ticks between two looks at the columns trains wait for.
const LOOK: i64 = 20;
/// Ticks a train's columns are here before its track, or its station, is taken to be gone: what a
/// track's block entity has of its curves comes a little after the column.
const GRACE: i64 = 60;
/// Ticks a part of a train's place may be here before something may have been built there.
const LONG: i64 = 200;
/// Ticks until a train that couldn't come is tried again.
const AGAIN: i64 = 100;
/// How long a tick looks at trains, in all levels together, at one at least.
const TURN: Duration = Duration::from_millis(10);
/// The most memory a train takes while it is read.
const ROOM: usize = 1 << 28;
/// How far a node of a wheel's track may be for its column to be waited for: farther than a curve.
const NODE: f64 = 64.0;
/// The distance to another train's wheels that is in its way, and to those of one under way.
const THROUGH: f64 = 0.75;
const MEETING: f64 = 32.0;
/// The most lines in the log on trains that wait.
const MOST_SAID: usize = 50;

struct Waiting {
    id: u128,
    name: String,
    /// The train as the file has it.
    raw: Box<[u8]>,
    wheels: Vec<Placed>,
    crashed: bool,
    station: Option<Place>,
    /// A block of each column it waits for.
    columns: Vec<Place>,
    /// Since when a part of them, and all of them, are here.
    part: Option<i64>,
    whole: Option<i64>,
    /// It was refused, and is looked at again then.
    again: i64,
    said: String,
}

#[derive(Default)]
struct Javas {
    waiting: HashMap<u128, Waiting>,
    /// Those to look at now, in the file's order.
    queue: VecDeque<u128>,
    /// The track changed since all of `queue` were looked at.
    urgent: bool,
    order: Vec<u128>,
    /// Each station of the file, by what trains know it by.
    stations: HashMap<u128, Place>,
    levels: Vec<Option<usize>>,
    /// The game that wrote it is from before components.
    old: bool,
    played: bool,
    looked: BTreeSet<u128>,
    /// The graph as of the last look.
    builds: u64,
    /// The tick that last looked at trains, and how long it has.
    turn: Option<(i64, Duration)>,
    said: usize,
}

thread_local! {
    static JAVAS: RefCell<Javas> = RefCell::default();
    #[cfg(test)]
    static ONE_A_TICK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a tick that looked at trains for `spent` before, and again since `start`, is through
/// with its [`TURN`].
fn turn_over(spent: Duration, start: Instant) -> bool {
    #[cfg(test)]
    if ONE_A_TICK.get() {
        return true;
    }
    spent + start.elapsed() >= TURN
}

/// The world closed.
pub(super) fn forget() {
    JAVAS.take();
}

impl Javas {
    fn level(&self, n: i32) -> Option<usize> {
        // `DimensionPalette.decode`.
        let n = usize::try_from(n).unwrap_or(usize::MAX);
        match self.levels.get(n) {
            Some(level) => *level,
            None => level_index("minecraft:overworld"),
        }
    }
}

/// Whether trains of Java's file may still be to come, once the world's railway was read; `had` is
/// whether there was one. A world whose file tells of its trains is marked at once.
pub(super) fn opened(host: &dyn ServerHost, had: bool) -> bool {
    if !world_data::has_javas_railway(host) {
        return false;
    }
    let own = match world_data::read_file(host, FILE) {
        Some(Ok(own)) => own,
        Some(Err(e)) if damaged(&e) && marked() => {
            log::error!(
                "create: {FILE} can't be read, so trains of Create for Java come by what the \
                 railway's file knows, onto their own track alone: {e}"
            );
            world_data::set_aside(host, FILE);
            Some(Compound::from([(PLAYED.into(), Tag::Byte(1))]))
        }
        Some(Err(e)) => {
            log::error!(
                "create: {FILE} can't be read, so no more trains of Create for Java come: {e}"
            );
            return false;
        }
        None => return false,
    };
    let known = own
        .as_ref()
        .is_some_and(|own| own.contains_key(&CAME.into()));
    let own = own.unwrap_or_default();
    let keys = |key: &str| {
        let keys = own.get(&key.into());
        keys.map(saved::keys_from_nbt).unwrap_or_default()
    };
    let (marked, behind) = with_world(|w| {
        let marked = w.railway.javas_trains.is_some();
        let live: Vec<u128> = w.railway.trains.iter().map(|t| t.key).collect();
        let came = w.railway.javas_trains.get_or_insert_default();
        let known = keys(CAME);
        came.extend(&known);
        came.extend(live);
        (marked, came.len() > known.len())
    })
    .unwrap_or_default();
    // An older version's railway has no mark.
    let played = own.contains_key(&PLAYED.into()) || had && !marked;
    let new = !known || played && !own.contains_key(&PLAYED.into());
    JAVAS.set(Javas {
        played,
        looked: keys(LOOKED),
        ..Javas::default()
    });
    if new && !write(host) {
        log::error!("create: no trains of Create for Java come while {FILE} can't be written");
        return false;
    }
    // The game was killed before the railway's mark was here too.
    if !new && behind && !write(host) {
        log::error!("create: {FILE} can't be written");
    }
    true
}

/// Whether what the file holds is gone for good.
fn damaged(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::{InvalidData, UnexpectedEof};
    matches!(e.kind(), InvalidData | UnexpectedEof)
}

/// Whether the railway's file tells which trains came. It is written first, so it knows of each.
fn marked() -> bool {
    with_world(|w| w.railway.javas_trains.is_some()) == Some(true)
}

/// The file can't be read now. Who can read it later finds a world that was played.
pub(super) fn unread(host: &dyn ServerHost) {
    let new = JAVAS.with_borrow_mut(|j| !std::mem::replace(&mut j.played, true));
    if new && !write(host) {
        log::error!("create: {FILE} can't be written");
    }
}

fn write(host: &dyn ServerHost) -> bool {
    let came = with_world(|w| w.railway.javas_trains.as_ref().map(saved::keys_to_nbt)).flatten();
    JAVAS.with_borrow(|j| {
        let mut data = Compound::new();
        data.extend(came.map(|came| (CAME.into(), came)));
        if j.played {
            data.insert(PLAYED.into(), Tag::Byte(1));
        }
        if !j.looked.is_empty() {
            data.insert(LOOKED.into(), saved::keys_to_nbt(&j.looked));
        }
        world_data::write_file(host, FILE, data)
    })
}

/// Takes up the trains of Java's `railway`, read from `raw`, that haven't come. How many wait.
pub(super) fn await_trains(raw: &[u8], railway: &Railway) -> usize {
    let came = with_world(|w| w.railway.javas_trains.clone()).flatten();
    let came = came.unwrap_or_default();
    JAVAS.with_borrow_mut(|j| {
        j.old = railway
            .version
            .is_some_and(|v| v < schematics::java_version(false));
        let levels = 0..railway.levels.len() as i32;
        j.levels = levels
            .map(|n| railway.level_at(n).and_then(level_index))
            .collect();
        let station = |s: &create_engine::java_railway::Station| {
            let dim = level_index(railway.level(s)?)?;
            Some((s.id?, Place { dim, pos: s.pos }))
        };
        j.stations = railway.stations.iter().filter_map(station).collect();
        let mut damaged = Vec::new();
        for (n, train) in railway.trains.iter().enumerate() {
            let raw = &raw[train.clone()];
            let read = tree(raw, &CONTENTS, ROOM).and_then(|tag| JavasTrain::read(&tag));
            let read = match read {
                Ok(read) => read,
                Err(why) => {
                    damaged.push(format!("the {n}. ({why})"));
                    continue;
                }
            };
            if came.contains(&read.id) || j.waiting.contains_key(&read.id) {
                continue;
            }
            let name = name_of(&read.name);
            let Some(waiting) = waiting(j, &read, name.clone(), raw) else {
                damaged.push(format!("{name:?} (nothing tells where it stands)"));
                continue;
            };
            j.order.push(read.id);
            j.waiting.insert(read.id, waiting);
        }
        if !damaged.is_empty() {
            let more = damaged.len().saturating_sub(10);
            damaged.truncate(10);
            log::warn!(
                "create: trains of Create for Java that can't be read stay in its file: {}{}",
                damaged.join(", "),
                and_more(more),
            );
        }
        if railway.more_trains > 0 {
            log::warn!(
                "create: {} more trains of Create for Java stay in its file: it has too many",
                railway.more_trains
            );
        }
        j.queue = j.order.iter().copied().collect();
        j.waiting.len()
    })
}

fn and_more(n: usize) -> String {
    match n {
        0 => String::new(),
        n => format!(" and {n} more"),
    }
}

fn waiting(j: &Javas, train: &JavasTrain, name: String, raw: &[u8]) -> Option<Waiting> {
    let bogeys = train.carriages.iter().flat_map(|c| &c.bogeys);
    let halves: Vec<f64> = bogeys.map(|b| bogeys::half_spacing(&b.kind)).collect();
    // A level this game doesn't have may be a datapack's that comes back.
    let wheels = train.placed(&halves, |n| j.level(n).or(Some(usize::MAX)))?;
    let station = train.station.and_then(|id| j.stations.get(&id)).copied();
    let mut columns: Vec<Place> = Vec::new();
    let mut wait_for = |dim: usize, at: [f64; 3]| {
        let pos = at.map(|v| v.floor() as i32);
        let same = |p: &Place| {
            p.dim == dim && [p.pos[0] >> 4, p.pos[2] >> 4] == [pos[0] >> 4, pos[2] >> 4]
        };
        if !columns.iter().any(same) {
            columns.push(Place { dim, pos });
        }
    };
    for w in &wheels {
        wait_for(w.from.dim, w.at);
        for node in [w.from, w.to].iter().filter(|_| !train.crashed) {
            let at = key_position(node.key);
            if node.dim != w.from.dim || (0..3).all(|i| (at[i] - w.at[i]).abs() <= NODE) {
                wait_for(node.dim, at);
            }
        }
    }
    if let Some(s) = station {
        wait_for(s.dim, s.pos.map(f64::from));
    }
    Some(Waiting {
        id: train.id,
        name,
        raw: raw.into(),
        wheels,
        crashed: train.crashed,
        station,
        columns,
        part: None,
        whole: None,
        again: i64::MIN,
        said: String::new(),
    })
}

/// A component's text, as `Train.name` is saved; empty for a train that was never named.
fn name_of(json: &str) -> String {
    fn plain(v: &Value, deep: usize, out: &mut String) {
        match v {
            Value::String(s) => out.push_str(s),
            Value::Array(all) if deep < 16 => all.iter().for_each(|v| plain(v, deep + 1, out)),
            Value::Object(o) if deep < 16 => {
                let own = ["text", "fallback", "translate"];
                if let Some(s) = own.iter().find_map(|k| o.get(*k)?.as_str()) {
                    out.push_str(s);
                }
                if let Some(extra) = o.get("extra") {
                    plain(extra, deep + 1, out);
                }
            }
            _ => {}
        }
    }
    const LONGEST: usize = 256;
    let mut name = String::new();
    if let Ok(v) = serde_json::from_str(json) {
        plain(&v, 0, &mut name);
    }
    if name == "create.train.unnamed" {
        return String::new();
    }
    name.chars().take(LONGEST).collect()
}

/// What becomes of a train for now.
enum Look {
    /// Not all of its place is here.
    Later,
    /// Something is in the way.
    Held(String),
    /// Onto its track, or where it stood if that is gone.
    Comes { on_track: bool },
}

/// Brings the trains whose place is here now, before the trains tick. False while there are more to
/// look at since the track changed: no train may move until they are in its way.
pub(super) fn settle(lv: &mut ServerLevel<'_>) -> bool {
    if JAVAS.with_borrow(|j| j.waiting.is_empty()) {
        return true;
    }
    railway::railway_ready();
    let now = lv.game_time();
    let builds = with_world(|w| w.railway.builds).unwrap_or(0);
    JAVAS.with_borrow_mut(|j| {
        if j.builds != builds || now % LOOK == 0 && j.queue.is_empty() {
            j.urgent |= j.builds != builds;
            j.builds = builds;
            let waiting = &j.waiting;
            j.order.retain(|id| waiting.contains_key(id));
            j.queue = j.order.iter().copied().collect();
        }
    });
    let start = Instant::now();
    let before = JAVAS.with_borrow(|j| j.turn.filter(|(tick, _)| *tick == now));
    let spent = before.map_or(Duration::ZERO, |(_, spent)| spent);
    let (mut came, mut left, mut looked) = (Vec::new(), Vec::new(), false);
    let mut first = before.is_none();
    while std::mem::take(&mut first) || !turn_over(spent, start) {
        let next = JAVAS.with_borrow_mut(|j| {
            let id = j.queue.pop_front()?;
            j.waiting.remove(&id)
        });
        let Some(mut train) = next else { break };
        match look(lv, &mut train, now, &mut looked) {
            Look::Later => {}
            Look::Held(why) => hold(&mut train, why),
            Look::Comes { .. } if now < train.again => {}
            Look::Comes { on_track } => match bring(lv, &train, on_track) {
                Ok(over) => {
                    left.extend(over.into_iter().map(|s| (train.wheels[0], s)));
                    came.push(described(&train, on_track));
                    continue;
                }
                Err(Fault::InTheWay(why)) => {
                    train.again = now + AGAIN;
                    hold(&mut train, why);
                }
                Err(Fault::Unread(why)) => {
                    hold(&mut train, format!("it can't be read: {why}"));
                    continue;
                }
            },
        }
        JAVAS.with_borrow_mut(|j| j.waiting.insert(train.id, train));
    }
    if !came.is_empty() {
        railway::railway_ready();
        JAVAS.with_borrow_mut(|j| j.builds = with_world(|w| w.railway.builds).unwrap_or(0));
        railway_data::mark_unsaved();
        drop_left(lv, left);
        let waiting = JAVAS.with_borrow(|j| j.waiting.len());
        let more = came.len().saturating_sub(10);
        came.truncate(10);
        log::info!(
            "create: trains of Create for Java came: {}{}; {waiting} wait for their chunks or track",
            came.join(", "),
            and_more(more),
        );
    }
    // The mark alone on disk would lose the train.
    if (!came.is_empty() || looked) && !(railway_data::flush_change(lv) && write(&*lv.host)) {
        log::error!("create: {FILE} can't be written, or the railway");
    }
    JAVAS.with_borrow_mut(|j| {
        j.turn = Some((now, spent + start.elapsed()));
        j.urgent &= !j.queue.is_empty();
        !j.urgent
    })
}

fn described(train: &Waiting, on_track: bool) -> String {
    let at = place_of(train);
    match on_track || train.crashed {
        true => at,
        false => format!("{at}, off the track: that is gone"),
    }
}

/// Its name and where it stands.
fn place_of(train: &Waiting) -> String {
    let name = match train.name.as_str() {
        "" => "an unnamed one",
        name => name,
    };
    let wheel = &train.wheels[0];
    let at = wheel.at.map(|v| v.floor() as i32);
    let level = level_id(wheel.from.dim).unwrap_or_else(|| "a level this game doesn't have".into());
    format!("{name:?} at {at:?} in {level}")
}

/// Says once why a train doesn't come.
fn hold(train: &mut Waiting, why: String) {
    if train.said == why {
        return;
    }
    let said = JAVAS.with_borrow_mut(|j| {
        j.said += 1;
        j.said
    });
    if said <= MOST_SAID {
        log::warn!(
            "create: a train of Create for Java still waits, {}: {why}",
            place_of(train)
        );
    }
    train.said = why;
}

/// What is left over falls where its train stands.
fn drop_left(lv: &mut ServerLevel<'_>, left: Vec<(Placed, ItemStack)>) {
    let mut places: Vec<(Placed, Vec<ItemStack>)> = Vec::new();
    for (wheel, stack) in left {
        match (places.iter_mut()).find(|(p, _)| (p.from.dim, p.at) == (wheel.from.dim, wheel.at)) {
            Some((_, stacks)) => stacks.push(stack),
            None => places.push((wheel, vec![stack])),
        }
    }
    for (wheel, stacks) in places {
        if let Some(id) = level_id(wheel.from.dim)
            && let Some(mut at) = ServerLevel::new(&mut *lv.host, &id)
        {
            let [x, y, z] = wheel.at;
            left_over::drop(&mut at, [x, y + 1.5, z], &stacks);
        }
    }
}

fn loaded(host: &mut dyn ServerHost, at: Place) -> bool {
    level_id(at.dim)
        .and_then(|id| ServerLevel::new(host, &id).map(|lv| lv.is_loaded(at.pos)))
        .unwrap_or(false)
}

/// Whether `train` comes now. Sets `looked` when it is one that is now known to have been here in
/// part for a while.
fn look(lv: &mut ServerLevel<'_>, train: &mut Waiting, now: i64, looked: &mut bool) -> Look {
    let dims = with_world(|w| w.dims.len()).unwrap_or(0);
    if train.columns.iter().any(|c| c.dim >= dims) {
        return Look::Held("this game doesn't have its level".into());
    }
    let here = (train.columns.iter())
        .filter(|c| loaded(&mut *lv.host, **c))
        .count();
    if here == 0 {
        train.part = None;
    } else if now - *train.part.get_or_insert(now) > LONG {
        *looked |= JAVAS.with_borrow_mut(|j| !j.played && j.looked.insert(train.id));
    }
    if here < train.columns.len() {
        train.whole = None;
        return Look::Later;
    }
    let settled = now - *train.whole.get_or_insert(now) > GRACE;
    let (known, on_track) = with_world(|w| {
        let r = &w.railway;
        let known = train.station.is_none_or(|s| r.stations.contains_key(&s));
        (known, !train.crashed && fits(&r.net, &train.wheels))
    })
    .unwrap_or_default();
    if !settled && !(known && (on_track || train.crashed)) {
        return Look::Later;
    }
    if JAVAS.with_borrow(|j| j.played) && !on_track && !train.crashed {
        return Look::Held("the track it stood on isn't there any more".into());
    }
    Look::Comes { on_track }
}

/// Why a train isn't brought.
enum Fault {
    /// It can't be read, now or later.
    Unread(String),
    InTheWay(String),
}

/// Puts `waiting` into the world with all it has. What has no place on it is given back.
fn bring(
    lv: &mut ServerLevel<'_>,
    waiting: &Waiting,
    on_track: bool,
) -> Result<Vec<ItemStack>, Fault> {
    let unread = |why: &str| Fault::Unread(why.to_owned());
    let tag = tree(&waiting.raw, &[], ROOM).map_err(unread)?;
    let java = JavasTrain::read(&tag).map_err(unread)?;
    drop(tag);
    let (played, old) = JAVAS.with_borrow(|j| (j.played, j.old));
    let touched = played || JAVAS.with_borrow(|j| j.looked.contains(&waiting.id));
    let Built {
        mut train,
        riders,
        cargo,
        left,
        missing,
        lost,
    } = build(&*lv.host, java, waiting, old).map_err(Fault::Unread)?;
    if played {
        train.train.speed = 0.0;
        train.train.nav = None;
        train.train.announce = Announce::No;
        train.runtime.interrupted();
        train.runtime.paused = true;
    }
    // As it will stand.
    let stands = with_world(|w| {
        let r = &w.railway;
        let mut stands = train.train.clone();
        if on_track {
            stands.bind(&r.net);
        } else {
            stands.manage(&r.net.graph);
        }
        let moving = if touched { MEETING } else { THROUGH };
        (!r.another_near(&stands, THROUGH, moving)).then_some(stands)
    })
    .flatten();
    let Some(stands) = stands else {
        return Err(Fault::InTheWay("another train is in its way".into()));
    };
    if touched && let Some(at) = blocked(lv, &stands, &train.cars, train.heading) {
        return Err(Fault::InTheWay(format!("blocks are in its way at {at:?}")));
    }
    say_missing(&missing);
    for who in lost {
        log::warn!(
            "create: {who} of a train of Create for Java, {}, is lost",
            place_of(waiting)
        );
    }
    let salt = super::fresh_train_key_salt();
    let ids = with_world(|w| {
        let came = w.railway.javas_trains.get_or_insert_default();
        came.insert(waiting.id);
        railway_data::put_trains(w, vec![(train, riders, Some(cargo))], salt)
    });
    for (id, held) in ids.into_iter().flatten() {
        cargo::from_nbt(lv, id, held.as_ref());
    }
    Ok(left)
}

/// A block of the world that one of the carriages would stand in, both with a shape.
fn blocked(
    lv: &mut ServerLevel<'_>,
    train: &Train,
    cars: &[Vec<([i32; 3], u32)>],
    heading: [i32; 2],
) -> Option<[i32; 3]> {
    for (c, car) in cars.iter().enumerate() {
        let mut dims: Vec<usize> = train.presence.get(c)?.iter().map(|d| d.dim).collect();
        dims.sort_unstable();
        dims.dedup();
        for dim in dims {
            let pose = with_world(|w| train.level_pose(&w.railway.net.graph, c, dim, heading));
            let (Some((pivot, front)), Some(id)) = (pose.flatten(), level_id(dim)) else {
                continue;
            };
            let Some(at) = ServerLevel::new(&mut *lv.host, &id) else {
                continue;
            };
            let frame = Frame::new(pivot, front, heading);
            let shown = train.level_range(c, dim);
            for (o, state) in car {
                if shown.hides(block_coord(heading, *o)) {
                    continue;
                }
                let centre = frame.to_world(o.map(|v| f64::from(v) + 0.5));
                let pos = centre.map(|v| v.floor() as i32);
                let solid = |state| !contraptions::no_collision(&*at.host, at.level, pos, state);
                let there = at.block_state(pos);
                if there.is_none_or(solid) && super::car_state(*state).is_some_and(solid) {
                    return Some(pos);
                }
            }
        }
    }
    None
}

struct Built {
    train: TrainOnTrack,
    riders: saved::Riders,
    cargo: Tag,
    left: Vec<ItemStack>,
    missing: Missing,
    /// Who of its mobs can't come.
    lost: Vec<String>,
}

/// The train of the port's that `java` is.
fn build(
    host: &dyn Host,
    mut java: JavasTrain,
    waiting: &Waiting,
    old: bool,
) -> Result<Built, String> {
    let (mut cars, mut cargo, mut left) = (Vec::new(), Vec::new(), Vec::new());
    let (mut bogeys, mut carriages) = (Vec::new(), Vec::new());
    let (mut conductors, mut block_conductors) = (Vec::new(), Vec::new());
    let mut riders = saved::Riders::new();
    let (mut missing, mut lost) = (Missing::new(), Vec::new());
    let mut heading = None;
    for (c, car) in java.carriages.iter_mut().enumerate() {
        let structure = car.structure.take();
        let structure = structure.ok_or_else(|| format!("its carriage {c} has no structure"))?;
        let CarriageOfJava {
            blocks,
            heading: way,
            seats,
            conductors: blocks_conduct,
            cargo: mut held,
            left: mut over,
            missing: others,
        } = carriage_from_java(host, &structure, old)
            .map_err(|why| format!("its carriage {c}: {why}"))?;
        drop(structure);
        for (name, n) in others {
            *missing.entry(name).or_default() += n;
        }
        if *heading.get_or_insert(way) != way {
            return Err("its carriages were assembled in different ways".into());
        }
        carriages.push(CarriageShape {
            first: bogeys.len(),
            two: car.bogeys.len() == 2,
            bogey_spacing: car.spacing,
        });
        for (b, bogey) in car.bogeys.iter().enumerate() {
            let back = car.spacing * b as i32;
            let at = [-way[0] * back, 0, -way[1] * back];
            let under = blocks.iter().find(|(o, _)| *o == at).map(|b| b.1);
            bogeys.push(bogey_of(host, bogey, under));
        }
        for (seat, mob) in std::mem::take(&mut car.passengers) {
            // `dismountPlayer` notes who was carried through a portal; players sit down again.
            if matches!(&mob, Nbt::Compound(c) if c.get("PlayerPassenger").is_some()) {
                continue;
            }
            let rider = mob_of(host, &mob, old).and_then(|(uuid, data)| {
                let at = seats.get(seat).ok_or("a mob whose seat is gone")?;
                Ok((c as u16, *at, uuid, Some(data)))
            });
            match rider {
                Ok(rider) => riders.push(rider),
                Err(why) => lost.push(why),
            }
        }
        conductors.push(car.conductors);
        block_conductors.push(blocks_conduct);
        cars.push(
            (blocks.into_iter())
                .map(|(at, s)| (at, super::car_id(s)))
                .collect(),
        );
        held.insert("Car".into(), Tag::Int(c as i32));
        cargo.push(Tag::Compound(held));
        left.append(&mut over);
    }
    let schedule = (java.progress.schedule.as_ref()).map(|s| schedule_of(host, s));
    let nav = java.trip.as_ref().and_then(|trip| {
        JAVAS.with_borrow(|j| {
            let node = |n: &java_train::Node| {
                let dim = j.level(n.level)?;
                Some(NodeKey { dim, key: n.key })
            };
            let edge = |[a, b]: &[java_train::Node; 2]| Some([node(a)?, node(b)?]);
            Some(Nav {
                station: *j.stations.get(&trip.to)?,
                distance: trip.distance,
                started_at: trip.started_at,
                path: Vec::new(),
                route: trip.path.iter().map(edge).collect::<Option<_>>()?,
                behind: trip.behind,
                signal: None,
                cross: false,
                at_signal: false,
                ticks_waiting: trip.waited,
                gone: None,
            })
        })
    });
    let columns = schedule.iter().flat_map(|s: &Schedule| &s.entries);
    let columns: Vec<usize> = columns.map(|e| e.conditions.len()).collect();
    let runtime = java.progress.runtime(&columns, nav.is_some());
    let presence = JAVAS.with_borrow(|j| java.presence(|n| j.level(n)));
    let announce = match java.trip {
        Some(trip) if trip.announce && nav.is_some() => Announce::Loaded,
        _ => Announce::No,
    };
    let train = Train {
        paces: Default::default(),
        points: Vec::new(),
        bogeys,
        carriages,
        spacing: java.spacing,
        double_ended: java.double_ended,
        speed: java.speed,
        nav,
        announce,
        status: Status::of(java.owner),
        at_station: waiting.station,
        manual: None,
        throttle: java.throttle,
        reserved: Vec::new(),
        placed: waiting.wheels.clone(),
        bound: false,
        stalled: false,
        speed_before_stall: None,
        waiting: false,
        derailed: java.derailed,
        crashed: java.crashed,
        fuel: Fuel::of(java.fuel),
        backwards: false,
        ran_red: false,
        presence,
    };
    let idle = java.carriages.iter().map(|c| c.idle).min();
    let mut train = TrainOnTrack {
        id: 0,
        key: java.id,
        train,
        cars,
        heading: heading.ok_or("it has no carriages")?,
        schedule,
        runtime,
        idle: idle.unwrap_or(0),
        sent: Default::default(),
        way: Default::default(),
        fresh: true,
        name: waiting.name.clone(),
        icon: java.icon,
        players: 0,
        probes: Default::default(),
        conductors,
        block_conductors,
    };
    saved::restore_bogey_blocks(&mut train);
    Ok(Built {
        train,
        riders,
        cargo: Tag::List(cargo),
        left,
        missing,
        lost,
    })
}

/// `CarriageBogey.read`: `java` on the block `under` it. One of a mod that isn't here stands until
/// it is.
fn bogey_of(
    host: &dyn Host,
    java: &java_train::Bogey,
    under: Option<crate::platform::BlockState>,
) -> Bogey {
    if let Some((size, _)) = bogeys::stock(&java.kind) {
        return Bogey::stock(size);
    }
    let data = match schematics::body::to_game(&java.data) {
        Tag::Compound(data) => data,
        _ => Compound::new(),
    };
    let whole = || {
        Some(Compound::from([(
            BOGEY_DATA_KEY.into(),
            Tag::Compound(data.clone()),
        )]))
    };
    if let Some(state) = under
        && let PlacedBogey::Bogey(bogey) = bogeys::placed(host, state, whole)
    {
        return bogey;
    }
    let size = BogeySize::default();
    let state = under.and_then(|s| host.block_state_string(s));
    let state = state.unwrap_or_else(|| java.kind.clone());
    let stock = Bogey::stock(size);
    let record = AddonBogey {
        block: java.kind.clone(),
        style: bogeys::style_in(&data).unwrap_or_default(),
        model: state.clone(),
        state,
        carried: None,
        shown: None,
        data: saved::compound_to_bytes(&data),
        physical: false,
    };
    bogeys::loaded(host, size, stock.radius, stock.spacing, record)
}

/// A mob on a seat as `Entity.saveAsPassenger` wrote it, and its id; who it is when it can't be one.
fn mob_of(host: &dyn Host, mob: &Nbt, old: bool) -> Result<(u128, Compound), String> {
    let damaged = || "a damaged mob".to_owned();
    let Tag::Compound(mob) = schematics::body::to_game(mob) else {
        return Err(damaged());
    };
    let version = schematics::java_version(old);
    let mob = host.upgrade_nbt(NbtDataType::EntityTree, version, mob);
    let mut mob = mob.map_err(|_| damaged())?;
    let kind = match mob.get(&"id".into()) {
        Some(Tag::String(kind)) => kind.to_string_lossy(),
        _ => return Err(damaged()),
    };
    let known = host
        .registry_entry("minecraft:entity_type", &kind)
        .is_some();
    if kind == "minecraft:player" || !known {
        let kind: String = kind.chars().take(100).collect();
        return Err(format!("a {kind:?}, which this game doesn't have,"));
    }
    let uuid = match mob.get(&"UUID".into()) {
        Some(Tag::IntArray(v)) => saved::ints_to_key(v),
        _ => None,
    };
    mob.remove(&"Pos".into());
    Ok((uuid.ok_or_else(damaged)?, mob))
}

/// `Schedule.fromTag`, its conditions' stacks as this game has them.
fn schedule_of(host: &dyn Host, java: &Nbt) -> Schedule {
    fn upgrade(host: &dyn Host, tag: &mut Nbt) {
        match tag {
            Nbt::List(l) => l.iter_mut().for_each(|t| upgrade(host, t)),
            Nbt::Compound(c) if matches!(c.get("id"), Some(Nbt::String(_))) => {
                let stack = schematics::stack_from_java(host, tag);
                let stack = stack.and_then(|s| s.to_nbt(host)).unwrap_or_default();
                *tag = schematics::body::to_engine(&Tag::Compound(stack));
            }
            Nbt::Compound(c) => c.values_mut().for_each(|t| upgrade(host, t)),
            _ => {}
        }
    }
    let mut java = java.clone();
    upgrade(host, &mut java);
    match schematics::body::to_game(&java) {
        Tag::Compound(c) => saved::schedule_from_nbt(&c),
        _ => Schedule::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::left_over::tests::filed;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::{note_level, with_test_world};
    use crate::glue::world_data::tests::javas;
    use create_engine::track::TrackShape;
    use std::path::{Path, PathBuf};

    const BOGEY: &str = "create:small_bogey[axis=x,waterlogged=false]";
    const CHEST: &str = "minecraft:chest[facing=north,type=single,waterlogged=false]";
    const SEAT: &str = "create:red_seat[waterlogged=false]";
    const WALL: &str = "minecraft:stone";
    const STATION: [i32; 3] = [20, 64, 1];
    const ID: i32 = 9;

    fn text(s: &str) -> Tag {
        Tag::String(s.into())
    }

    fn ints(v: &[i32]) -> Tag {
        Tag::IntArray(v.to_vec())
    }

    fn double(v: f64) -> Tag {
        Tag::Double(v.to_bits())
    }

    fn vec(at: [f64; 3]) -> Tag {
        Tag::List(at.map(double).to_vec())
    }

    fn block(at: [i32; 3], name: &str, properties: &[(&str, &str)]) -> Tag {
        let properties = properties.iter().map(|(k, v)| (*k, text(v)));
        let state = Tag::compound([
            ("Name", text(name)),
            ("Properties", Tag::compound(properties)),
        ]);
        Tag::compound([("Pos", ints(&at)), ("Block", state)])
    }

    /// `Train.write` of a train of one carriage with a chest of gold and a cow on its seat, its
    /// bogey at `x` of the track along x, facing east.
    fn train(id: i32, x: i32, more: &[(&'static str, Tag)]) -> Tag {
        train_with(id, x, "0", more)
    }

    /// The same with its gold in `slot` of the chest.
    fn train_with(id: i32, x: i32, slot: &str, more: &[(&'static str, Tag)]) -> Tag {
        let wheel = |position: f64| {
            let node = |x: i32| Tag::compound([("Pos", ints(&[x, 128, 1])), ("D", Tag::Int(0))]);
            Tag::compound([
                ("Nodes", Tag::List(vec![node(0), node(160)])),
                ("Position", double(position)),
                ("UpsideDown", Tag::Byte(0)),
            ])
        };
        let middle = f64::from(x) + 0.5;
        let wheels = vec![wheel(middle + 1.0), wheel(middle - 1.0)];
        let bogey = Tag::compound([
            ("Type", text("create:small_bogey")),
            ("Points", Tag::List(wheels)),
        ]);
        let blocks = vec![
            block(
                [0, 0, 0],
                "create:small_bogey",
                &[("axis", "x"), ("waterlogged", "false")],
            ),
            block([0, 1, 0], "create:red_seat", &[("waterlogged", "false")]),
            block(
                [1, 1, 0],
                "minecraft:chest",
                &[
                    ("facing", "north"),
                    ("type", "single"),
                    ("waterlogged", "false"),
                ],
            ),
        ];
        let contraption = Tag::compound([
            ("Type", text("create:carriage")),
            ("AssemblyDirection", text("WEST")),
            ("Blocks", Tag::List(blocks)),
            (
                "Seats",
                Tag::List(vec![Tag::compound([("Pos", ints(&[0, 1, 0]))])]),
            ),
        ]);
        let gold = Tag::compound([("id", text("minecraft:gold_ingot")), ("count", Tag::Int(7))]);
        let items = Tag::compound([(slot, gold)]);
        let value = Tag::compound([("size", Tag::Int(27)), ("items", items)]);
        let storage = Tag::compound([("type", text("create:chest")), ("value", value)]);
        let stored = Tag::compound([("pos", ints(&[1, 1, 0])), ("storage", storage)]);
        let end = |x: f64| Tag::compound([("V", vec([x, 65.0, 0.5]))]);
        let here = Tag::compound([
            ("Dim", Tag::Int(0)),
            (
                "RotationAnchors",
                Tag::List(vec![end(middle + 1.0), end(middle - 1.0)]),
            ),
            ("PositionAnchor", vec([middle, 64.0, 0.5])),
            ("TicksSinceLastExchange", Tag::Int(40)),
            ("items", Tag::List(vec![stored])),
        ]);
        let cow = Tag::compound([
            ("id", text("minecraft:cow")),
            ("UUID", ints(&[7, 7, 7, id])),
        ]);
        let carriage = Tag::compound([
            ("FirstBogey", bogey),
            ("Spacing", Tag::Int(0)),
            ("FrontConductor", Tag::Byte(1)),
            ("Entity", Tag::compound([("Contraption", contraption)])),
            ("EntityPositioning", Tag::List(vec![here])),
            ("Passengers", Tag::compound([("Seat0", cow)])),
        ]);
        let wait = Tag::compound([("Instructions", Tag::List(Vec::new()))]);
        let runtime = Tag::compound([
            (
                "Schedule",
                Tag::compound([("Entries", Tag::List(Vec::new()))]),
            ),
            ("State", text("PRE_TRANSIT")),
            ("Unused", wait),
        ]);
        let mut all = vec![
            ("Id", ints(&[0, 0, 0, id])),
            ("Owner", ints(&[0, 0, 0, 77])),
            ("Graph", ints(&[1, 2, 3, 4])),
            ("Carriages", Tag::List(vec![carriage])),
            ("CarriageSpacing", ints(&[])),
            ("DoubleEnded", Tag::Byte(0)),
            ("Speed", double(0.25)),
            ("Throttle", double(0.5)),
            ("Fuel", Tag::Int(300)),
            ("Name", text("{\"text\":\"Alpine\"}")),
            ("IconType", text("create:modern")),
            ("Runtime", runtime),
        ];
        all.retain(|(k, _)| !more.iter().any(|(m, _)| m == k));
        all.extend_from_slice(more);
        Tag::compound(all)
    }

    fn file(trains: Vec<Tag>) -> Vec<u8> {
        let station = Tag::compound([
            ("Id", ints(&[0, 0, 5, 5])),
            ("BlockEntityPos", ints(&STATION)),
            ("BlockEntityDimension", Tag::Int(0)),
            ("Name", text("Halt")),
        ]);
        let points = Tag::compound([("create:station", Tag::List(vec![station]))]);
        let level = Tag::compound([("Id", text("minecraft:overworld"))]);
        let data = Tag::compound([
            (
                "RailGraphs",
                Tag::List(vec![Tag::compound([("Points", points)])]),
            ),
            ("Trains", Tag::List(trains)),
            ("DimensionPalette", Tag::List(vec![level])),
        ]);
        let root = [
            ("data".into(), data),
            ("DataVersion".into(), Tag::Int(3955)),
        ];
        javas("", Compound::from(root))
    }

    struct Rig {
        s: TestServer,
        world: PathBuf,
    }

    impl Rig {
        fn java(&self, trains: Vec<Tag>) {
            std::fs::write(self.world.join("data/create_tracks.dat"), file(trains)).unwrap();
        }

        fn own(&self, name: &str) -> PathBuf {
            self.world.join("sunrise-mod-data/create").join(name)
        }

        fn track(&self) {
            with_world(|w| {
                for x in 0..80 {
                    let at = Place {
                        dim: 0,
                        pos: [x, 64, 0],
                    };
                    w.railway.set_track(at, TrackShape::Xo);
                }
            });
        }

        /// The world opens; whoever had it open was killed.
        fn open(&mut self) {
            with_world(|w| w.railway = Default::default());
            railway_data::forget();
            assert!(railway_data::open(&mut self.s.level()));
        }

        /// `ticks` go by, the trains held still.
        fn wait(&mut self, ticks: i64) {
            for _ in 0..ticks {
                self.s.game_time += 1;
                settle(&mut self.s.level());
            }
        }

        fn save(&mut self) {
            railway_data::mark_unsaved();
            assert!(railway_data::flush(&mut self.s.level()));
        }

        /// As a version without step 3 leaves it: its railway file without the mark.
        fn without_mark(&mut self) {
            with_world(|w| w.railway.javas_trains = None);
            self.save();
        }
    }

    fn keys() -> Vec<u128> {
        with_world(|w| w.railway.trains.iter().map(|t| t.key).collect()).unwrap()
    }

    fn only() -> TrainOnTrack {
        with_world(|w| {
            assert_eq!(w.railway.trains.len(), 1);
            w.railway.trains[0].clone()
        })
        .unwrap()
    }

    fn in_world(test: &str, run: impl FnOnce(&mut Rig)) {
        isolated_assembly(
            &format!("glue::trains::javas_trains::tests::{test}"),
            || {
                let extra = [(BOGEY, 0), (CHEST, 0), (SEAT, 0), (WALL, 0)];
                let (s, world) = TestServer::with_create(&extra, &["minecraft:gold_ingot"]);
                with_test_world(world, || {
                    let world: &Path = s.world.as_ref().unwrap().path();
                    let mut rig = Rig {
                        world: world.to_owned(),
                        s,
                    };
                    note_level(rig.s.level().level, 0);
                    std::fs::create_dir_all(rig.world.join("data")).unwrap();
                    rig.track();
                    run(&mut rig);
                });
            },
        );
    }

    #[test]
    fn a_train_comes_whole_as_its_columns_do_and_once() {
        in_world("a_train_comes_whole_as_its_columns_do_and_once", |r| {
            r.java(vec![train(ID, 30, &[]), train(ID, 60, &[])]);
            r.s.unloaded.insert([1, 0]);
            r.open();
            r.track();
            r.wait(GRACE + LONG);
            assert_eq!(keys(), [], "its column isn't here");
            r.s.unloaded.clear();
            r.wait(LOOK);
            let t = only();
            assert_eq!((t.key, t.name.as_str(), t.icon), (ID as u128, "Alpine", 2));
            assert_eq!((t.train.speed, t.train.throttle), (0.25, 0.5));
            assert!(!t.train.derailed && t.train.bound);
            assert_eq!(t.cars[0].len(), 3);
            assert!(t.schedule.is_some() && !t.runtime.paused);
            let Some(saved) = railway_data::train_to_nbt(&mut r.s.level(), t.id) else {
                panic!()
            };
            let Some(Tag::List(cargo)) = saved.get(&"cargo".into()) else {
                panic!()
            };
            let held = schematics::body::to_engine(&cargo[0]);
            let held = format!("{held:?}");
            assert!(
                held.contains("gold_ingot") && held.contains("Int(7)"),
                "{held}"
            );
            let riders = super::super::riding::riders_to_save(&mut r.s, t.id, false);
            assert!(riders.len() == 1 && riders[0].0 == 0, "its cow");
            r.save();
            r.open();
            r.track();
            r.wait(GRACE + LONG);
            assert_eq!(keys(), [ID as u128]);
            // Taken apart, and the world goes through a version that drops the railway's mark.
            with_world(|w| w.railway.trains.clear());
            r.without_mark();
            r.open();
            r.track();
            r.wait(GRACE + LONG);
            assert_eq!(keys(), []);
        });
    }

    #[test]
    fn a_train_under_way_goes_on_with_what_it_was_doing() {
        in_world("a_train_under_way_goes_on_with_what_it_was_doing", |r| {
            let to = Tag::compound([
                ("Destination", ints(&[0, 0, 5, 5])),
                ("DistanceToDestination", double(12.0)),
                ("DistanceStartedAt", double(40.0)),
                ("AnnounceArrival", Tag::Byte(1)),
            ]);
            r.java(vec![train(ID, 7, &[("Navigation", to)])]);
            r.open();
            r.track();
            let station = Place {
                dim: 0,
                pos: STATION,
            };
            with_world(|w| w.railway.add_station(station));
            r.wait(GRACE + LOOK);
            let t = only();
            let nav = t.train.nav.as_ref().unwrap();
            assert_eq!((nav.station.pos, nav.station.dim), (STATION, 0));
            assert_eq!((nav.distance, nav.started_at), (12.0, 40.0));
            assert!(!matches!(t.train.announce, Announce::No));
            assert_eq!((t.train.fuel.left, t.idle), (300, 40));
            assert_eq!(t.conductors, [[true, false]]);
            assert!(matches!(t.train.status.owner, Some(77)));
        });
    }

    #[test]
    fn a_kill_between_the_two_files_brings_no_train_twice() {
        in_world("a_kill_between_the_two_files_brings_no_train_twice", |r| {
            r.java(vec![train(ID, 30, &[])]);
            r.open();
            r.track();
            let before = std::fs::read(r.own(FILE)).unwrap();
            r.wait(GRACE + LOOK);
            assert_eq!(keys().len(), 1);
            std::fs::write(r.own(FILE), before).unwrap();
            with_world(|w| w.railway.trains.clear());
            r.save();
            r.open();
            r.track();
            r.wait(GRACE + LOOK);
            assert_eq!(keys(), []);
        });
    }

    #[test]
    fn a_kill_between_the_two_files_is_made_good_before_an_older_version_comes() {
        let test = "a_kill_between_the_two_files_is_made_good_before_an_older_version_comes";
        in_world(test, |r| {
            r.java(vec![train(ID, 30, &[])]);
            r.open();
            r.track();
            let before = std::fs::read(r.own(FILE)).unwrap();
            r.wait(GRACE + LOOK);
            assert_eq!(keys().len(), 1);
            std::fs::write(r.own(FILE), before).unwrap();
            r.open();
            with_world(|w| w.railway.trains.clear());
            r.without_mark();
            r.open();
            r.track();
            r.wait(GRACE + LOOK);
            assert_eq!(keys(), []);
        });
    }

    #[test]
    fn a_train_the_railway_could_not_be_saved_with_comes_again() {
        in_world(
            "a_train_the_railway_could_not_be_saved_with_comes_again",
            |r| {
                r.java(vec![train(ID, 30, &[])]);
                r.open();
                r.track();
                let staged = r.own("railway.nbt.new");
                std::fs::create_dir_all(staged.join("in the way")).unwrap();
                r.wait(GRACE + LOOK);
                assert_eq!(keys().len(), 1);
                std::fs::remove_dir_all(staged).unwrap();
                r.open();
                r.track();
                r.wait(GRACE + LOOK);
                assert_eq!(keys(), [ID as u128]);
            },
        );
    }

    #[test]
    fn a_world_played_before_gets_its_trains_standing_and_only_where_the_way_is_free() {
        let test = "a_world_played_before_gets_its_trains_standing_and_only_where_the_way_is_free";
        in_world(test, |r| {
            r.open();
            r.without_mark();
            r.java(vec![train(ID, 30, &[])]);
            r.s.place([31, 66, 0], WALL);
            r.open();
            r.track();
            r.wait(GRACE + LOOK);
            assert_eq!(keys(), [], "a wall stands in it");
            r.s.place([31, 66, 0], "minecraft:air");
            r.wait(AGAIN + LOOK);
            let t = only();
            assert!(t.runtime.paused && t.train.speed == 0.0 && t.train.nav.is_none());
            assert_eq!(t.cars[0].len(), 3);
        });
    }

    #[test]
    fn a_train_does_not_come_through_another() {
        in_world("a_train_does_not_come_through_another", |r| {
            r.java(vec![
                train(ID, 30, &[]),
                train(ID + 1, 31, &[]),
                train(ID + 2, 40, &[]),
            ]);
            r.open();
            r.track();
            r.wait(GRACE + LOOK);
            assert_eq!(keys(), [ID as u128, ID as u128 + 2]);
            with_world(|w| w.railway.trains.clear());
            r.wait(AGAIN + LOOK);
            assert_eq!(keys(), [ID as u128 + 1]);
        });
    }

    #[test]
    fn a_train_that_was_held_long_or_not_read_comes_into_no_blocks_later() {
        let test = "a_train_that_was_held_long_or_not_read_comes_into_no_blocks_later";
        in_world(test, |r| {
            r.java(vec![train(ID, 30, &[]), train(ID + 1, 31, &[])]);
            r.open();
            r.track();
            r.wait(LONG + 2 * LOOK);
            assert_eq!(keys(), [ID as u128]);
            with_world(|w| w.railway.trains.clear());
            r.save();
            r.s.place([32, 66, 0], WALL);
            r.open();
            r.track();
            r.wait(AGAIN + LOOK);
            assert_eq!(keys(), [], "something was built since");
            r.s.place([32, 66, 0], "minecraft:air");
            r.wait(AGAIN + LOOK);
            assert_eq!(keys(), [ID as u128 + 1]);
            assert!(!only().runtime.paused);
        });
    }

    #[test]
    fn trains_of_a_file_that_could_not_be_read_come_as_into_a_world_that_was_played() {
        let test = "trains_of_a_file_that_could_not_be_read_come_as_into_a_world_that_was_played";
        in_world(test, |r| {
            std::fs::write(r.world.join("data/create_tracks.dat"), b"no").unwrap();
            r.open();
            r.java(vec![train(ID, 30, &[])]);
            r.open();
            r.track();
            r.wait(GRACE + LOOK);
            assert!(only().runtime.paused);
        });
    }

    #[test]
    fn a_train_whose_track_is_gone_stands_where_it_was_or_waits_for_it() {
        let test = "a_train_whose_track_is_gone_stands_where_it_was_or_waits_for_it";
        in_world(test, |r| {
            r.java(vec![train(ID, 30, &[])]);
            r.open();
            r.wait(GRACE - LOOK);
            assert_eq!(keys(), [], "its curves may still come");
            r.wait(2 * LOOK);
            let at = only().train.placed[0].at;
            assert_eq!(at, [31.5, 64.0, 0.5]);
            with_world(|w| w.railway.trains.clear());
            std::fs::remove_file(r.own(FILE)).unwrap();
            r.without_mark();
            r.open();
            r.wait(GRACE + LONG);
            assert_eq!(
                keys(),
                [],
                "a world played before keeps it until its track is back"
            );
            r.track();
            r.wait(AGAIN + LOOK);
            assert_eq!(keys(), [ID as u128]);
        });
    }

    #[test]
    fn no_train_comes_while_it_can_not_be_told_which_did() {
        in_world("no_train_comes_while_it_can_not_be_told_which_did", |r| {
            r.java(vec![train(ID, 30, &[])]);
            // It can't be read, or not written.
            for name in [FILE.to_owned(), format!("{FILE}.new")] {
                std::fs::create_dir_all(r.own(&name).join("in the way")).unwrap();
                r.open();
                r.track();
                r.wait(GRACE + LOOK);
                assert_eq!(keys(), [], "{name}");
                std::fs::remove_dir_all(r.own(&name)).unwrap();
            }
            r.open();
            r.track();
            r.wait(GRACE + LOOK);
            assert_eq!(keys(), [ID as u128]);
        });
    }

    /// The railway's file is written first, so it knows of every train that came: a damaged file
    /// beside it holds none back, and brings none twice.
    #[test]
    fn a_damaged_file_holds_no_train_back_that_the_railway_knows_hasn_t_come() {
        let test = "a_damaged_file_holds_no_train_back_that_the_railway_knows_hasn_t_come";
        in_world(test, |r| {
            r.java(vec![train(ID, 30, &[]), train(ID + 1, 60, &[])]);
            r.s.unloaded.insert([3, 0]);
            r.open();
            r.track();
            r.wait(GRACE + LOOK);
            assert_eq!(keys(), [ID as u128]);
            with_world(|w| w.railway.trains.clear());
            r.save();
            r.s.unloaded.clear();
            let whole = std::fs::read(r.own(FILE)).unwrap();
            for torn in [&whole[..0], &whole[..whole.len() / 2]] {
                std::fs::write(r.own(FILE), torn).unwrap();
                r.open();
                r.track();
                r.wait(GRACE + LOOK);
                let t = only();
                assert_eq!(t.key, ID as u128 + 1);
                assert!(t.runtime.paused, "as in a world that was played");
                assert!(world_data::read_file(&r.s, FILE).unwrap().is_ok());
            }
            // Without the railway's mark nothing tells which came.
            with_world(|w| w.railway.trains.clear());
            r.without_mark();
            std::fs::write(r.own(FILE), b"no").unwrap();
            r.open();
            r.track();
            r.wait(GRACE + LOOK);
            assert_eq!(keys(), []);
        });
    }

    /// A train under way since before is 32 blocks away at least as one comes where it may meet it.
    #[test]
    fn a_train_held_long_comes_far_from_one_under_way() {
        in_world("a_train_held_long_comes_far_from_one_under_way", |r| {
            r.java(vec![train(ID, 10, &[]), train(ID + 1, 30, &[])]);
            r.s.unloaded.insert([0, 0]);
            r.open();
            r.track();
            let speed = |v: f64| with_world(|w| w.railway.trains[0].train.speed = v);
            r.s.unloaded.clear();
            r.s.place([11, 66, 0], WALL);
            JAVAS.with_borrow_mut(|j| j.looked.insert(ID as u128));
            r.wait(GRACE + LOOK);
            assert_eq!(keys(), [ID as u128 + 1], "a wall stands in the other");
            r.s.place([11, 66, 0], "minecraft:air");
            speed(0.25);
            r.wait(AGAIN + LOOK);
            assert_eq!(keys().len(), 1, "20 blocks from one under way");
            speed(0.0);
            r.wait(AGAIN + LOOK);
            assert_eq!(keys().len(), 2, "20 blocks from one that stands");
        });
    }

    /// After the track changed no train moves until all that wait were looked at.
    #[test]
    fn trains_stand_still_until_all_that_wait_were_looked_at() {
        let test = "trains_stand_still_until_all_that_wait_were_looked_at";
        in_world(test, |r| {
            let all = (0..4).map(|n| train(ID + n, 30 + n % 2, &[])).collect();
            r.java(all);
            r.open();
            r.track();
            r.wait(GRACE + LOOK);
            assert_eq!(keys(), [ID as u128]);
            ONE_A_TICK.set(true);
            let at = || with_world(|w| super::railway_data::tests::front(w)[0]).unwrap();
            let tick = |r: &mut Rig| {
                r.s.game_time += 1;
                let before = at();
                // Each level comes in a tick, and they have one turn together.
                settle(&mut r.s.level());
                railway::run_trains(&mut r.s.level());
                at() != before
            };
            with_world(|w| w.railway.trains[0].train.speed = 0.25);
            let side = Place {
                dim: 0,
                pos: [5, 64, 9],
            };
            with_world(|w| w.railway.set_track(side, TrackShape::Xo));
            assert_eq!([0; 4].map(|_| tick(r)), [false, false, true, true]);
        });
    }

    /// A train whose chest had gold in a slot no chest has, which fell beside it.
    fn drops_gold(r: &mut Rig) {
        r.s.item_entities = Some(Vec::new());
        r.java(vec![train_with(ID, 30, "1500", &[])]);
        r.open();
        r.track();
        r.wait(GRACE + LOOK);
        assert_eq!(keys(), [ID as u128]);
        assert_eq!((gold(r), filed(&r.s)), (vec![7], 1));
    }

    fn gold(r: &Rig) -> Vec<u32> {
        r.s.dropped_stacks.iter().map(ItemStack::count).collect()
    }

    fn ticks(r: &mut Rig, n: u16) {
        (0..n).for_each(|_| left_over::tick(&mut r.s.level()));
    }

    /// Killed and opened again, the level's entities on disk or not.
    fn killed(r: &mut Rig, on_disk: bool) -> usize {
        if !on_disk {
            r.s.item_entities = Some(Vec::new());
        }
        let before = gold(r).len();
        r.open();
        ticks(r, 100);
        gold(r).len() - before
    }

    #[test]
    fn what_fell_beside_a_train_is_there_once_after_a_kill() {
        let test = "what_fell_beside_a_train_is_there_once_after_a_kill";
        in_world(test, |r| {
            drops_gold(r);
            assert_eq!(killed(r, true), 0);
            assert_eq!(killed(r, false), 1);
            assert_eq!(gold(r), [7, 7]);
            assert_eq!(
                killed(r, false),
                1,
                "what was dropped again isn't on disk either"
            );
            // Where nothing ticks it may still come with its chunk.
            r.s.not_ticking.insert([1, 0]);
            assert_eq!(killed(r, false), 0);
            r.s.not_ticking.clear();
            ticks(r, 100);
            assert_eq!(gold(r).len(), 4);
            left_over::world_saved(&mut r.s);
            assert_eq!((filed(&r.s), killed(r, false)), (0, 0));
        });
    }

    #[test]
    fn what_fell_beside_a_train_is_on_disk_with_its_chunk_or_its_player() {
        let test = "what_fell_beside_a_train_is_on_disk_with_its_chunk_or_its_player";
        in_world(test, |r| {
            drops_gold(r);
            left_over::entities_unloaded(0, [9, 9]);
            r.s.item_entities = Some(Vec::new());
            r.s.not_ticking.insert([1, 0]);
            left_over::entities_unloaded(0, [1, 0]);
            ticks(r, 599);
            assert_eq!(filed(&r.s), 1);
            ticks(r, 1);
            assert_eq!((filed(&r.s), killed(r, false)), (0, 0));
        });
    }

    /// A hopper that took it, or a chest a player put it into, is written long before the world is.
    #[test]
    fn what_fell_beside_a_train_goes_with_the_column_that_has_it() {
        let test = "what_fell_beside_a_train_goes_with_the_column_that_has_it";
        in_world(test, |r| {
            drops_gold(r);
            left_over::column_written(0, [1, 0]);
            ticks(r, 30);
            assert_eq!(filed(&r.s), 1, "it lies there still");
            r.s.item_entities = Some(Vec::new());
            ticks(r, 1);
            left_over::column_written(0, [2, 0]);
            ticks(r, 30);
            assert_eq!(filed(&r.s), 1, "another column");
            left_over::column_written(0, [1, 0]);
            ticks(r, 19);
            assert_eq!(filed(&r.s), 1);
            ticks(r, 1);
            assert_eq!((filed(&r.s), killed(r, false)), (0, 0));
        });
    }

    #[test]
    fn what_fell_beside_a_train_goes_with_the_chest_its_finder_puts_it_into() {
        let test = "what_fell_beside_a_train_goes_with_the_chest_its_finder_puts_it_into";
        in_world(test, |r| {
            drops_gold(r);
            r.s.join(7);
            let item = r.s.item_entities.as_ref().unwrap()[0];
            let stack = r.s.dropped_stacks[0].clone();
            r.s.fake.players.get_mut(7).unwrap().slots = [(3, stack)].into();
            left_over::picked_up(&mut r.s, 7, item);
            let turn = |r: &mut Rig| {
                r.s.game_time = (r.s.game_time / 20 + 1) * 20;
                ticks(r, 1);
                for x in -1..=2 {
                    (-1..=1).for_each(|z| left_over::column_written(0, [x, z]));
                }
                r.s.game_time += 1;
                ticks(r, 30);
                filed(&r.s)
            };
            assert_eq!(turn(r), 1, "held");
            r.s.fake.players.get_mut(7).unwrap().slots.clear();
            assert_eq!(turn(r), 0, "in a chest");
        });
    }

    /// The game merges like stacks on the ground, and the file would know the one that went still.
    #[test]
    fn like_stacks_fall_beside_a_train_as_one() {
        in_world("like_stacks_fall_beside_a_train_as_one", |r| {
            drops_gold(r);
            r.s.dropped_stacks.clear();
            let stack = |r: &Rig, n| r.s.stack("minecraft:gold_ingot", n);
            let all = [stack(r, 60), stack(r, 7), stack(r, 3)];
            left_over::drop(&mut r.s.level(), [30.0, 66.0, 1.0], &all);
            assert_eq!(gold(r), [64, 6]);
        });
    }

    #[test]
    fn what_fell_beside_a_train_goes_with_who_holds_it() {
        in_world("what_fell_beside_a_train_goes_with_who_holds_it", |r| {
            drops_gold(r);
            r.s.join(7);
            for (held, left) in [(6, 1), (7, 0)] {
                let item = r.s.item_entities.as_ref().unwrap()[0];
                let mut stack = r.s.dropped_stacks[0].clone();
                stack.set_count(held).unwrap();
                r.s.fake.players.get_mut(7).unwrap().slots = [(3, stack)].into();
                left_over::picked_up(&mut r.s, 7, item);
                left_over::player_leaves(&r.s, 7);
                assert_eq!(filed(&r.s), 1);
                left_over::player_saved(&mut r.s, 7);
                assert_eq!(filed(&r.s), left, "{held} held");
            }
        });
    }
}
