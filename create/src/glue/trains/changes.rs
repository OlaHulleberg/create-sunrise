//! Blocks a train took from the world as it was assembled, or gave back as it was taken apart.
//! The game writes a column when it likes and the railway's file is written apart from it, so
//! either can be on disk without the other after a crash: the blocks nowhere, or in both. The
//! file is written with the change as it happens, before any column can be, and holds it until
//! the world on disk has all of it (`create_engine::train_changes`); the columns name it
//! (`contraptions::kept`). Once a world opens, a column that doesn't name it is as it was before:
//! what the train took goes from it, what it gave back is put there, and what it let off that no
//! save can have written is put back. Java's `RailwaySavedData` is only written with a full save,
//! so it can lose or double a train then.

use super::super::server::ServerLevel;
use super::super::world::{level_id, level_index, with_world};
use super::riding::Rider;
use super::{assembly, cargo, conductor, railway_data, riding, saved};
use crate::glue::contraptions::{kept, load_columns, preflight_cells};
use crate::glue::owned::OwnedInventory as _;
use crate::platform::{Compound, EntityRef, EntityUuid, ServerHost, Tag};
use create_engine::kept::column;
use create_engine::schedule::Schedule;
use create_engine::train_changes::{Changes, Off as Thing};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};

type Cell = ([i32; 3], u32);
type Columns = BTreeSet<[i32; 2]>;

/// The file's key for them, in the order they happened.
const CHANGES: &str = "changes";
/// The file's key for changes let go of that columns may still name.
const UNNAMED: &str = "unnamed";
const ID: &str = "id";
const LEVEL: &str = "level";
const BLOCKS: &str = "blocks";
const STATES: &str = "states";
const TRAIN: &str = "train";
const LANDS: &str = "lands";
const STATION: &str = "station";
const COLUMNS: &str = "columns";

/// Ticks a mob or a schedule let off is looked for before it is put back: the game adds a
/// chunk's entities a little after the chunk.
const GRACE_TICKS: u8 = 40;

/// Ticks from when a chunk's entities left the level until they are taken to be on disk: the game
/// tells of it as it queues them to be written, and one in the file too long is the smaller harm.
const WRITTEN_TICKS: u16 = 600;

#[derive(Clone)]
enum What {
    /// The blocks a train took.
    Took(Vec<Cell>),
    GaveBack(GaveBack),
}

/// A train taken apart.
#[derive(Clone)]
struct GaveBack {
    /// As it was before, as the file keeps a train, without its riders; its schedule until that
    /// is on disk elsewhere.
    train: Compound,
    /// The mobs that sat on it, until each is on disk.
    riders: Vec<Rider>,
    lands: Vec<Landing>,
    station: [i32; 3],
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
}

/// What a train let off that only the file has.
enum Off {
    Mob(u128, Compound),
    Schedule(Schedule),
}

struct Waiting {
    /// The change whose record has it, if any.
    change: Option<i64>,
    dim: usize,
    pos: [i32; 3],
    off: Off,
    ticks: u8,
    /// The game didn't take it: logged once.
    refused: bool,
}

thread_local! {
    static ALL: RefCell<Vec<Change>> = const { RefCell::new(Vec::new()) };
    static LEDGER: RefCell<Changes> = RefCell::new(Changes::default());
    static WAITING: RefCell<Vec<Waiting>> = const { RefCell::new(Vec::new()) };
    /// Changes let go of, which their columns name until the file is written without them.
    static SETTLING: RefCell<Vec<(usize, i64)>> = const { RefCell::new(Vec::new()) };
    /// Where the mobs and schedule items let off were last, until they are on disk.
    static LOOSE: RefCell<Vec<Loose>> = const { RefCell::new(Vec::new()) };
    /// Ticks until the file, which couldn't be written, is tried again.
    static AGAIN: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

/// A mob or a schedule item of a change that is in the level, until it is on disk.
struct Loose {
    id: i64,
    thing: Thing,
    entity: u128,
    /// Its level and chunk.
    at: (usize, [i32; 2]),
    /// Ticks until it is on disk, once its chunk unloaded with it.
    unloaded: Option<u16>,
    /// It left the world some other way than with its chunk.
    gone: bool,
}

pub(super) fn forget() {
    ALL.with_borrow_mut(Vec::clear);
    LEDGER.with_borrow_mut(|l| *l = Changes::default());
    WAITING.with_borrow_mut(Vec::clear);
    SETTLING.with_borrow_mut(Vec::clear);
    LOOSE.with_borrow_mut(Vec::clear);
    AGAIN.set(0);
}

fn dim_of(id: i64) -> Option<usize> {
    ALL.with_borrow(|l| l.iter().find(|c| c.id == id).map(|c| c.dim))
}

/// A change of level `lv` to the blocks of `columns`, for the file to hold.
fn happened(lv: &ServerLevel<'_>, columns: Columns, what: What) -> i64 {
    let (id, dim) = (kept::new_id(), lv.dim);
    crate::glue::contraptions::log::name_train(dim, columns.iter().copied(), id);
    with_world(|w| w.dims[dim].on_disk.changed(id, columns));
    ALL.with_borrow_mut(|l| l.push(Change { id, dim, what }));
    LEDGER.with_borrow_mut(|l| l.happened(id, false));
    id
}

/// The file is written with what changed, before any column can be.
fn write_now(lv: &mut ServerLevel<'_>) {
    railway_data::mark_unsaved();
    let written = railway_data::flush_change(lv);
    AGAIN.set(if written { 0 } else { GRACE_TICKS });
}

/// A write that failed is tried again a little later, not only at the next save.
fn write_again(lv: &mut ServerLevel<'_>) {
    let left = AGAIN.get();
    if left == 0 || lv.dimension != "minecraft:overworld" {
        return;
    }
    AGAIN.set(left - 1);
    if left == 1 {
        write_now(lv);
    }
}

/// `thing` of change `id` is in level `dim` as `entity`, in the chunk of `pos`.
fn is_out(dim: usize, id: i64, thing: Thing, entity: u128, pos: [i32; 3]) {
    LEDGER.with_borrow_mut(|l| l.out(id, thing));
    let at = (dim, column(pos));
    LOOSE.with_borrow_mut(|l| {
        l.retain(|o| (o.id, o.thing) != (id, thing));
        l.push(Loose {
            id,
            thing,
            entity,
            at,
            unloaded: None,
            gone: false,
        });
    });
}

/// Follows what is loose in level `lv`, and forgets what a chunk took to the disk.
fn follow(lv: &mut ServerLevel<'_>) {
    if LOOSE.with_borrow(Vec::is_empty) {
        return;
    }
    let counts = lv.dimension == "minecraft:overworld";
    let mut written = Vec::new();
    LOOSE.with_borrow_mut(|l| {
        l.retain(|o| LEDGER.with_borrow(|c| c.is_out(o.id, o.thing)));
        for o in l.iter_mut() {
            let entity = lv.level.entity_by_uuid(&*lv.host, EntityUuid(o.entity));
            let here = entity.filter(|e| e.level(&*lv.host) == Some(lv.level));
            if let Some(p) = here.and_then(|e| e.position(&*lv.host)) {
                o.gone = false;
                o.at = (lv.dim, column(p.map(|v| v.floor() as i32)));
            }
            let [x, z] = o.at.1.map(|v| v * 16);
            if o.unloaded.is_none()
                && o.at.0 == lv.dim
                && lv.level.entity_ticking(&*lv.host, [x, 0, z]) == Some(true)
                && !riding::loaded_anywhere(&*lv.host, o.entity)
            {
                // It went while its chunk stayed: that chunk's unload says nothing of it.
                o.gone = true;
            }
            let Some(left) = o.unloaded.as_mut().filter(|_| counts) else {
                continue;
            };
            *left -= 1;
            if riding::holds(o.entity) || riding::loaded_anywhere(&*lv.host, o.entity) {
                o.unloaded = None;
            } else if *left == 0 {
                written.push((o.id, o.thing));
            }
        }
    });
    let mut any = false;
    for (id, thing) in written {
        any |= LEDGER.with_borrow_mut(|l| l.on_disk(id, thing)) && strip(id, thing);
    }
    if any {
        write_now(lv);
    }
}

/// The entities of `chunk` in level `dim` left the world, to be written with it: those let off a
/// train that were last seen there and aren't in a level any more go with it.
pub(super) fn entities_unloaded(dim: usize, chunk: [i32; 2]) {
    LOOSE.with_borrow_mut(|l| {
        for o in l.iter_mut().filter(|o| o.at == (dim, chunk) && !o.gone) {
            o.unloaded = Some(WRITTEN_TICKS);
        }
    });
}

/// A tick in which the game doesn't tick level `lv`.
pub(super) fn idle_tick(lv: &mut ServerLevel<'_>) {
    follow(lv);
    write_again(lv);
}

/// `player` picked up the item entity `item`: a schedule let off a train is written with them.
pub(super) fn picked_up(host: &mut dyn ServerHost, player: u128, item: EntityRef) {
    if LOOSE.with_borrow(Vec::is_empty) {
        return;
    }
    let Some(uuid) = item.uuid(host) else { return };
    let id = LOOSE.with_borrow(|l| {
        let it = l.iter().find(|o| o.entity == uuid);
        it.filter(|o| o.thing == Thing::Schedule).map(|o| o.id)
    });
    if let Some(id) = id
        && LEDGER.with_borrow(|l| l.is_out(id, Thing::Schedule))
    {
        LEDGER.with_borrow_mut(|l| l.given(id, player));
    }
}

fn write_overworld(host: &mut dyn ServerHost) {
    if let Some(mut lv) = ServerLevel::new(host, "minecraft:overworld") {
        write_now(&mut lv);
    }
}

/// A train took the blocks `cells`: on disk before any column without them.
pub(super) fn took(lv: &mut ServerLevel<'_>, cells: Vec<Cell>) {
    let columns = cells.iter().map(|(p, _)| column(*p)).collect();
    happened(lv, columns, What::Took(cells));
    write_now(lv);
}

/// The train saved as `train` was taken apart at `station` into blocks in `columns`. Its schedule
/// went to a player, else lies in the level as an item entity (`schedule`); of its riders, those `waiting` aren't in the level
/// yet, and are put there where their seats landed once that place ticks.
pub(super) fn gave_back(
    lv: &mut ServerLevel<'_>,
    mut train: Compound,
    lands: Vec<Landing>,
    columns: Columns,
    station: [i32; 3],
    (player, lies): (Option<u128>, Option<u128>),
    waiting: Vec<Rider>,
) {
    let riders: Vec<Rider> = saved::riders_from_nbt(&train)
        .into_iter()
        .filter(|r| r.3.is_some())
        .collect();
    saved::riders_to_nbt(&mut train, &[]);
    let schedule = train.contains_key(&saved::SCHEDULE.into());
    let mobs: Vec<u128> = riders.iter().map(|r| r.2).collect();
    let seats: Vec<(u128, [i32; 3])> = riders
        .iter()
        .filter_map(|r| Some((r.2, lands.get(usize::from(r.0))?.place(r.1))))
        .collect();
    let what = What::GaveBack(GaveBack {
        train,
        riders,
        lands: lands.clone(),
        station,
    });
    let id = happened(lv, columns, what);
    let (waits, unrecorded): (Vec<Rider>, Vec<Rider>) = waiting
        .into_iter()
        .filter(|r| r.3.is_some())
        .partition(|r| mobs.contains(&r.2));
    LEDGER.with_borrow_mut(|l| {
        for mob in mobs {
            match waits.iter().any(|r| r.2 == mob) {
                true => l.waits(id, Thing::Mob(mob)),
                false => l.out(id, Thing::Mob(mob)),
            }
        }
        match (schedule, player) {
            (false, _) => {}
            (true, Some(player)) => l.given(id, player),
            (true, None) => l.out(id, Thing::Schedule),
        }
    });
    for (mob, seat) in seats {
        if LEDGER.with_borrow(|l| l.is_out(id, Thing::Mob(mob))) {
            is_out(lv.dim, id, Thing::Mob(mob), mob, seat);
        }
    }
    if let Some(item) = lies {
        is_out(lv.dim, id, Thing::Schedule, item, station);
    }
    mobs_wait(lv.dim, waits, &lands, Some(id));
    mobs_wait(lv.dim, unrecorded, &lands, None);
    write_now(lv);
}

/// What change `id` let off is on disk elsewhere: the file forgets it. Whether it had it.
fn strip(id: i64, thing: Thing) -> bool {
    ALL.with_borrow_mut(|l| {
        let gave = l.iter_mut().find(|c| c.id == id).map(|c| &mut c.what);
        let Some(What::GaveBack(g)) = gave else {
            return false;
        };
        match thing {
            Thing::Mob(uuid) => {
                let before = g.riders.len();
                g.riders.retain(|r| r.2 != uuid);
                g.riders.len() < before
            }
            Thing::Schedule => g.train.remove(&saved::SCHEDULE.into()).is_some(),
        }
    })
}

/// `thing` of `change` has a copy on disk, or never will: the file forgets it.
fn resolved(change: Option<i64>, thing: Thing) {
    let Some(id) = change else { return };
    if LEDGER.with_borrow_mut(|l| l.on_disk(id, thing)) && strip(id, thing) {
        railway_data::mark_unsaved();
    }
}

/// The game is about to write the players, or the `one` who leaves: a schedule each was given goes
/// with them if they still hold it, else it is in the world by now.
pub(super) fn players_save(host: &dyn ServerHost, one: Option<u128>) {
    let mut given = LEDGER.with_borrow(Changes::given_to);
    given.retain(|(_, p)| one.is_none_or(|one| one == *p));
    let players: BTreeSet<u128> = given.iter().map(|g| g.1).collect();
    for uuid in players {
        let Some(player) = host.player(uuid) else {
            continue;
        };
        let mut held: Vec<Schedule> = player
            .inventory_slots(host)
            .unwrap_or_default()
            .iter()
            .filter_map(|(_, stack)| {
                let schedule = super::schedule_screen::schedule_of(stack)?;
                Some(std::iter::repeat_n(schedule, stack.count() as usize))
            })
            .flatten()
            .collect();
        for (id, _) in given.iter().filter(|g| g.1 == uuid) {
            let kept = schedule_kept(*id);
            let of = |s: &Schedule| kept.as_ref().is_some_and(|k| same_schedule(k, s));
            let held = held.iter().position(of).map(|i| held.swap_remove(i));
            LEDGER.with_borrow_mut(|l| l.player_saves(*id, uuid, held.is_some()));
        }
    }
}

/// `player`'s own data was written: a schedule they held is in it, and the file forgets it.
pub(super) fn player_saved(host: &mut dyn ServerHost, player: u128) {
    let had = LEDGER.with_borrow_mut(|l| l.player_saved(player));
    let mut any = false;
    for id in had {
        any |= strip(id, Thing::Schedule);
    }
    if any {
        write_overworld(host);
    }
}

/// The schedule the train of change `id` had, while the file has it.
fn schedule_kept(id: i64) -> Option<Schedule> {
    ALL.with_borrow(|l| {
        let change = l.iter().find(|c| c.id == id)?;
        let What::GaveBack(g) = &change.what else {
            return None;
        };
        match g.train.get(&saved::SCHEDULE.into())? {
            Tag::Compound(s) => Some(saved::schedule_from_nbt(s)),
            _ => None,
        }
    })
}

/// The same schedule, its progress aside.
fn same_schedule(a: &Schedule, b: &Schedule) -> bool {
    a.entries == b.entries && a.cyclic == b.cyclic
}

/// A world save ended, whether or not `flushed` to the disk: the file forgets what was let off
/// into the level, which the save wrote, and the changes the world on disk has all of.
pub(super) fn world_saved(lv: &mut ServerLevel<'_>, flushed: bool) {
    let written = |id: i64| {
        let dim = dim_of(id);
        dim.and_then(|d| with_world(|w| w.dims[d].on_disk.all_written(id))) == Some(true)
    };
    let forget = LEDGER.with_borrow_mut(|l| l.saved(flushed, written));
    let mut any = false;
    for (id, thing) in forget.off {
        any |= strip(id, thing);
    }
    let settled: Vec<(usize, i64)> = ALL.with_borrow_mut(|l| {
        let gone = |c: &mut Change| forget.settled.contains(&c.id);
        l.extract_if(.., gone).map(|c| (c.dim, c.id)).collect()
    });
    if !settled.is_empty() {
        SETTLING.with_borrow_mut(|s| s.extend(settled));
        any = true;
    }
    if any {
        write_now(lv);
    }
}

/// The file was written: the changes it let go of are no longer named by their columns. It has
/// the columns that still do.
pub(super) fn file_written(lv: &mut ServerLevel<'_>) {
    let settling = SETTLING.with_borrow_mut(std::mem::take);
    if settling.is_empty() {
        return;
    }
    for (dim, id) in settling {
        let columns = with_world(|w| w.dims[dim].on_disk.settled(id)).unwrap_or_default();
        rewrite(lv, dim, &columns);
    }
}

/// Has the game write `columns` of level `dim` again.
fn rewrite(lv: &mut ServerLevel<'_>, dim: usize, columns: &[[i32; 2]]) {
    if columns.is_empty() {
        return;
    }
    let Some(id) = level_id(dim) else { return };
    if let Some(mut there) = ServerLevel::new(&mut *lv.host, &id) {
        for c in columns {
            crate::glue::persist::rewrite(&mut there, *c);
        }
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
                        saved::riders_to_nbt(&mut t, &g.riders);
                    }
                }
                Some(Tag::Compound(t))
            })
            .collect()
    });
    if !list.is_empty() {
        data.insert(CHANGES.into(), Tag::List(list));
    }
    let dims = with_world(|w| w.dims.len()).unwrap_or(0);
    let mut unnamed = Vec::new();
    for dim in 0..dims {
        let Some(level) = level_id(dim) else { continue };
        let settling: Vec<i64> = SETTLING.with_borrow(|s| {
            let here = s.iter().filter(|(d, _)| *d == dim);
            here.map(|(_, id)| *id).collect()
        });
        let gone = with_world(|w| {
            let disk = &w.dims[dim].on_disk;
            let let_go = settling.iter().map(|id| (*id, disk.columns_of(*id)));
            let gone = disk.gone().iter();
            let gone = gone.map(|(id, columns)| (*id, columns.iter().copied().collect()));
            gone.chain(let_go).collect::<Vec<_>>()
        });
        for (id, columns) in gone.unwrap_or_default() {
            let columns = columns.into_iter().flatten().collect();
            unnamed.push(Tag::Compound(Compound::from([
                (ID.into(), Tag::Long(id)),
                (LEVEL.into(), Tag::String(level.as_str().into())),
                (COLUMNS.into(), Tag::IntArray(columns)),
            ])));
        }
    }
    if !unnamed.is_empty() {
        data.insert(UNNAMED.into(), Tag::List(unnamed));
    }
}

fn ints<'a>(c: &'a Compound, key: &str) -> Option<&'a [i32]> {
    match c.get(&key.into()) {
        Some(Tag::IntArray(v)) => Some(v.as_slice()),
        _ => None,
    }
}

fn id_and_level(c: &Compound) -> Option<(i64, usize)> {
    let (Some(Tag::Long(id)), Some(Tag::String(level))) = (c.get(&ID.into()), c.get(&LEVEL.into()))
    else {
        return None;
    };
    Some((*id, level_index(&level.to_string_lossy())?))
}

fn read(lv: &ServerLevel<'_>, c: &Compound) -> Option<Change> {
    let (id, dim) = id_and_level(c)?;
    let what = match c.get(&TRAIN.into()) {
        Some(Tag::Compound(train)) => What::GaveBack(GaveBack {
            train: train.clone(),
            riders: saved::riders_from_nbt(c),
            lands: ints(c, LANDS)?
                .as_chunks::<4>()
                .0
                .iter()
                .map(|&[x, y, z, quarter]| Landing {
                    cell: [x, y, z],
                    quarter,
                })
                .collect(),
            station: ints(c, STATION)?.try_into().ok()?,
        }),
        _ => {
            let Some(Tag::List(states)) = c.get(&STATES.into()) else {
                return None;
            };
            let blocks = ints(c, BLOCKS)?.as_chunks::<3>().0;
            let cells = blocks.iter().zip(states).filter_map(|(p, s)| {
                let Tag::String(s) = s else { return None };
                Some((*p, super::car_of_text(&*lv.host, &s.to_string_lossy())?))
            });
            What::Took(cells.collect())
        }
    };
    Some(Change { id, dim, what })
}

/// What the railway's file `data` says of them, for each level's next turn ([`put_right`]).
pub(super) fn from_nbt(lv: &mut ServerLevel<'_>, data: &Compound) {
    if let Some(Tag::List(list)) = data.get(&CHANGES.into()) {
        for t in list {
            let Tag::Compound(c) = t else { continue };
            let Some(change) = read(lv, c) else {
                crate::create_log!("[create] skipped a damaged change of a train's blocks");
                continue;
            };
            kept::known(change.id);
            LEDGER.with_borrow_mut(|l| l.happened(change.id, true));
            ALL.with_borrow_mut(|l| l.push(change));
        }
    }
    let Some(Tag::List(list)) = data.get(&UNNAMED.into()) else {
        return;
    };
    for t in list {
        let Tag::Compound(c) = t else { continue };
        let (Some((id, dim)), Some(columns)) = (id_and_level(c), ints(c, COLUMNS)) else {
            continue;
        };
        let columns = columns.as_chunks::<2>().0.iter().copied().collect();
        let again = with_world(|w| w.dims[dim].on_disk.read_gone(id, columns));
        rewrite(lv, dim, &again.unwrap_or_default());
    }
}

/// As level `lv`'s turn begins: the columns of each change read from the file that were written
/// before it are brought up to it, in the order they happened.
pub(super) fn put_right(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    follow(lv);
    write_again(lv);
    let next = || {
        let id = LEDGER.with_borrow_mut(|l| l.next_unread(|id| dim_of(id) == Some(dim)))?;
        ALL.with_borrow(|l| l.iter().find(|c| c.id == id).map(|c| (id, c.what.clone())))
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

/// What a train gave back lands in the columns that don't have it yet; the riders and the
/// schedule the file still has, which no save wrote since, are looked for.
fn give_back_again(lv: &mut ServerLevel<'_>, id: i64, gave: &GaveBack) -> Columns {
    let dim = lv.dim;
    let data = Compound::from([(
        "trains".into(),
        Tag::List(vec![Tag::Compound(gave.train.clone())]),
    )]);
    let Some((mut t, _, held)) = saved::trains_from_nbt(&*lv.host, dim, &data).pop() else {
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
    LEDGER.with_borrow_mut(|l| {
        for r in &gave.riders {
            l.waits(id, Thing::Mob(r.2));
        }
        if t.schedule.is_some() {
            l.waits(id, Thing::Schedule);
        }
    });
    mobs_wait(dim, gave.riders.clone(), &gave.lands, Some(id));
    if let Some(s) = t.schedule {
        let [x, y, z] = gave.station;
        wait(Some(id), dim, [x, y + 1, z], Off::Schedule(s));
    }
    columns
}

fn wait(change: Option<i64>, dim: usize, pos: [i32; 3], off: Off) {
    WAITING.with_borrow_mut(|w| {
        w.push(Waiting {
            change,
            dim,
            pos,
            off,
            ticks: 0,
            refused: false,
        })
    });
}

/// The mobs among `riders`, whose train was taken apart, are there where their seats landed once
/// that place ticks; `change`'s record has them meanwhile.
fn mobs_wait(dim: usize, riders: Vec<Rider>, lands: &[Landing], change: Option<i64>) {
    for (c, o, uuid, data) in riders {
        if let (Some(land), Some(data)) = (lands.get(usize::from(c)), data) {
            wait(change, dim, land.place(o), Off::Mob(uuid, data));
        }
    }
}

/// The riders of train `t` with no change to hold them, as it is taken apart at `lands`.
pub(super) fn mobs_wait_unrecorded(dim: usize, riders: Vec<Rider>, lands: &[Landing]) {
    mobs_wait(dim, riders, lands, None);
}

/// A mob or schedule let off by a train that was taken apart, not in the level: no save wrote
/// it, so it is put where it got off.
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
            Off::Mob(uuid, data) => {
                let mob = Thing::Mob(uuid);
                let there = lv.level.entity_by_uuid(&*lv.host, EntityUuid(uuid));
                if there.is_some() || riding::holds(uuid) {
                    resolved(w.change, mob);
                    continue;
                }
                let mut own = data.clone();
                let Some(Tag::String(kind)) = own.remove(&"id".into()) else {
                    resolved(w.change, mob);
                    continue;
                };
                let [x, y, z] = w.pos.map(f64::from);
                let at = [x + 0.5, y + 1.0, z + 0.5];
                let put = lv.level.summon(lv.host, &kind.to_string_lossy(), at, own);
                if matches!(put, Ok(Some(_))) {
                    if let Some(id) = w.change {
                        is_out(dim, id, mob, uuid, w.pos);
                    }
                } else {
                    // The file has the only copy: it is asked for again.
                    if !w.refused {
                        crate::create_log!(
                            "[create] a mob let off a train can't be put back yet: {put:?}"
                        );
                    }
                    let off = Off::Mob(uuid, data);
                    let again = Waiting {
                        off,
                        ticks: 0,
                        refused: true,
                        ..w
                    };
                    WAITING.with_borrow_mut(|l| l.push(again));
                }
            }
            Off::Schedule(s) => {
                let [x, y, z] = w.pos;
                if schedule_near(lv, w.pos) || assembly::station_takes(dim, [x, y - 1, z], &s) {
                    resolved(w.change, Thing::Schedule);
                } else {
                    let item = conductor::drop_schedule(lv, w.pos, &s);
                    if let Some(id) = w.change {
                        LEDGER.with_borrow_mut(|l| l.out(id, Thing::Schedule));
                        if let Some(item) = item {
                            is_out(dim, id, Thing::Schedule, item, w.pos);
                        }
                    }
                }
            }
        }
    }
}

/// The station at `pos` of level `dim` took `schedule` as its auto-schedule: the file, which
/// holds both, forgets a train's schedule let off there that it is (its progress aside).
pub(super) fn station_took(dim: usize, pos: [i32; 3], schedule: &Schedule) {
    let ids: Vec<i64> = ALL.with_borrow(|l| {
        l.iter()
            .filter(|c| c.dim == dim)
            .filter(|c| matches!(&c.what, What::GaveBack(g) if g.station == pos))
            .map(|c| c.id)
            .collect()
    });
    let out = |id: &i64| {
        LEDGER.with_borrow(|l| l.is_out(*id, Thing::Schedule))
            && schedule_kept(*id).is_some_and(|kept| same_schedule(&kept, schedule))
    };
    if let Some(id) = ids.into_iter().find(out) {
        resolved(Some(id), Thing::Schedule);
    }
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
        players_save(&*s, None);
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

    /// The game saves the players, after the railway's file and before the levels.
    fn saves(s: &mut TestServer) {
        players_save(&*s, None);
        railway_data::flush(&mut s.level());
        player_saved(s, 7);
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
            for (there, on_disk) in [(FIRST, 3), (SECOND, 4)] {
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

    /// The game writes a column as soon as a train has landed in it: its blocks' data has what
    /// they hold already.
    #[test]
    fn blocks_a_train_gave_back_are_whole_on_disk_at_once() {
        run("blocks_a_train_gave_back_are_whole_on_disk_at_once", |s| {
            assert!(assemble(&mut s.level(), STATION));
            assert!(disassemble(&mut s.level(), STATION, None));
            let keys = ["PlacardItem", "HatchFilter", "CopycatItem", "ClothState"];
            for ((p, name, _), key) in KEPT.into_iter().zip(keys) {
                let data = crate::glue::entity_data::written(&s.level(), p);
                assert!(data.contains_key(&key.into()), "{name}: {data:?}");
            }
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

    fn waiting() -> usize {
        WAITING.with_borrow(Vec::len)
    }

    /// A train with a villager on a seat and a schedule, taken apart beside nobody: the villager
    /// gets off and the schedule drops, into the level.
    fn let_off(s: &mut TestServer, uuid: u128) {
        let place = create_engine::network::Place {
            dim: 0,
            pos: STATION,
        };
        with_world(|w| w.railway.assembling.insert(place, [1, 0, 0]));
        assert!(assemble(&mut s.level(), STATION));
        let id = with_world(|w| w.railway.trains[0].id).unwrap();
        let schedule = create_engine::schedule::Schedule {
            entries: Vec::new(),
            cyclic: true,
            saved_progress: 0,
        };
        with_world(|w| w.railway.trains[0].schedule = Some(schedule));
        let data = Compound::from([("id".into(), Tag::String(VILLAGER.into()))]);
        let mob = s.mob(VILLAGER, uuid, data);
        let at = create_engine::train_controls::Target {
            train: id,
            car: 0,
            local: [0, 1, 0],
        };
        assert!(riding::sit_entity(s, 0, mob, at));
        assert!(disassemble(&mut s.level(), STATION, None));
    }

    /// Before a save the villager and the schedule are only the file's; a save, flushed or not,
    /// wrote them with the level's entities, wherever they went or if they died since.
    #[test]
    fn what_a_train_let_off_is_put_back_only_until_a_save_wrote_it() {
        let test = "what_a_train_let_off_is_put_back_only_until_a_save_wrote_it";
        run(test, |s| {
            for (uuid, save) in [(97, None), (98, Some(false)), (99, Some(true))] {
                let_off(s, uuid);
                let disk = [write(FIRST), write(SECOND)];
                if let Some(flushed) = save {
                    saves(s);
                    railway_data::flush(&mut s.level());
                    world_saved(&mut s.level(), flushed);
                }
                let after = shot(s);
                dies(s, &after, &[(FIRST, &disk[0]), (SECOND, &disk[1])]);
                let expected = if save.is_none() { 2 } else { 0 };
                assert_eq!(waiting(), expected, "save: {save:?}");
                assert_eq!(schedules_waiting(), expected / 2, "save: {save:?}");
                with_world(|w| w.railway.auto_schedules.clear());
                railway_data::mark_unsaved();
                railway_data::flush(&mut s.level());
                forget();
            }
        });
    }

    /// A driver that waits for its place to tick keeps its own change in the file, not another
    /// one: a clean stop puts back only the driver.
    #[test]
    fn a_waiting_driver_keeps_its_own_change_only() {
        run("a_waiting_driver_keeps_its_own_change_only", |s| {
            assert!(assemble(&mut s.level(), STATION));
            let id = with_world(|w| w.railway.trains[0].id).unwrap();
            let data = Compound::from([
                ("id".into(), Tag::String(VILLAGER.into())),
                ("UUID".into(), uuid_ints(99)),
            ]);
            riding::riders_loaded(0, id, vec![(0, [0, 1, 0], 99, Some(data))]);
            s.not_ticking.insert(FIRST);
            assert!(disassemble(&mut s.level(), STATION, None));
            let taken_apart = ALL.with_borrow(|l| l.last().unwrap().id);
            let place = create_engine::network::Place {
                dim: 0,
                pos: STATION,
            };
            with_world(|w| w.railway.assembling.insert(place, [1, 0, 0]));
            assert!(assemble(&mut s.level(), STATION));
            let disk = [write(FIRST), write(SECOND)];
            // The stop's save.
            for _ in 0..2 {
                saves(s);
                railway_data::flush(&mut s.level());
                world_saved(&mut s.level(), true);
            }
            let ids: Vec<i64> = ALL.with_borrow(|l| l.iter().map(|c| c.id).collect());
            assert_eq!(ids, [taken_apart]);
            let after = shot(s);
            s.not_ticking.clear();
            dies(s, &after, &[(FIRST, &disk[0]), (SECOND, &disk[1])]);
            assert_eq!(trains(), 1);
            assert!(s.dropped.is_empty() && s.dropped_items.is_empty());
            assert_eq!(waiting(), 1, "the driver");
            for _ in 0..GRACE_TICKS {
                put_right(&mut s.level());
            }
            assert_eq!(s.mobs_of(99), 1);
            for _ in 0..2 {
                saves(s);
                railway_data::flush(&mut s.level());
                world_saved(&mut s.level(), true);
            }
            assert_eq!(changes_in_file(s), 0);
        });
    }

    /// The schedule dropped as the train was taken apart lands on the station, which takes it:
    /// a file written after that holds it once.
    #[test]
    fn a_schedule_the_station_took_is_not_put_back_too() {
        run("a_schedule_the_station_took_is_not_put_back_too", |s| {
            let_off(s, 99);
            // With another progress than the train had.
            let schedule = create_engine::schedule::Schedule {
                entries: Vec::new(),
                cyclic: true,
                saved_progress: 1,
            };
            assert!(assembly::station_takes(0, STATION, &schedule));
            railway_data::flush(&mut s.level());
            let after = shot(s);
            dies(s, &after, &[]);
            let place = create_engine::network::Place {
                dim: 0,
                pos: STATION,
            };
            let held = with_world(|w| w.railway.auto_schedules.contains_key(&place));
            assert_eq!(held, Some(true));
            assert_eq!(schedules_waiting(), 0);
            assert_eq!(waiting(), 1, "the villager");
        });
    }

    /// Once the file lets a change go, its columns stop naming it: those loaded as they are
    /// written next, the others as they come in.
    #[test]
    fn columns_stop_naming_a_change_the_file_let_go() {
        run("columns_stop_naming_a_change_the_file_let_go", |s| {
            let landed = |data: &Compound| match data.get(&"landed".into()) {
                Some(Tag::LongArray(ids)) => ids.clone(),
                _ => Vec::new(),
            };
            assert!(assemble(&mut s.level(), STATION));
            let id = ALL.with_borrow(|l| l[0].id);
            let disk = [write(FIRST), write(SECOND)];
            assert_eq!(landed(&disk[0]), [id]);
            kept::chunk_load(&mut s.level(), FIRST, &disk[0]);
            world_saved(&mut s.level(), true);
            assert!(ALL.with_borrow(Vec::is_empty));
            let written = |chunk, data: &Compound| {
                let mut data = data.clone();
                kept::written(0, chunk).expect("it has its say")(&mut data);
                data
            };
            assert!(landed(&written(FIRST, &disk[0])).is_empty());
            // The next save, then the game dies; SECOND comes in later, still naming it.
            railway_data::flush(&mut s.level());
            with_world(|w| w.dims[0].on_disk = Default::default());
            assert_eq!(changes_in_file(s), 0);
            kept::chunk_load(&mut s.level(), SECOND, &disk[1]);
            assert_eq!(
                with_world(|w| w.dims[0].on_disk.landed_in(SECOND).to_vec()),
                Some(Vec::new())
            );
            assert!(landed(&written(SECOND, &disk[1])).is_empty());
            assert!(with_world(|w| w.dims[0].on_disk.gone().is_empty()).unwrap());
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
                    saves(s);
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
    /// there until a save has written it.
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
                saves(s);
                railway_data::flush(&mut s.level());
                world_saved(&mut s.level(), false);
                let after = shot(s);
                dies(s, &after, &[]);
                // The item dropped beside it is in the entities that save wrote.
                assert_eq!(held(), Some(true), "had one: {had_one}");
                assert_eq!(schedules_waiting(), 0, "had one: {had_one}");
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
                };
                ALL.with_borrow_mut(|l| l.push(change));
                LEDGER.with_borrow_mut(|l| l.happened(1, true));
                s.server_tick(true, &["minecraft:overworld"]);
                assert_eq!(LEDGER.with_borrow_mut(|l| l.next_unread(|_| true)), None);
                forget();
            });
        });
    }

    /// What still waits to be put back once the game died now: mobs and schedules.
    fn left_waiting(s: &mut TestServer) -> (usize, usize) {
        let after = shot(s);
        dies(s, &after, &[]);
        let all = (waiting() - schedules_waiting(), schedules_waiting());
        with_world(|w| w.railway.auto_schedules.clear());
        railway_data::mark_unsaved();
        railway_data::flush(&mut s.level());
        forget();
        all
    }

    /// #1313: the game writes a chunk's entities as it unloads them, without a world save. Only
    /// what went with that chunk is on disk: a mob still in a level or gone from another chunk
    /// isn't known to be.
    #[test]
    fn what_a_train_let_off_is_on_disk_once_its_chunk_unloaded_with_it() {
        let test = "what_a_train_let_off_is_on_disk_once_its_chunk_unloaded_with_it";
        run(test, |s| {
            s.item_entities = Some(Vec::new());
            let there = column([STATION[0], 0, STATION[2]]);
            // The mob and the item go: with their chunk, or from it, as by a teleport into one
            // that isn't loaded or into another item's stack.
            let cases = [
                (96, true, true, there, (1, 1)),
                (97, false, false, there, (1, 1)),
                (98, true, false, [40, 40], (1, 1)),
                (99, true, false, there, (0, 0)),
            ];
            for (uuid, gone, ticks, chunk, left) in cases {
                let_off(s, uuid);
                put_right(&mut s.level());
                if !ticks {
                    s.not_ticking.insert(there);
                }
                if gone {
                    s.mobs.iter_mut().for_each(|m| m.gone = true);
                    s.item_entities = Some(Vec::new());
                }
                follow(&mut s.level());
                entities_unloaded(0, chunk);
                for _ in 1..WRITTEN_TICKS {
                    put_right(&mut s.level());
                }
                let id = ALL.with_borrow(|l| l.last().unwrap().id);
                assert!(schedule_kept(id).is_some(), "it may not be written yet");
                put_right(&mut s.level());
                assert_eq!(schedule_kept(id).is_some(), left.1 == 1);
                s.not_ticking.clear();
                assert_eq!(left_waiting(s), left, "{uuid}");
                s.mobs.iter_mut().for_each(|m| m.gone = true);
            }
        });
    }

    /// #1313: a schedule let off is picked up, and its player's data written as they leave: it is
    /// on disk with them if they still hold it, and only once their file is written.
    #[test]
    fn a_schedule_picked_up_goes_with_its_player_s_file() {
        run("a_schedule_picked_up_goes_with_its_player_s_file", |s| {
            s.item_entities = Some(Vec::new());
            s.join(7);
            let cases = [
                (true, false, 1),
                (true, true, 0),
                // Thrown away since: it is in the world, not in their file.
                (false, true, 1),
            ];
            for (n, (holds, written, left)) in cases.into_iter().enumerate() {
                let_off(s, 90 + n as u128);
                let item = s.item_entities.as_ref().unwrap()[0];
                let stack = s.dropped_stacks.last().unwrap().clone();
                picked_up(s, 7, item);
                s.item_entities = Some(Vec::new());
                let slots = &mut s.fake.players.get_mut(7).unwrap().slots;
                slots.clear();
                if holds {
                    slots.insert(3, stack);
                }
                players_save(&*s, Some(7));
                if written {
                    player_saved(s, 7);
                }
                assert_eq!(left_waiting(s).1, left, "holds {holds}, written {written}");
            }
        });
    }

    /// A write of the file that fails is made again soon, with no save to ask for it.
    #[test]
    fn a_write_that_failed_is_tried_again() {
        run("a_write_that_failed_is_tried_again", |s| {
            use crate::platform::prelude::ConfigServerHost as _;
            let_off(s, 99);
            let file = s
                .world_dir()
                .unwrap()
                .join("sunrise-mod-data/create/railway.nbt");
            let good = std::fs::read(&file).unwrap();
            // A folder in its place refuses the write.
            std::fs::remove_file(&file).unwrap();
            std::fs::create_dir(&file).unwrap();
            std::fs::write(file.join("in the way"), "").unwrap();
            write_now(&mut s.level());
            std::fs::remove_dir_all(&file).unwrap();
            for _ in 1..GRACE_TICKS {
                put_right(&mut s.level());
            }
            assert!(!file.exists(), "not every tick");
            put_right(&mut s.level());
            assert_eq!(std::fs::read(&file).unwrap().len(), good.len());
            assert_eq!(AGAIN.get(), 0);
        });
    }

    /// Two trains with the same schedule: its items are one stack, of two.
    #[test]
    fn two_like_schedules_in_one_stack_both_go_with_the_player() {
        let test = "two_like_schedules_in_one_stack_both_go_with_the_player";
        run(test, |s| {
            s.item_entities = Some(Vec::new());
            s.join(7);
            for (count, left) in [(2, 0), (1, 1)] {
                let_off(s, 97);
                let_off(s, 98);
                let mut stack = s.dropped_stacks.last().unwrap().clone();
                let _ = stack.set_count(count);
                for item in s.item_entities.clone().unwrap() {
                    picked_up(s, 7, item);
                }
                s.item_entities = Some(Vec::new());
                s.fake.players.get_mut(7).unwrap().slots = [(3, stack)].into();
                players_save(&*s, Some(7));
                player_saved(s, 7);
                let ids: Vec<i64> = ALL.with_borrow(|l| l.iter().map(|c| c.id).collect());
                let kept = ids.into_iter().filter(|id| schedule_kept(*id).is_some());
                assert_eq!(kept.count(), left, "{count} held");
                with_world(|w| w.railway.auto_schedules.clear());
                forget();
            }
        });
    }

    /// #1313: the save that lets a change go is the last before the game dies: the file still
    /// says which columns name it, so they stop.
    #[test]
    fn a_change_let_go_right_before_a_crash_is_named_by_no_column_for_good() {
        let test = "a_change_let_go_right_before_a_crash_is_named_by_no_column_for_good";
        run(test, |s| {
            assert!(assemble(&mut s.level(), STATION));
            let disk = [write(FIRST), write(SECOND)];
            world_saved(&mut s.level(), true);
            assert!(ALL.with_borrow(Vec::is_empty));
            let after = shot(s);
            dies(s, &after, &[(FIRST, &disk[0]), (SECOND, &disk[1])]);
            for chunk in [FIRST, SECOND] {
                let mut data = disk[0].clone();
                kept::written(0, chunk).expect("it has its say")(&mut data);
                assert!(!data.contains_key(&"landed".into()), "{chunk:?}");
            }
        });
    }

    /// A mob the game doesn't take back yet is the file's still, and is asked for again.
    #[test]
    fn a_mob_that_can_not_be_put_back_is_not_lost() {
        run("a_mob_that_can_not_be_put_back_is_not_lost", |s| {
            let_off(s, 99);
            let after = shot(s);
            dies(s, &after, &[]);
            s.mobs.iter_mut().for_each(|m| m.gone = true);
            s.refuses_summons = true;
            for _ in 0..3 * GRACE_TICKS {
                put_right(&mut s.level());
            }
            assert_eq!((s.mobs_of(99), waiting()), (0, 1));
            s.refuses_summons = false;
            for _ in 0..GRACE_TICKS {
                put_right(&mut s.level());
            }
            assert_eq!((s.mobs_of(99), waiting()), (1, 0));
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
