//! Blocks a train took from the world as it was assembled, or gave back as it was taken apart.
//! The game writes a column when it likes and the railway's file is written apart from it, so
//! either can be on disk without the other after a crash: the blocks nowhere, or in both. The
//! file is written with the change as it happens, before any column can be, and holds it until
//! the columns are on disk; they name it (`contraptions::kept`). Once a world opens, a column
//! that doesn't name it is as it was before: what the train took goes from it, what it gave back
//! is put there. Java's `RailwaySavedData` is only written with a full save, so it can lose or
//! double a train then.

use super::super::server::ServerLevel;
use super::super::world::{level_id, level_index, with_world};
use super::{assembly, cargo, conductor, railway_data, riding, saved};
use crate::glue::contraptions::{kept, load_columns, preflight_cells};
use crate::platform::{Compound, EntityUuid, ServerHost, Tag};
use create_engine::kept::column;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};

type Cell = ([i32; 3], u32);
type Columns = BTreeSet<[i32; 2]>;

/// The file's key for them, in the order they happened.
const CHANGES: &str = "changes";
const ID: &str = "id";
const LEVEL: &str = "level";
const BLOCKS: &str = "blocks";
const STATES: &str = "states";
const TRAIN: &str = "train";
const LANDS: &str = "lands";
const STATION: &str = "station";

/// Ticks a mob or a schedule let off is looked for before it is put back: the game adds a
/// chunk's entities a little after the chunk.
const GRACE_TICKS: u8 = 40;

#[derive(Clone)]
enum What {
    /// The blocks a train took.
    Took(Vec<Cell>),
    GaveBack(GaveBack),
}

/// A train taken apart.
#[derive(Clone)]
struct GaveBack {
    /// As it was before, as the file keeps a train.
    train: Compound,
    lands: Vec<Landing>,
    station: [i32; 3],
    /// Who took its schedule, until their own data is saved. Never in the file: their data on
    /// disk is older than that while it holds the schedule, so a train read back puts it back.
    player: Option<u128>,
    /// Its schedule was dropped again beside a station that had one, until a flushed save has
    /// the item, or whoever picked it up, on disk.
    dropped: bool,
}

/// Where a carriage's first bogey lands and the quarter the carriage is turned by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Landing {
    pub cell: [i32; 3],
    pub quarter: i32,
}

impl Landing {
    pub fn place(self, o: [i32; 3]) -> [i32; 3] {
        let r = create_engine::contraption::rotate(
            [o[0], 0, o[2]],
            self.quarter,
            create_engine::kinetics::Axis::Y,
        );
        let c = self.cell;
        [c[0] + r[0], c[1] + o[1], c[2] + r[2]]
    }
}

struct Change {
    id: i64,
    dim: usize,
    what: What,
    /// Read from the file, its columns not looked at yet.
    unread: bool,
    /// A save that may still be writing ended since its columns were written.
    saved: bool,
}

/// What a train let off that a crash may have lost.
enum Off {
    Mob(u128, Compound),
    Schedule(i64, create_engine::schedule::Schedule),
}

struct Waiting {
    dim: usize,
    pos: [i32; 3],
    off: Off,
    ticks: u8,
}

thread_local! {
    static ALL: RefCell<Vec<Change>> = const { RefCell::new(Vec::new()) };
    static WAITING: RefCell<Vec<Waiting>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn forget() {
    ALL.with_borrow_mut(Vec::clear);
    WAITING.with_borrow_mut(Vec::clear);
}

fn happened(lv: &mut ServerLevel<'_>, columns: Columns, what: What) {
    let (id, dim) = (kept::new_id(), lv.dim);
    with_world(|w| w.dims[dim].on_disk.changed(id, columns));
    ALL.with_borrow_mut(|l| {
        l.push(Change {
            id,
            dim,
            what,
            unread: false,
            saved: false,
        })
    });
    railway_data::mark_unsaved();
    railway_data::flush(lv);
}

/// A train took the blocks `cells`: on disk before any column without them.
pub(super) fn took(lv: &mut ServerLevel<'_>, cells: Vec<Cell>) {
    let columns = cells.iter().map(|(p, _)| column(*p)).collect();
    happened(lv, columns, What::Took(cells));
}

/// The train saved as `train` was taken apart at `station` into blocks in `columns`; `player` has
/// its schedule.
pub(super) fn gave_back(
    lv: &mut ServerLevel<'_>,
    train: Compound,
    lands: Vec<Landing>,
    columns: Columns,
    station: [i32; 3],
    player: Option<u128>,
) {
    let what = What::GaveBack(GaveBack {
        train,
        lands,
        station,
        player,
        dropped: false,
    });
    happened(lv, columns, what);
}

/// `player`'s own data is saved: a schedule they took is in it.
pub(super) fn player_saved(player: u128) -> bool {
    ALL.with_borrow_mut(|l| {
        let mut any = false;
        for c in l.iter_mut() {
            if let What::GaveBack(g) = &mut c.what
                && g.player == Some(player)
            {
                g.player = None;
                any |= g.train.remove(&saved::SCHEDULE.into()).is_some();
            }
        }
        any
    })
}

/// A world save starts, which writes the players first.
pub(super) fn save_starts() {
    let players: Vec<u128> = ALL.with_borrow(|l| {
        let gave = l.iter().filter_map(|c| match &c.what {
            What::GaveBack(g) => g.player,
            What::Took(_) => None,
        });
        gave.collect()
    });
    let mut any = false;
    for player in players {
        any |= player_saved(player);
    }
    if any {
        railway_data::mark_unsaved();
    }
}

/// A world save ended, whether or not `flushed` to the disk: the file forgets the changes whose
/// columns are on it, one save later when they may still be on their way.
pub(super) fn world_saved(lv: &mut ServerLevel<'_>, flushed: bool) {
    if flushed {
        let dropped: Vec<i64> = ALL.with_borrow(|l| {
            let dropped = |c: &&Change| matches!(&c.what, What::GaveBack(g) if g.dropped);
            l.iter().filter(dropped).map(|c| c.id).collect()
        });
        if !dropped.is_empty() {
            dropped.into_iter().for_each(forget_schedule);
            railway_data::flush(lv);
        }
    }
    let waits = WAITING.with_borrow(|w| !w.is_empty());
    let mut settled = Vec::new();
    ALL.with_borrow_mut(|l| {
        l.retain_mut(|c| {
            let written = || with_world(|w| w.dims[c.dim].on_disk.all_written(c.id));
            if c.unread || waits || written() != Some(true) {
                return true;
            }
            if flushed || c.saved {
                settled.push((c.dim, c.id));
                return false;
            }
            c.saved = true;
            true
        })
    });
    if settled.is_empty() {
        return;
    }
    railway_data::mark_unsaved();
    if railway_data::flush(lv) {
        with_world(|w| {
            for (dim, id) in settled {
                w.dims[dim].on_disk.settled(id);
            }
        });
    }
}

pub(super) fn to_nbt(lv: &ServerLevel<'_>, data: &mut Compound) {
    let list: Vec<Tag> = ALL.with_borrow(|l| {
        l.iter()
            .filter_map(|c| {
                let mut t = Compound::from([
                    (ID.into(), Tag::Long(c.id)),
                    (LEVEL.into(), Tag::String(level_id(c.dim)?.as_str().into())),
                ]);
                match &c.what {
                    What::Took(cells) => {
                        let named: Vec<_> = cells
                            .iter()
                            .filter_map(|(p, s)| Some((p, super::car_text(&*lv.host, *s)?)))
                            .collect();
                        let blocks = named.iter().flat_map(|(p, _)| **p).collect();
                        let states = named.iter().map(|(_, s)| Tag::String(s.as_str().into()));
                        t.insert(BLOCKS.into(), Tag::IntArray(blocks));
                        t.insert(STATES.into(), Tag::List(states.collect()));
                    }
                    What::GaveBack(g) => {
                        let lands = g.lands.iter();
                        let lands =
                            lands.flat_map(|l| [l.cell[0], l.cell[1], l.cell[2], l.quarter]);
                        t.insert(TRAIN.into(), Tag::Compound(g.train.clone()));
                        t.insert(LANDS.into(), Tag::IntArray(lands.collect()));
                        t.insert(STATION.into(), Tag::IntArray(g.station.to_vec()));
                    }
                }
                Some(Tag::Compound(t))
            })
            .collect()
    });
    if !list.is_empty() {
        data.insert(CHANGES.into(), Tag::List(list));
    }
}

fn read(lv: &ServerLevel<'_>, c: &Compound) -> Option<Change> {
    let ints = |key: &str| match c.get(&key.into()) {
        Some(Tag::IntArray(v)) => Some(v.as_slice()),
        _ => None,
    };
    let (Some(Tag::Long(id)), Some(Tag::String(level))) = (c.get(&ID.into()), c.get(&LEVEL.into()))
    else {
        return None;
    };
    let what = match c.get(&TRAIN.into()) {
        Some(Tag::Compound(train)) => What::GaveBack(GaveBack {
            train: train.clone(),
            lands: ints(LANDS)?
                .as_chunks::<4>()
                .0
                .iter()
                .map(|&[x, y, z, quarter]| Landing {
                    cell: [x, y, z],
                    quarter,
                })
                .collect(),
            station: ints(STATION)?.try_into().ok()?,
            player: None,
            dropped: false,
        }),
        _ => {
            let Some(Tag::List(states)) = c.get(&STATES.into()) else {
                return None;
            };
            let blocks = ints(BLOCKS)?.as_chunks::<3>().0;
            let cells = blocks.iter().zip(states).filter_map(|(p, s)| {
                let Tag::String(s) = s else { return None };
                Some((*p, super::car_of_text(&*lv.host, &s.to_string_lossy())?))
            });
            What::Took(cells.collect())
        }
    };
    Some(Change {
        id: *id,
        dim: level_index(&level.to_string_lossy())?,
        what,
        unread: true,
        saved: false,
    })
}

/// What the railway's file `data` says of them, for each level's next turn ([`put_right`]).
pub(super) fn from_nbt(lv: &ServerLevel<'_>, data: &Compound) {
    let Some(Tag::List(list)) = data.get(&CHANGES.into()) else {
        return;
    };
    for t in list {
        let Tag::Compound(c) = t else { continue };
        match read(lv, c) {
            Some(change) => ALL.with_borrow_mut(|l| l.push(change)),
            None => crate::create_log!("[create] skipped a damaged change of a train's blocks"),
        }
    }
}

/// As level `lv`'s turn begins: the columns of each change read from the file that were written
/// before it are brought up to it, in the order they happened.
pub(crate) fn put_right(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let next = || {
        ALL.with_borrow_mut(|l| {
            let c = l.iter_mut().find(|c| c.unread && c.dim == dim)?;
            c.unread = false;
            Some((c.id, c.what.clone()))
        })
    };
    while let Some((id, what)) = next() {
        let columns = match what {
            What::Took(cells) => take_again(lv, id, &cells),
            What::GaveBack(gave) => give_back_again(lv, id, &gave),
        };
        with_world(|w| w.dims[dim].on_disk.changed(id, columns.clone()));
        for c in columns {
            if !named(dim, id, c) {
                crate::glue::persist::rewrite(lv, c);
            }
        }
    }
    put_off_again(lv);
}

fn named(dim: usize, id: i64, column: [i32; 2]) -> bool {
    with_world(|w| w.dims[dim].on_disk.landed_in(column).contains(&id)) == Some(true)
}

/// Loads the columns of `cells`; which they are, and those that name change `id`.
fn read_columns(lv: &mut ServerLevel<'_>, id: i64, cells: &[Cell]) -> (Columns, Columns) {
    load_columns(lv, cells);
    let columns: Columns = cells.iter().map(|(p, _)| column(*p)).collect();
    for c in &columns {
        crate::glue::ensure_column_in(lv, *c);
    }
    crate::glue::load_entities(lv);
    let there = columns.iter().filter(|c| named(lv.dim, id, **c));
    let there = there.copied().collect();
    (columns, there)
}

/// What a train took goes from the columns that still have it, with all it holds: the train has
/// that. A cell with another block than the train took is left alone.
fn take_again(lv: &mut ServerLevel<'_>, id: i64, cells: &[Cell]) -> Columns {
    let (columns, there) = read_columns(lv, id, cells);
    let still: Vec<Cell> = cells
        .iter()
        .filter(|(p, s)| {
            let was = super::car_state(*s).map(|s| s.block());
            !there.contains(&column(*p)) && was.is_some_and(|b| same_block(lv, *p, b))
        })
        .copied()
        .collect();
    let Some(air) = preflight_cells(lv, still.iter().map(|(p, _)| *p)) else {
        return columns;
    };
    let Some(train) = with_world(|w| w.railway.next_id()) else {
        return columns;
    };
    let _ = cargo::carry(lv, train, 0, [0; 3], &still);
    super::remove_car_cells(lv, &still, air, &HashSet::new(), "a train's recovery");
    cargo::discard(train, 0);
    columns
}

fn same_block(lv: &ServerLevel<'_>, p: [i32; 3], block: crate::platform::BlockKey) -> bool {
    lv.block_state(p).is_some_and(|s| s.block() == block)
}

/// What a train gave back lands in the columns that don't have it yet, and whoever sat on it and
/// its schedule are looked for.
fn give_back_again(lv: &mut ServerLevel<'_>, id: i64, gave: &GaveBack) -> Columns {
    let dim = lv.dim;
    let data = Compound::from([(
        "trains".into(),
        Tag::List(vec![Tag::Compound(gave.train.clone())]),
    )]);
    let Some((mut t, riders, held)) = saved::trains_from_nbt(&*lv.host, dim, &data).pop() else {
        crate::create_log!("[create] skipped a damaged train that was taken apart");
        return Columns::new();
    };
    let Some(train) = with_world(|w| w.railway.next_id()) else {
        return Columns::new();
    };
    t.id = train;
    cargo::from_nbt(lv, train, held.as_ref());
    let cells: Vec<Cell> = assembly::landing_cells(&t, &gave.lands);
    let (columns, there) = read_columns(lv, id, &cells);
    for (c, (car, land)) in t.cars.iter_mut().zip(&gave.lands).enumerate() {
        car.retain(|(o, _)| !there.contains(&column(land.place(*o))));
        cargo::leave_out(train, c, |o| land.place(o), &there);
    }
    assembly::land(lv, &t, &gave.lands);
    let name = std::mem::take(&mut t.name);
    let place = create_engine::network::Place {
        dim,
        pos: gave.station,
    };
    if !name.is_empty() && !there.contains(&column(gave.station)) {
        with_world(|w| {
            w.railway.prev_train_names.entry(place).or_insert(name);
        });
        crate::glue::persist::mark_pos_unsaved(dim, gave.station);
    }
    mobs_wait(dim, riders, &gave.lands);
    if let Some(s) = t.schedule {
        let [x, y, z] = gave.station;
        wait(dim, [x, y + 1, z], Off::Schedule(id, s));
    }
    columns
}

fn wait(dim: usize, pos: [i32; 3], off: Off) {
    let ticks = 0;
    WAITING.with_borrow_mut(|w| {
        w.push(Waiting {
            dim,
            pos,
            off,
            ticks,
        })
    });
}

/// The mobs among `riders`, whose train was taken apart, are there where their seats landed once
/// that place ticks.
pub(super) fn mobs_wait(dim: usize, riders: Vec<riding::Rider>, lands: &[Landing]) {
    for (c, o, uuid, data) in riders {
        if let (Some(land), Some(data)) = (lands.get(usize::from(c)), data) {
            wait(dim, land.place(o), Off::Mob(uuid, data));
        }
    }
}

/// A mob or schedule let off by a train that was taken apart, not in the level: it wasn't on
/// disk, so it is put where it got off.
fn put_off_again(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let due: Vec<Waiting> = WAITING.with_borrow_mut(|l| {
        for w in l.iter_mut().filter(|w| w.dim == dim) {
            let ticking = lv.level.entity_ticking(&*lv.host, w.pos) == Some(true);
            w.ticks += u8::from(ticking);
        }
        let due = |w: &mut Waiting| w.dim == dim && w.ticks >= GRACE_TICKS;
        l.extract_if(.., due).collect()
    });
    for w in due {
        match w.off {
            Off::Mob(uuid, mut data) => {
                let there = lv.level.entity_by_uuid(&*lv.host, EntityUuid(uuid));
                if there.is_some() || riding::holds(uuid) {
                    continue;
                }
                let Some(Tag::String(kind)) = data.remove(&"id".into()) else {
                    continue;
                };
                let [x, y, z] = w.pos.map(f64::from);
                let at = [x + 0.5, y + 1.0, z + 0.5];
                let put = lv.level.summon(lv.host, &kind.to_string_lossy(), at, data);
                if !matches!(put, Ok(Some(_))) {
                    crate::create_log!("[create] a mob let off a train wasn't put back: {put:?}");
                }
            }
            Off::Schedule(id, s) => {
                let [x, y, z] = w.pos;
                if schedule_near(lv, w.pos) || assembly::station_takes(dim, [x, y - 1, z], &s) {
                    forget_schedule(id);
                } else {
                    conductor::drop_schedule(lv, w.pos, &s);
                    schedule_dropped(id);
                }
            }
        }
    }
}

/// Change `id`'s train no longer has a schedule to put back.
fn forget_schedule(id: i64) {
    let any = ALL.with_borrow_mut(|l| {
        let gave = l.iter_mut().find(|c| c.id == id).map(|c| &mut c.what);
        let Some(What::GaveBack(g)) = gave else {
            return false;
        };
        g.dropped = false;
        g.train.remove(&saved::SCHEDULE.into()).is_some()
    });
    if any {
        railway_data::mark_unsaved();
    }
}

fn schedule_dropped(id: i64) {
    ALL.with_borrow_mut(|l| {
        if let Some(What::GaveBack(g)) = l.iter_mut().find(|c| c.id == id).map(|c| &mut c.what) {
            g.dropped = true;
        }
    });
}

/// Whether a schedule lies around `pos`.
fn schedule_near(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    use crate::glue::names::Named as _;
    use crate::glue::owned::OwnedStack as _;
    let around = |by: f64| pos.map(|v| f64::from(v) + 0.5 + by);
    let near = crate::glue::logistics::items::items_in(lv, around(-4.0), around(4.0));
    near.into_iter().any(|e| {
        let stack = lv.host.item_entity(e).and_then(|i| i.stack(&*lv.host));
        stack.is_some_and(|s| s.item().name(&*lv.host) == "create:schedule")
    })
}

/// `player` left, their data saved.
pub(super) fn player_logged_out(host: &mut dyn ServerHost, player: u128) {
    if !player_saved(player) {
        return;
    }
    railway_data::mark_unsaved();
    if let Some(mut lv) = ServerLevel::new(host, "minecraft:overworld") {
        railway_data::flush(&mut lv);
    }
}

#[cfg(test)]
mod tests {
    use super::super::assembly::tests::{
        KEPT, PLACARD, SIGN, SIGN_AT, STATION, give_kept, kept, kept_rig, sign_text, take_kept,
    };
    use super::super::assembly::{assemble, disassemble};
    use super::super::riding::tests::uuid_ints;
    use super::super::test_server::{AIR, TestServer, VILLAGER, isolated_assembly};
    use super::*;
    use crate::glue::contraptions::actors;
    use crate::glue::world::{note_level, with_test_world};
    use create_engine::trains::Railway;

    /// The carriage stands over the edge of these.
    const FIRST: [i32; 2] = [0, 0];
    const SECOND: [i32; 2] = [1, 0];
    /// Of [`KEPT`], all in `SECOND`.
    const PLACARD_AT: [i32; 3] = [16, 66, 0];

    fn run(test: &str, body: fn(&mut TestServer)) {
        isolated_assembly(&format!("glue::trains::changes::tests::{test}"), || {
            let (mut s, world) = kept_rig();
            with_test_world(world, || {
                note_level(s.level().level, 0);
                let mut lv = s.level();
                give_kept(&mut lv);
                railway_data::mark_loaded();
                railway_data::mark_unsaved();
                assert!(railway_data::flush(&mut lv));
                body(&mut s);
            });
        });
    }

    /// The blocks as they are, with what they hold.
    type Shot = Vec<([i32; 3], String, Compound, Option<Compound>)>;

    fn cells() -> Vec<[i32; 3]> {
        let bogey = [[15, 65, 0], [15, 66, 0], SIGN_AT];
        bogey.into_iter().chain(KEPT.map(|k| k.0)).collect()
    }

    fn shot(s: &mut TestServer) -> Shot {
        let held = take_kept(&mut s.level());
        give_back_kept(s, &held);
        let of = |p| KEPT.iter().position(|k| k.0 == p);
        cells()
            .into_iter()
            .map(|p| {
                let name = s.level().block_name(p).unwrap();
                let data = s.entity_data.get(&p).cloned();
                (
                    p,
                    name,
                    data.unwrap_or_default(),
                    of(p).map(|i| held[i].clone()),
                )
            })
            .collect()
    }

    fn give_back_kept(s: &mut TestServer, held: &[Compound]) {
        for ((p, _, block), held) in KEPT.into_iter().zip(held) {
            for sub in crate::glue::SUBSYSTEMS {
                let turn = create_engine::contraption::Transform::NONE;
                sub.carry_in(&mut s.level(), p, block, held, turn);
            }
        }
    }

    /// The game dies with the blocks of `columns` on disk as they were in `then`, and what was
    /// written of each column in `disk`; the world is opened again.
    fn dies(s: &mut TestServer, then: &Shot, disk: &[([i32; 2], &Compound)]) {
        take_kept(&mut s.level());
        for (p, name, data, held) in then {
            let state = s.state(name);
            s.blocks.insert(*p, state);
            s.entity_data.remove(p);
            if name == SIGN {
                s.set_entity_data(*p, data.clone());
            }
            if let Some(i) = KEPT.iter().position(|k| k.0 == *p)
                && let Some(held) = held
            {
                let mut all = vec![Compound::new(); KEPT.len()];
                all[i] = held.clone();
                give_back_kept(s, &all);
            }
        }
        actors::retain_storage(0, |_| false);
        cargo::forget();
        riding::forget();
        forget();
        with_world(|w| {
            w.railway = Railway::default();
            w.dims[0].on_disk = Default::default();
        });
        railway_data::forget();
        s.dropped_items.clear();
        s.dropped.clear();
        for (chunk, data) in disk {
            crate::glue::forget_column(0, *chunk);
            kept::chunk_load(&mut s.level(), *chunk, data);
        }
        // The first save opens the railway as the world opens.
        assert!(railway_data::open(&mut s.level()));
        save_starts();
        put_right(&mut s.level());
    }

    fn trains() -> usize {
        with_world(|w| w.railway.trains.len()).unwrap()
    }

    /// The game writes column `chunk`; what of ours is on disk then.
    fn write(chunk: [i32; 2]) -> Compound {
        let mut data = Compound::new();
        if let Some(change) = kept::written(0, chunk) {
            change(&mut data);
        }
        data
    }

    /// Nothing of it lies about or was made twice.
    fn nothing_dropped(s: &TestServer) {
        assert!(s.dropped.is_empty() && s.dropped_items.is_empty());
    }

    fn holds_all(s: &mut TestServer) {
        for (i, (p, name, _)) in KEPT.into_iter().enumerate() {
            assert_eq!(s.level().block_name(p).as_deref(), Some(name));
            let held = take_kept(&mut s.level());
            assert_eq!(held[i], kept(i), "{name}");
            give_back_kept(s, &held);
        }
        assert_eq!(s.entity_data[&SIGN_AT], sign_text());
    }

    /// Neither column was written since the train took its blocks: they go, the train has all of
    /// it.
    #[test]
    fn a_train_assembled_before_a_crash_is_there_once() {
        run("a_train_assembled_before_a_crash_is_there_once", |s| {
            let before = shot(s);
            assert!(assemble(&mut s.level(), STATION));
            for _ in 0..2 {
                dies(s, &before, &[]);
                assert_eq!(trains(), 1);
                for p in cells() {
                    assert_eq!(s.level().block_name(p).as_deref(), Some(AIR), "{p:?}");
                }
                nothing_dropped(s);
            }
            assert!(disassemble(&mut s.level(), STATION, None));
            holds_all(s);
            nothing_dropped(s);
        });
    }

    /// One column was written without the train's blocks, and another of the same kind stands
    /// where one was: only the other column's go.
    #[test]
    fn a_column_written_since_the_assembly_is_left_alone() {
        run("a_column_written_since_the_assembly_is_left_alone", |s| {
            let before = shot(s);
            assert!(assemble(&mut s.level(), STATION));
            let first = write(SECOND);
            assert!(!first.is_empty());
            dies(s, &before, &[(SECOND, &first)]);
            for p in cells() {
                let there = column(p) == SECOND;
                let gone = s.level().block_name(p).as_deref() == Some(AIR);
                assert_eq!(gone, !there, "{p:?}");
            }
            assert_eq!(take_kept(&mut s.level())[0], kept(0));
        });
    }

    /// A block that isn't the one the train took stays.
    #[test]
    fn another_block_in_the_place_of_one_a_train_took_stays() {
        run(
            "another_block_in_the_place_of_one_a_train_took_stays",
            |s| {
                let mut before = shot(s);
                assert!(assemble(&mut s.level(), STATION));
                for b in &mut before {
                    if b.0 == SIGN_AT {
                        (b.1, b.2) = (PLACARD.into(), Compound::new());
                    }
                }
                dies(s, &before, &[]);
                assert_eq!(s.level().block_name(SIGN_AT).as_deref(), Some(PLACARD));
                assert_eq!(s.level().block_name(PLACARD_AT).as_deref(), Some(AIR));
            },
        );
    }

    /// Taken apart, neither column written: its blocks are put back, with what they held; where
    /// one was written, what is in it isn't put there twice.
    #[test]
    fn a_train_taken_apart_before_a_crash_is_there_once() {
        run("a_train_taken_apart_before_a_crash_is_there_once", |s| {
            assert!(assemble(&mut s.level(), STATION));
            for chunk in [FIRST, SECOND] {
                write(chunk);
            }
            world_saved(&mut s.level(), true);
            assert!(ALL.with_borrow(Vec::is_empty));
            let empty = shot(s);
            assert!(disassemble(&mut s.level(), STATION, None));
            let after = shot(s);
            for _ in 0..2 {
                dies(s, &empty, &[]);
                assert_eq!(trains(), 0);
                holds_all(s);
                nothing_dropped(s);
            }
            for (there, on_disk) in [(FIRST, 3), (SECOND, 3)] {
                let named = write(there);
                let mixed: Shot = after
                    .iter()
                    .zip(&empty)
                    .map(|(a, e)| if column(a.0) == there { a } else { e }.clone())
                    .collect();
                assert_eq!(mixed.iter().filter(|c| c.1 != AIR).count(), on_disk);
                dies(s, &mixed, &[(there, &named)]);
                holds_all(s);
                nothing_dropped(s);
            }
            // What was changed in a column written since stays so.
            let named = write(SECOND);
            let mut mined = after.clone();
            for c in &mut mined {
                if c.0 == PLACARD_AT || column(c.0) == FIRST {
                    (c.1, c.2, c.3) = (AIR.into(), Compound::new(), None);
                }
            }
            dies(s, &mined, &[(SECOND, &named)]);
            assert_eq!(s.level().block_name(PLACARD_AT).as_deref(), Some(AIR));
            assert_eq!(s.level().block_name(SIGN_AT).as_deref(), Some(SIGN));
        });
    }

    /// Assembled, taken apart and assembled again before anything was written.
    #[test]
    fn changes_of_the_same_blocks_are_made_again_in_order() {
        run("changes_of_the_same_blocks_are_made_again_in_order", |s| {
            let before = shot(s);
            assert!(assemble(&mut s.level(), STATION));
            let middle = shot(s);
            assert!(disassemble(&mut s.level(), STATION, None));
            for on_disk in [&before, &middle] {
                dies(s, on_disk, &[]);
                assert_eq!(trains(), 0);
                holds_all(s);
                nothing_dropped(s);
            }
            with_world(|w| {
                let place = create_engine::network::Place {
                    dim: 0,
                    pos: STATION,
                };
                w.railway.assembling.insert(place, [1, 0, 0])
            });
            assert!(assemble(&mut s.level(), STATION));
            for on_disk in [&before, &middle] {
                dies(s, on_disk, &[]);
                assert_eq!(trains(), 1);
                assert!(
                    cells()
                        .iter()
                        .all(|p| s.level().block_name(*p).as_deref() == Some(AIR))
                );
                nothing_dropped(s);
            }
        });
    }

    /// A driver put away with its carriage, which doesn't tick, when the train is taken apart.
    #[test]
    fn a_waiting_driver_is_where_its_seat_landed() {
        run("a_waiting_driver_is_where_its_seat_landed", |s| {
            assert!(assemble(&mut s.level(), STATION));
            let id = with_world(|w| w.railway.trains[0].id).unwrap();
            let data = Compound::from([
                ("id".into(), Tag::String(VILLAGER.into())),
                ("UUID".into(), uuid_ints(99)),
            ]);
            riding::riders_loaded(0, id, vec![(0, [0, 1, 0], 99, Some(data))]);
            s.not_ticking.insert(FIRST);
            assert!(disassemble(&mut s.level(), STATION, None));
            let ticks = |s: &mut TestServer| {
                for _ in 0..2 * GRACE_TICKS {
                    riding::tick(&mut s.level());
                    put_right(&mut s.level());
                }
            };
            ticks(s);
            assert_eq!(s.mobs_of(99), 0);
            s.not_ticking.clear();
            ticks(s);
            assert_eq!(s.mobs_of(99), 1);
            assert_eq!(riding::riders_of(id), []);
        });
    }

    fn schedules_waiting() -> usize {
        let schedule = |w: &&Waiting| matches!(w.off, Off::Schedule(..));
        WAITING.with_borrow(|w| w.iter().filter(schedule).count())
    }

    /// A schedule given to a player as the train was taken apart drops again after a crash, and
    /// not once a save wrote the player with it.
    #[test]
    fn a_schedule_given_to_a_player_drops_again_unless_they_were_saved_with_it() {
        let test = "a_schedule_given_to_a_player_drops_again_unless_they_were_saved_with_it";
        run(test, |s| {
            s.join(7);
            for saved in [false, true] {
                let place = create_engine::network::Place {
                    dim: 0,
                    pos: STATION,
                };
                with_world(|w| w.railway.assembling.insert(place, [1, 0, 0]));
                assert!(assemble(&mut s.level(), STATION));
                let schedule = create_engine::schedule::Schedule {
                    entries: Vec::new(),
                    cyclic: true,
                    saved_progress: 0,
                };
                with_world(|w| w.railway.trains[0].schedule = Some(schedule));
                let player = s.level().host.player(7);
                assert!(disassemble(&mut s.level(), STATION, player));
                if saved {
                    save_starts();
                    railway_data::flush(&mut s.level());
                }
                let after = shot(s);
                dies(s, &after, &[]);
                assert_eq!(schedules_waiting(), usize::from(!saved), "saved: {saved}");
                forget();
            }
        });
    }

    /// A schedule put back after a crash is put back once, however often the game dies after:
    /// the station takes it as the file forgets it, or, beside a station that has one, it lies
    /// there until a flushed save has it.
    #[test]
    fn a_schedule_put_back_after_a_crash_is_not_put_back_again() {
        let test = "a_schedule_put_back_after_a_crash_is_not_put_back_again";
        run(test, |s| {
            s.join(7);
            let place = create_engine::network::Place {
                dim: 0,
                pos: STATION,
            };
            let schedule = create_engine::schedule::Schedule {
                entries: Vec::new(),
                cyclic: true,
                saved_progress: 0,
            };
            for had_one in [false, true] {
                with_world(|w| w.railway.assembling.insert(place, [1, 0, 0]));
                assert!(assemble(&mut s.level(), STATION));
                with_world(|w| w.railway.trains[0].schedule = Some(schedule.clone()));
                if had_one {
                    with_world(|w| w.railway.auto_schedules.insert(place, schedule.clone()));
                }
                let player = s.level().host.player(7);
                assert!(disassemble(&mut s.level(), STATION, player));
                let after = shot(s);
                dies(s, &after, &[]);
                assert_eq!(schedules_waiting(), 1, "had one: {had_one}");
                for _ in 0..GRACE_TICKS {
                    put_off_again(&mut s.level());
                }
                let dropped = s.dropped.len();
                assert_eq!(dropped, usize::from(had_one), "had one: {had_one}");
                let held = || with_world(|w| w.railway.auto_schedules.contains_key(&place));
                assert_eq!(held(), Some(true));
                // A save that may still be writing, then the game dies again.
                save_starts();
                railway_data::flush(&mut s.level());
                world_saved(&mut s.level(), false);
                let after = shot(s);
                dies(s, &after, &[]);
                assert_eq!(held(), Some(true), "had one: {had_one}");
                assert_eq!(
                    schedules_waiting(),
                    usize::from(had_one),
                    "had one: {had_one}"
                );
                if had_one {
                    // Not on disk yet, so it drops again, and a flushed save has it.
                    for _ in 0..GRACE_TICKS {
                        put_off_again(&mut s.level());
                    }
                    assert_eq!(s.dropped.len(), 1);
                    world_saved(&mut s.level(), true);
                    let after = shot(s);
                    dies(s, &after, &[]);
                    assert_eq!(schedules_waiting(), 0);
                }
                with_world(|w| w.railway.auto_schedules.clear());
                railway_data::mark_unsaved();
                railway_data::flush(&mut s.level());
                forget();
            }
        });
    }

    /// The level's turn, through the mod's hooks, brings its columns up to what the file says.
    #[test]
    fn a_level_s_turn_puts_right_what_the_file_says() {
        let test = "glue::trains::changes::tests::a_level_s_turn_puts_right_what_the_file_says";
        isolated_assembly(test, || {
            let (mut s, world) = TestServer::with_create(&[], &[]);
            with_test_world(world, || {
                let change = Change {
                    id: 1,
                    dim: 0,
                    what: What::Took(Vec::new()),
                    unread: true,
                    saved: false,
                };
                ALL.with_borrow_mut(|l| l.push(change));
                s.server_tick(true, &["minecraft:overworld"]);
                assert!(ALL.with_borrow(|l| !l[0].unread));
                forget();
            });
        });
    }

    fn changes_in_file(s: &mut TestServer) -> usize {
        forget();
        railway_data::forget();
        with_world(|w| w.railway = Railway::default());
        riding::forget();
        assert!(railway_data::open(&mut s.level()));
        ALL.with_borrow(Vec::len)
    }

    /// The file lets go of a change once a save that wrote its columns is on disk, or the next
    /// one is over.
    #[test]
    fn the_file_forgets_a_change_once_its_columns_are_on_disk() {
        run(
            "the_file_forgets_a_change_once_its_columns_are_on_disk",
            |s| settles(s, true),
        );
    }

    #[test]
    fn a_save_that_may_still_be_writing_keeps_a_change_for_one_more() {
        let test = "a_save_that_may_still_be_writing_keeps_a_change_for_one_more";
        run(test, |s| settles(s, false));
    }

    fn settles(s: &mut TestServer, flushed: bool) {
        assert!(assemble(&mut s.level(), STATION));
        write(FIRST);
        for _ in 0..3 {
            world_saved(&mut s.level(), flushed);
            assert_eq!(ALL.with_borrow(Vec::len), 1, "a column isn't written");
        }
        write(SECOND);
        world_saved(&mut s.level(), flushed);
        assert_eq!(ALL.with_borrow(Vec::is_empty), flushed);
        world_saved(&mut s.level(), flushed);
        assert!(ALL.with_borrow(Vec::is_empty));
        assert_eq!(write(FIRST), Compound::new());
        assert_eq!(changes_in_file(s), 0);
    }
}
