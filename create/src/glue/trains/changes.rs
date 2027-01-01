//! Blocks a train took from the world as it was assembled, or gave back as it was taken apart.
//! The game writes a column when it likes and the railway's file is written apart from it, so
//! either can be on disk without the other after a crash: the blocks nowhere, or in both. The
//! file is written with the change as it happens, before any column can be, and in the same write
//! has the blocks as the change left them, with what they hold (`contraptions::log`): once the world
//! opens, a column on disk from before it is brought up to that. The change itself stays in the file
//! until the world on disk has all of it (`create_engine::train_changes`), and the columns name it
//! (`contraptions::kept`): for the mobs and the schedule the train let off, which are put back if no
//! save can have written them, and for a world whose log is another version's or has no such blocks.
//! There what all changes a column lacks come to is done once: what trains took goes from it, then
//! what they gave back lands. Java's `RailwaySavedData` is only written with a full save, so it can
//! lose or double a train then.

use super::super::server::ServerLevel;
use super::super::world::{level_id, level_index, with_world};
use super::super::world_data::encoded_inside;
use super::riding::Rider;
use super::{assembly, cargo, conductor, railway_data, riding, saved};
use crate::glue::contraptions::{emptied, kept, log as structures};
use crate::glue::owned::OwnedInventory as _;
use crate::platform::{BlockState, Compound, EntityRef, EntityUuid, Host, ServerHost, Tag};
use create_engine::glue::Glue;
use create_engine::kept::column;
use create_engine::nbt_parts;
use create_engine::schedule::Schedule;
use create_engine::train_changes::{self, Changes, Did, Off as Thing};
use create_engine::trains::TrainOnTrack;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;

type Cell = ([i32; 3], u32);
type Columns = BTreeSet<[i32; 2]>;

/// The file's key for them, in the order they happened.
pub(super) const CHANGES: &str = "changes";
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
    /// It as the file has it, once it was written: only [`strip`] changes one.
    encoded: Option<Vec<u8>>,
}

impl Change {
    fn new(id: i64, dim: usize, what: What) -> Self {
        Self {
            id,
            dim,
            what,
            encoded: None,
        }
    }

    fn to_nbt(&self, host: &dyn Host) -> Option<Compound> {
        let mut t = Compound::from([
            (ID.into(), Tag::Long(self.id)),
            (
                LEVEL.into(),
                Tag::String(level_id(self.dim)?.as_str().into()),
            ),
        ]);
        match &self.what {
            What::Took(cells) => {
                let named: Vec<_> = cells
                    .iter()
                    .filter_map(|(p, s)| Some((p, super::car_text(host, *s)?)))
                    .collect();
                let blocks = named.iter().flat_map(|(p, _)| **p).collect();
                let states = named.iter().map(|(_, s)| Tag::String(s.as_str().into()));
                t.insert(BLOCKS.into(), Tag::IntArray(blocks));
                t.insert(STATES.into(), Tag::List(states.collect()));
            }
            What::GaveBack(g) => {
                let lands = g.lands.iter();
                let lands = lands.flat_map(|l| [l.cell[0], l.cell[1], l.cell[2], l.quarter]);
                t.insert(TRAIN.into(), Tag::Compound(g.train.clone()));
                t.insert(LANDS.into(), Tag::IntArray(lands.collect()));
                t.insert(STATION.into(), Tag::IntArray(g.station.to_vec()));
                saved::riders_to_nbt(&mut t, &g.riders);
            }
        }
        Some(t)
    }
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
    /// The changes of the file a level's columns were looked at for ([`recover`]).
    static PLANS: RefCell<Vec<Plan>> = const { RefCell::new(Vec::new()) };
    /// Ticks until the file, which couldn't be written, is tried again.
    static AGAIN: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

/// A change read from the file, once its columns on disk are known.
struct Plan {
    id: i64,
    dim: usize,
    columns: Columns,
    /// Those that have it.
    has: Columns,
    /// The cells where what it gave back is still to land.
    lands: BTreeSet<[i32; 3]>,
    /// Those that name it once written.
    named: Columns,
}

impl Plan {
    fn nothing(c: &Change) -> Self {
        Self {
            id: c.id,
            dim: c.dim,
            columns: Columns::new(),
            has: Columns::new(),
            lands: BTreeSet::new(),
            named: Columns::new(),
        }
    }

    /// Its columns written from now on name it, but for those `yet` to have some of it.
    fn name(&mut self, yet: &Columns) {
        let columns: Columns = self.columns.difference(yet).copied().collect();
        if columns.len() > self.named.len() {
            self.named.clone_from(&columns);
            with_world(|w| w.dims[self.dim].on_disk.changed(self.id, columns));
        }
    }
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
    PLANS.with_borrow_mut(Vec::clear);
    AGAIN.set(0);
}

fn dim_of(id: i64) -> Option<usize> {
    ALL.with_borrow(|l| l.iter().find(|c| c.id == id).map(|c| c.dim))
}

/// A change of level `lv` to the blocks of `columns`, for the file to hold.
fn happened(lv: &mut ServerLevel<'_>, columns: Columns, what: What) -> i64 {
    let (id, dim) = (kept::new_id(), lv.dim);
    structures::train_changed(lv, id);
    with_world(|w| w.dims[dim].on_disk.changed(id, columns));
    ALL.with_borrow_mut(|l| l.push(Change::new(id, dim, what)));
    LEDGER.with_borrow_mut(|l| l.happened(id, false));
    id
}

/// The file is written with what changed, before any column can be. Whether it was.
fn write_now(lv: &mut ServerLevel<'_>) -> bool {
    railway_data::mark_unsaved();
    let written = railway_data::flush_change(lv);
    AGAIN.set(if written { 0 } else { GRACE_TICKS });
    written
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

/// A train took the blocks `cells`: on disk before any column without them. False when it couldn't
/// be written: only the game has the train. (A railway that couldn't be read is never written.)
pub(super) fn took(lv: &mut ServerLevel<'_>, cells: Vec<Cell>) -> bool {
    let columns = cells.iter().map(|(p, _)| column(*p)).collect();
    happened(lv, columns, What::Took(cells));
    write_now(lv) || !railway_data::loaded()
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
    // What it traded with them can't be undone once it is gone.
    let mail = super::trades::mail_of(lv.dim, &train);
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
    structures::touch(lv.dim, mail);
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
        let Some(change) = l.iter_mut().find(|c| c.id == id) else {
            return false;
        };
        change.encoded = None;
        let What::GaveBack(g) = &mut change.what else {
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
pub(super) fn same_schedule(a: &Schedule, b: &Schedule) -> bool {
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
    let mut any = with_world(|w| w.railway.slots_saved(flushed)) == Some(true);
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

/// The changes go into the file's compound `file`, which is encoded.
pub(super) fn encode(host: &dyn Host, file: &mut Vec<u8>) -> io::Result<()> {
    ALL.with_borrow_mut(|l| {
        for c in l.iter_mut().filter(|c| c.encoded.is_none()) {
            // In the list of them, in the file.
            let change = c.to_nbt(host);
            let change = change.map(|t| encoded_inside(Tag::Compound(t), 2));
            c.encoded = change.transpose()?;
        }
        let list: Vec<&[u8]> = l.iter().filter_map(|c| c.encoded.as_deref()).collect();
        if !list.is_empty() {
            nbt_parts::insert(file, CHANGES, &nbt_parts::list(&list));
        }
        Ok(())
    })
}

/// The changes as [`encode`] is to have them, none kept from before.
#[cfg(test)]
pub(super) fn to_nbt(host: &dyn Host) -> Option<Tag> {
    let list: Vec<Tag> = ALL.with_borrow(|l| {
        let all = l.iter().filter_map(|c| c.to_nbt(host));
        all.map(Tag::Compound).collect()
    });
    (!list.is_empty()).then_some(Tag::List(list))
}

/// The changes let go of that columns may still name go into the file's `data`.
pub(super) fn unnamed_to_nbt(data: &mut Compound) {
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

fn read(host: &dyn Host, c: &Compound) -> Option<Change> {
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
                Some((*p, super::car_of_text(host, &s.to_string_lossy())?))
            });
            What::Took(cells.collect())
        }
    };
    Some(Change::new(id, dim, what))
}

fn read_changes(host: &dyn Host, data: &Compound) {
    let Some(Tag::List(list)) = data.get(&CHANGES.into()) else {
        return;
    };
    for t in list {
        let Tag::Compound(c) = t else { continue };
        let Some(change) = read(host, c) else {
            crate::create_log!("[create] skipped a damaged change of a train's blocks");
            continue;
        };
        if dim_of(change.id).is_some() {
            continue;
        }
        kept::known(change.id);
        LEDGER.with_borrow_mut(|l| l.happened(change.id, true));
        ALL.with_borrow_mut(|l| l.push(change));
    }
}

/// What the railway's file `data` says of them. The changes were read as the world opened; one the
/// file couldn't tell of then stays in it until the next time.
pub(super) fn from_nbt(lv: &mut ServerLevel<'_>, data: &Compound) {
    read_changes(&*lv.host, data);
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

/// Each tick of level `lv`, as its turn begins.
pub(super) fn put_right(lv: &mut ServerLevel<'_>) {
    follow(lv);
    write_again(lv);
    put_off_again(lv);
}

/// The world opened, with `data` in the railway's file, before any of its columns: the changes it
/// holds. The columns they were to, by level.
pub(crate) fn world_opened(host: &dyn ServerHost, data: &Compound) -> HashMap<usize, Columns> {
    read_changes(host, data);
    let mut all: HashMap<usize, Columns> = HashMap::new();
    ALL.with_borrow(|l| {
        for c in l {
            let steps = steps(host, c);
            if steps.is_empty() {
                PLANS.with_borrow_mut(|l| l.push(Plan::nothing(c)));
            }
            let columns = steps.iter().map(|(p, _)| column(*p));
            all.entry(c.dim).or_default().extend(columns);
        }
    });
    all
}

/// The train a change gave back, with the cargo saved with it.
fn train_of(host: &dyn Host, dim: usize, gave: &GaveBack) -> Option<(TrainOnTrack, Option<Tag>)> {
    let train = Tag::Compound(gave.train.clone());
    let data = Compound::from([("trains".into(), Tag::List(vec![train]))]);
    let (train, _, held) = saved::trains_from_nbt(host, dim, &data).pop()?;
    Some((train, held))
}

/// Each cell of a change and what it did there.
fn steps(host: &dyn Host, c: &Change) -> Vec<([i32; 3], Did<u32>)> {
    match &c.what {
        What::Took(cells) => cells.iter().map(|(p, s)| (*p, Did::Took(*s))).collect(),
        What::GaveBack(gave) => {
            let Some((train, _)) = train_of(host, c.dim, gave) else {
                crate::create_log!("[create] skipped a damaged train that was taken apart");
                return Vec::new();
            };
            let cells = assembly::landing_cells(&train, &gave.lands);
            cells.into_iter().map(|(p, _)| (p, Did::Gave)).collect()
        }
    }
}

/// What the columns on disk still have of blocks trains took.
#[derive(Default)]
pub(crate) struct Recovery {
    /// Their cells, with what is left there.
    pub cleared: Vec<([i32; 3], BlockState)>,
    /// The columns from before a train took something.
    pub lacking: Columns,
}

/// Level `lv`'s columns were loaded, not yet read, each with the changes of trains in `has` on
/// disk, `state` at its cells and the last change the log has to one it brings up (`logged`):
/// what goes from them now. What is to be put back lands in this
/// tick, once they were read ([`land_left`]).
pub(crate) fn recover(
    lv: &ServerLevel<'_>,
    has: &BTreeMap<[i32; 2], BTreeSet<i64>>,
    state: impl Fn([i32; 3]) -> Option<BlockState>,
    logged: impl Fn([i32; 3]) -> Option<i64>,
) -> Recovery {
    let dim = lv.dim;
    let all: Vec<_> = ALL.with_borrow(|l| {
        let new = |id| {
            LEDGER.with_borrow(|l| l.is_unread(id))
                && !PLANS.with_borrow(|l| l.iter().any(|p| p.id == id))
        };
        let here = l.iter().filter(|c| c.dim == dim && new(c.id));
        let steps = here.map(|c| (c.id, steps(&*lv.host, c)));
        steps.filter(|c| !c.1.is_empty()).collect()
    });
    // One that couldn't be loaded is left as it is.
    let has_change = |c: [i32; 2], id: i64| has.get(&c).is_none_or(|ids| ids.contains(&id));
    let mut recovery = Recovery::default();
    for (id, steps) in &all {
        let took = steps.iter().filter(|s| matches!(s.1, Did::Took(_)));
        let columns = took.map(|s| column(s.0));
        let lacking = columns.filter(|c| !has_change(*c, *id));
        recovery.lacking.extend(lacking);
    }
    let in_order = all.iter();
    let in_order = in_order.flat_map(|(id, steps)| steps.iter().map(|(p, did)| (*id, *p, *did)));
    let stands = |p: [i32; 3], was: &u32| {
        let was = super::car_state(*was).map(|s| s.block());
        was.is_some() && state(p).map(|s| s.block()) == was
    };
    // The log's cells are as every change before their last one left them, though the column names
    // only those it was logged with.
    let cell_has = |p: [i32; 3], id| has_change(column(p), id) || logged(p).is_some_and(|l| l > id);
    let lack = train_changes::lack(in_order, cell_has, stands);
    if let Some(air) = lv.host.block_state_id("minecraft:air") {
        let cleared = lack.cleared.iter();
        let left = |p: &[i32; 3]| (*p, state(*p).map_or(air, |s| emptied(lv, s, air)));
        recovery.cleared = cleared.map(left).collect();
    }
    let plans = all.into_iter().map(|(id, steps)| {
        let columns: Columns = steps.iter().map(|(p, _)| column(*p)).collect();
        let lands = lack.placed.iter().filter(|(_, by)| **by == id);
        Plan {
            id,
            dim,
            lands: lands.map(|(p, _)| *p).collect(),
            has: columns
                .iter()
                .filter(|c| has_change(**c, id))
                .copied()
                .collect(),
            columns,
            named: Columns::new(),
        }
    });
    PLANS.with_borrow_mut(|l| l.extend(plans));
    recovery
}

/// Level `dim`'s columns are as the log left them, and read. The game may write one before this
/// tick ends: it names the changes up to the first with something left to land in it. One it
/// names is on disk with all before it ([`train_changes::lack`]).
pub(crate) fn put_back(dim: usize) {
    PLANS.with_borrow_mut(|l| {
        let mut yet = Columns::new();
        for p in l.iter_mut().filter(|p| p.dim == dim) {
            yet.extend(p.lands.iter().map(|p| column(*p)));
            p.name(&yet);
        }
    });
}

/// The blocks trains gave back to level `lv` that its columns on disk didn't have land, once.
pub(super) fn land_left(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    if !railway_data::loaded() || PLANS.with_borrow(Vec::is_empty) {
        return;
    }
    let plans: Vec<Plan> = PLANS.with_borrow_mut(|l| l.extract_if(.., |p| p.dim == dim).collect());
    for mut plan in plans {
        let id = plan.id;
        LEDGER.with_borrow_mut(|l| l.next_unread(|n| n == id));
        let gave = ALL.with_borrow(|l| {
            let change = l.iter().find(|c| c.id == id)?;
            match &change.what {
                What::GaveBack(gave) => Some(gave.clone()),
                What::Took(_) => None,
            }
        });
        if let Some(gave) = gave {
            give_back_again(lv, &plan, &gave);
        }
        plan.name(&Columns::new());
        for c in plan.columns {
            if !named(dim, id, c) {
                crate::glue::persist::rewrite(lv, c);
            }
        }
    }
}

fn named(dim: usize, id: i64, column: [i32; 2]) -> bool {
    with_world(|w| w.dims[dim].on_disk.landed_in(column).contains(&id)) == Some(true)
}

/// What a train gave back lands at the cells of `plan`; the riders and the schedule the file still
/// has, which no save wrote since, are looked for.
fn give_back_again(lv: &mut ServerLevel<'_>, plan: &Plan, gave: &GaveBack) {
    let (dim, id) = (lv.dim, plan.id);
    let Some((mut t, held)) = train_of(&*lv.host, dim, gave) else {
        return;
    };
    if !plan.lands.is_empty() {
        let Some(train) = with_world(|w| w.railway.next_id()) else {
            return;
        };
        t.id = train;
        cargo::from_nbt(lv, train, held.as_ref());
        let lands = |p: [i32; 3]| plan.lands.contains(&p);
        let glues = |g: &Glue| {
            !plan.has.contains(&<[i32; 2]>::from(g.column()))
                && plan.lands.iter().any(|p| g.contains(*p))
        };
        for (c, (car, land)) in t.cars.iter_mut().zip(&gave.lands).enumerate() {
            car.retain(|(o, _)| lands(land.place(*o)));
            cargo::keep_only(train, c, |o| land.place(o), lands, glues);
        }
        assembly::land(lv, &t, &gave.lands);
        structures::train_changed(lv, id);
    }
    let name = std::mem::take(&mut t.name);
    let place = create_engine::network::Place {
        dim,
        pos: gave.station,
    };
    if !name.is_empty() && !named(dim, id, column(gave.station)) {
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
                let station = [x, y - 1, z];
                if schedule_near(lv, w.pos) || station_has(lv, station, &s) {
                    resolved(w.change, Thing::Schedule);
                } else if assembly::station_takes(lv, station, &s) {
                    // On disk once a save wrote the station.
                    if let Some(id) = w.change {
                        LEDGER.with_borrow_mut(|l| l.out(id, Thing::Schedule));
                    }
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

/// Whether the station at `pos` holds `schedule`, its progress aside.
fn station_has(lv: &ServerLevel<'_>, pos: [i32; 3], schedule: &Schedule) -> bool {
    crate::glue::logistics::items::slot(lv, pos, 0)
        .and_then(|stack| super::schedule_screen::schedule_of(&stack))
        .is_some_and(|held| same_schedule(&held, schedule))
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
        KEPT, PLACARD, PLATE, SIGN, SIGN_AT, STATION, give_kept, kept as holds, kept_rig, own_kind,
        sign_kind, sign_text, take_kept,
    };
    use super::super::assembly::{assemble, disassemble};
    use super::super::riding::tests::uuid_ints;
    use super::super::test_server::{AIR, TestServer, VILLAGER, isolated_assembly};
    use super::*;
    use crate::glue::logistics::items;
    use crate::glue::world::{note_level, with_test_world};
    use crate::glue::{entity_data, persist};
    use crate::platform::{Holder, ItemStack, dispatch_chunk_load};
    use create_engine::trains::Railway;

    /// The carriage stands over the edge of these.
    const FIRST: [i32; 2] = [0, 0];
    const SECOND: [i32; 2] = [1, 0];
    /// Of [`KEPT`], all in `SECOND`.
    const PLACARD_AT: [i32; 3] = [16, 66, 0];

    fn run(test: &str, body: fn(&mut TestServer)) {
        isolated_assembly(&format!("glue::trains::changes::tests::{test}"), || {
            let (mut s, world) = kept_rig();
            s.saves_apart = true;
            with_test_world(world, || {
                note_level(s.level().level, 0);
                structures::world_opened(&s);
                let mut lv = s.level();
                give_kept(&mut lv);
                for chunk in [FIRST, SECOND] {
                    persist::mark_unsaved(0, chunk);
                }
                persist::publish(&mut lv);
                railway_data::mark_loaded();
                railway_data::mark_unsaved();
                assert!(railway_data::flush(&mut lv));
                body(&mut s);
            });
        });
    }

    /// The world on disk were it written now: the blocks with their data, and the columns' own.
    #[derive(Clone)]
    struct Shot {
        cells: Vec<([i32; 3], String, Option<Compound>)>,
        columns: Vec<([i32; 2], Compound)>,
    }

    fn cells() -> Vec<[i32; 3]> {
        let bogey = [[15, 65, 0], [15, 66, 0], SIGN_AT];
        bogey.into_iter().chain(KEPT.map(|k| k.0)).collect()
    }

    fn text(lv: &ServerLevel<'_>, p: [i32; 3]) -> String {
        lv.host
            .block_state_string(lv.block_state(p).unwrap())
            .unwrap()
    }

    fn shot(s: &mut TestServer) -> Shot {
        persist::publish(&mut s.level());
        let lv = s.level();
        let cell = |p| {
            let entity = lv.host.block_entity(lv.level, p);
            let data = entity.and_then(|e| entity_data::saved(&lv, p, e));
            (p, text(&lv, p), data)
        };
        let cells = cells().into_iter().map(cell).collect();
        let columns = [FIRST, SECOND].map(|c| (c, persist::read(&mut s.level(), c)));
        Shot {
            cells,
            columns: columns.into(),
        }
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
        for sub in crate::glue::SUBSYSTEMS {
            sub.world_closed();
        }
        with_world(|w| {
            w.railway = Railway::default();
            w.dims[0] = Default::default();
        });
        persist::clear();
        entity_data::clear();
        crate::glue::forget_columns();
        s.dropped_items.clear();
        s.dropped.clear();
        if OLDER.get() {
            without_log(s);
        }
        structures::world_opened(s);
        let key = persist::column_key().unwrap();
        for (chunk, data) in &then.columns {
            let on_disk = disk.iter().find(|d| d.0 == *chunk);
            let data = on_disk.map_or(data, |d| d.1).clone();
            key.set(s, Holder::Chunk(*chunk), data).unwrap();
        }
        for (p, name, data) in &then.cells {
            let state = s.state(name);
            s.remove_entity(*p);
            s.blocks.insert(*p, state);
            let Some(data) = data else { continue };
            s.set_entity_kind(
                *p,
                if name == SIGN {
                    sign_kind()
                } else {
                    own_kind()
                },
            );
            s.set_entity_data(*p, data.clone());
            let lv = s.level();
            if let Some(block) = lv.create_block(*p) {
                entity_data::read_fields(lv.level, *p, block, data);
            }
        }
        for chunk in [FIRST, SECOND] {
            dispatch_chunk_load(s, "minecraft:overworld", chunk, false);
        }
        // The first save opens the railway as the world opens.
        assert!(railway_data::open(&mut s.level()));
        players_save(&*s, None);
        turn(s);
        AGAIN_LANDED.set(PLANS.with_borrow(|l| l.iter().map(|p| p.lands.len()).sum()));
        if WRITES_EARLY.get() {
            let data = write(s, SECOND);
            EARLY.set(Some(data));
        }
        land_left(&mut s.level());
    }

    thread_local! {
        /// The files are as 0.2.8 leaves them when it dies right after a train's change.
        static OLDER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// The blocks that landed again as the world was last opened.
        static AGAIN_LANDED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        /// Whether the game writes the second column before the first tick ends, and what it wrote.
        static WRITES_EARLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static EARLY: std::cell::Cell<Option<Compound>> = const { std::cell::Cell::new(None) };
    }

    fn without_log(s: &TestServer) {
        let mut data = railway_data::peek(s).unwrap();
        data.remove(&"structures".into());
        assert!(crate::glue::world_data::write_file(s, "railway.nbt", data));
        let folder = crate::glue::world_data::folder(s).unwrap();
        let _ = std::fs::remove_file(folder.join("structures.nbt"));
    }

    /// Both files' logs lose what they have of column `chunk`.
    fn log_without(s: &TestServer, chunk: [i32; 2]) {
        let at = Tag::IntArray(chunk.to_vec());
        let strip = |log: &mut Compound| {
            let Some(Tag::List(levels)) = log.get_mut(&"levels".into()) else {
                return;
            };
            for level in levels {
                if let Tag::Compound(level) = level
                    && let Some(Tag::List(columns)) = level.get_mut(&"columns".into())
                {
                    columns.retain(
                        |c| !matches!(c, Tag::Compound(c) if c.get(&"at".into()) == Some(&at)),
                    );
                }
            }
        };
        let folder = crate::glue::world_data::folder(s).unwrap();
        for file in ["railway.nbt", "structures.nbt"] {
            let Some(mut data) = crate::glue::world_data::read(&folder, file).unwrap() else {
                continue;
            };
            match data.get_mut(&"structures".into()) {
                Some(Tag::Compound(log)) => strip(log),
                _ => strip(&mut data),
            }
            assert!(crate::glue::world_data::put(&folder, file, data));
        }
    }

    /// The level's turn begins.
    fn turn(s: &mut TestServer) {
        structures::put_right(&mut s.level());
        put_right(&mut s.level());
    }

    fn trains() -> usize {
        with_world(|w| w.railway.trains.len()).unwrap()
    }

    /// The game writes column `chunk`; what of ours is on disk then.
    fn write(s: &mut TestServer, chunk: [i32; 2]) -> Compound {
        let mut data = persist::read(&mut s.level(), chunk);
        if let Some(change) = kept::written(0, chunk) {
            change(&mut data);
        }
        if let Some(change) = structures::written(0, chunk) {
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
        assert!(s.dropped.is_empty(), "{:?}", s.dropped);
        assert!(s.dropped_items.is_empty(), "{:?}", s.dropped_items);
    }

    fn holds_all(s: &mut TestServer) {
        for (i, (p, name, _)) in KEPT.into_iter().enumerate() {
            let block = crate::glue::states::split(name).0;
            assert_eq!(s.level().block_name(p).as_deref(), Some(block));
            let saved = entity_data::written(&s.level(), p);
            let held = take_kept(&mut s.level());
            if held[i].is_empty() {
                // The rig's stone is no full block, which a copycat read back asks of it.
                assert_eq!(i, 2);
                assert!(holds(i).iter().all(|(k, v)| saved.get(k) == Some(v)));
            } else {
                assert_eq!(held[i], holds(i), "{name}");
            }
            give_back_kept(s, &held);
        }
        assert_eq!(s.entity_data[&SIGN_AT], sign_text());
    }

    /// Neither column was written since the train took its blocks: they go, the train has all of
    /// it.
    #[test]
    fn a_train_assembled_before_a_crash_is_there_once() {
        run(
            "a_train_assembled_before_a_crash_is_there_once",
            a_train_assembled_before_a_crash_is_there_once_,
        );
    }

    /// The same, the railway's file without the blocks as they were left.
    #[test]
    fn a_train_assembled_before_a_crash_is_there_once_by_an_older_version() {
        run(
            "a_train_assembled_before_a_crash_is_there_once_by_an_older_version",
            |s| {
                OLDER.set(true);
                a_train_assembled_before_a_crash_is_there_once_(s);
            },
        );
    }

    fn a_train_assembled_before_a_crash_is_there_once_(s: &mut TestServer) {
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
    }

    /// One column was written without the train's blocks, and another of the same kind stands
    /// where one was: only the other column's go.
    #[test]
    fn a_column_written_since_the_assembly_is_left_alone() {
        run(
            "a_column_written_since_the_assembly_is_left_alone",
            a_column_written_since_the_assembly_is_left_alone_,
        );
    }

    /// The same, the railway's file without the blocks as they were left.
    #[test]
    fn a_column_written_since_the_assembly_is_left_alone_by_an_older_version() {
        run(
            "a_column_written_since_the_assembly_is_left_alone_by_an_older_version",
            |s| {
                OLDER.set(true);
                a_column_written_since_the_assembly_is_left_alone_(s);
            },
        );
    }

    fn a_column_written_since_the_assembly_is_left_alone_(s: &mut TestServer) {
        let before = shot(s);
        assert!(assemble(&mut s.level(), STATION));
        let first = write(s, SECOND);
        assert!(!first.is_empty());
        dies(s, &before, &[(SECOND, &first)]);
        for p in cells() {
            let there = column(p) == SECOND;
            let gone = s.level().block_name(p).as_deref() == Some(AIR);
            assert_eq!(gone, !there, "{p:?}");
        }
        assert_eq!(take_kept(&mut s.level())[0], holds(0));
    }

    /// A block that isn't the one the train took stays, where the file doesn't say how the change
    /// left the cell.
    #[test]
    fn another_block_in_the_place_of_one_a_train_took_stays() {
        run(
            "another_block_in_the_place_of_one_a_train_took_stays",
            |s| {
                OLDER.set(true);
                another_block_in_the_place_of_one_a_train_took_stays_(s);
            },
        );
    }

    fn another_block_in_the_place_of_one_a_train_took_stays_(s: &mut TestServer) {
        let mut before = shot(s);
        assert!(assemble(&mut s.level(), STATION));
        for b in &mut before.cells {
            if b.0 == SIGN_AT {
                (b.1, b.2) = (PLACARD.into(), Some(Compound::new()));
            }
        }
        dies(s, &before, &[]);
        assert_eq!(s.level().block_name(SIGN_AT).as_deref(), Some(PLACARD));
        assert_eq!(s.level().block_name(PLACARD_AT).as_deref(), Some(AIR));
    }

    /// Taken apart, neither column written: its blocks are put back, with what they held; where
    /// one was written, what is in it isn't put there twice.
    #[test]
    fn a_train_taken_apart_before_a_crash_is_there_once() {
        run(
            "a_train_taken_apart_before_a_crash_is_there_once",
            a_train_taken_apart_before_a_crash_is_there_once_,
        );
    }

    /// The same, the railway's file without the blocks as they were left.
    #[test]
    fn a_train_taken_apart_before_a_crash_is_there_once_by_an_older_version() {
        run(
            "a_train_taken_apart_before_a_crash_is_there_once_by_an_older_version",
            |s| {
                OLDER.set(true);
                a_train_taken_apart_before_a_crash_is_there_once_(s);
            },
        );
    }

    fn a_train_taken_apart_before_a_crash_is_there_once_(s: &mut TestServer) {
        assert!(assemble(&mut s.level(), STATION));
        for chunk in [FIRST, SECOND] {
            write(s, chunk);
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
            let named = write(s, there);
            let mut mixed = empty.clone();
            for (cell, after) in mixed.cells.iter_mut().zip(&after.cells) {
                if column(cell.0) == there {
                    *cell = after.clone();
                }
            }
            assert_eq!(mixed.cells.iter().filter(|c| c.1 != AIR).count(), on_disk);
            dies(s, &mixed, &[(there, &named)]);
            holds_all(s);
            nothing_dropped(s);
        }
        // What was changed in a column written since stays so.
        let named = write(s, SECOND);
        let mut mined = after.clone();
        for c in &mut mined.cells {
            if c.0 == PLACARD_AT || column(c.0) == FIRST {
                (c.1, c.2) = (AIR.into(), None);
            }
        }
        dies(s, &mined, &[(SECOND, &named)]);
        assert_eq!(s.level().block_name(PLACARD_AT).as_deref(), Some(AIR));
        assert_eq!(s.level().block_name(SIGN_AT).as_deref(), Some(SIGN));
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

    /// #1415: the log's own file is on disk from between two changes of a train, whose own changes
    /// are in the railway's file only: that one counts, and nothing is done over.
    #[test]
    fn the_railway_s_file_has_the_blocks_as_the_train_left_them() {
        let test = "the_railway_s_file_has_the_blocks_as_the_train_left_them";
        run(test, |s| {
            let before = shot(s);
            let assembles = |s: &mut TestServer| {
                let place = create_engine::network::Place {
                    dim: 0,
                    pos: STATION,
                };
                with_world(|w| w.railway.assembling.insert(place, [1, 0, 0]));
                assert!(assemble(&mut s.level(), STATION));
            };
            assembles(s);
            // The log's file stays from here, with the train's blocks as gone.
            let folder = crate::glue::world_data::folder(s).unwrap();
            let own = folder.join("structures.nbt");
            let old = std::fs::read(&own).unwrap();
            for apart in [true, false, true] {
                if apart {
                    assert!(disassemble(&mut s.level(), STATION, None));
                } else {
                    assembles(s);
                }
                std::fs::write(&own, &old).unwrap();
                dies(s, &before, &[]);
                assert_eq!(AGAIN_LANDED.get(), 0);
                assert_eq!(trains(), usize::from(!apart));
                if apart {
                    holds_all(s);
                } else {
                    let air = |p: &[i32; 3]| s.level().block_name(*p).as_deref() == Some(AIR);
                    assert!(cells().iter().all(air));
                }
                nothing_dropped(s);
                dies(s, &before, &[]);
                nothing_dropped(s);
                if apart {
                    give_kept(&mut s.level());
                }
            }
            // Played on by a version that doesn't know of it, the blocks are as the changes say.
            s.game_time += 20;
            dies(s, &before, &[]);
            assert_eq!(AGAIN_LANDED.get(), cells().len());
            holds_all(s);
            nothing_dropped(s);
        });
    }

    /// Once the world on disk has all of a change, neither file holds anything of it.
    #[test]
    fn the_log_goes_from_the_railway_s_file_with_the_change() {
        let test = "the_log_goes_from_the_railway_s_file_with_the_change";
        run(test, |s| {
            let folder = crate::glue::world_data::folder(s).unwrap();
            let has = |s: &TestServer| {
                let railway = railway_data::peek(s).unwrap();
                let in_railway = railway.contains_key(&"structures".into());
                (in_railway, folder.join("structures.nbt").exists())
            };
            assert!(assemble(&mut s.level(), STATION));
            assert_eq!(has(s), (true, true));
            s.game_time += 20;
            structures::world_save_start(s.game_time);
            railway_data::flush(&mut s.level());
            for chunk in [FIRST, SECOND] {
                write(s, chunk);
            }
            assert!(has(s).1, "it goes with the time of this save");
            structures::world_saved(true);
            world_saved(&mut s.level(), true);
            assert_eq!(has(s), (false, false));
        });
    }

    /// Assembled, taken apart and assembled again before anything was written.
    #[test]
    fn changes_of_the_same_blocks_are_made_again_in_order() {
        run(
            "changes_of_the_same_blocks_are_made_again_in_order",
            changes_of_the_same_blocks_are_made_again_in_order_,
        );
    }

    /// The same, the railway's file without the blocks as they were left.
    #[test]
    fn changes_of_the_same_blocks_are_made_again_in_order_by_an_older_version() {
        run(
            "changes_of_the_same_blocks_are_made_again_in_order_by_an_older_version",
            |s| {
                OLDER.set(true);
                changes_of_the_same_blocks_are_made_again_in_order_(s);
            },
        );
    }

    fn changes_of_the_same_blocks_are_made_again_in_order_(s: &mut TestServer) {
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
    }

    /// An older version's world, opened after a crash that left it as before its changes: the train
    /// was assembled and taken apart twice, which leaves the blocks as they were.
    fn older(s: &mut TestServer) -> Shot {
        let before = shot(s);
        for again in [true, false] {
            assert!(assemble(&mut s.level(), STATION));
            assert!(disassemble(&mut s.level(), STATION, None));
            if again {
                let place = create_engine::network::Place {
                    dim: 0,
                    pos: STATION,
                };
                with_world(|w| w.railway.assembling.insert(place, [1, 0, 0]));
            }
        }
        OLDER.set(true);
        dies(s, &before, &[]);
        holds_all(s);
        OLDER.set(false);
        before
    }

    /// Killed again once the first of its columns was written after it opened: the log has what
    /// landed in the other one, which names none of the changes before.
    #[test]
    fn blocks_put_back_as_an_older_world_opened_stay_when_it_is_killed_again() {
        let test = "blocks_put_back_as_an_older_world_opened_stay_when_it_is_killed_again";
        run(test, |s| {
            let before = older(s);
            let first = write(s, FIRST);
            for _ in 0..2 {
                dies(s, &before, &[(FIRST, &first)]);
                assert_eq!(trains(), 0);
                holds_all(s);
                nothing_dropped(s);
            }
        });
    }

    /// And killed once more when the game wrote the other one in the middle of the first tick.
    #[test]
    fn a_column_written_as_an_older_world_opens_again_names_every_change() {
        let test = "a_column_written_as_an_older_world_opens_again_names_every_change";
        run(test, |s| {
            let before = older(s);
            let first = write(s, FIRST);
            WRITES_EARLY.set(true);
            dies(s, &before, &[(FIRST, &first)]);
            WRITES_EARLY.set(false);
            let second = EARLY.take().unwrap();
            dies(s, &before, &[(FIRST, &first), (SECOND, &second)]);
            assert_eq!(trains(), 0);
            holds_all(s);
            nothing_dropped(s);
        });
    }

    /// The same with blocks still to be placed in the first one, of which the log says nothing: the
    /// second, whole by then, names every change all the same.
    #[test]
    fn a_column_written_before_the_rest_of_a_train_landed_names_every_change() {
        let test = "a_column_written_before_the_rest_of_a_train_landed_names_every_change";
        run(test, |s| {
            let before = older(s);
            write(s, SECOND);
            log_without(s, FIRST);
            WRITES_EARLY.set(true);
            dies(s, &before, &[]);
            WRITES_EARLY.set(false);
            assert_eq!(AGAIN_LANDED.get(), 3, "the first one's");
            let second = EARLY.take().unwrap();
            log_without(s, FIRST);
            dies(s, &before, &[(SECOND, &second)]);
            assert_eq!(trains(), 0);
            holds_all(s);
            nothing_dropped(s);
        });
    }

    /// Assembled again without a block the train gave back, which is still to land where the game
    /// writes: the column names the second assembly no sooner than what came before it.
    #[test]
    fn a_column_names_no_change_before_the_earlier_ones_landed_there() {
        let test = "a_column_names_no_change_before_the_earlier_ones_landed_there";
        run(test, |s| {
            assert!(assemble(&mut s.level(), STATION));
            let gone = shot(s);
            assert!(disassemble(&mut s.level(), STATION, None));
            let place = create_engine::network::Place {
                dim: 0,
                pos: STATION,
            };
            with_world(|w| w.railway.assembling.insert(place, [1, 0, 0]));
            assert!(assemble(&mut s.level(), STATION));
            let left = cells().into_iter().find(|p| column(*p) == SECOND).unwrap();
            ALL.with_borrow_mut(|l| {
                let last = l.last_mut().unwrap();
                last.encoded = None;
                let What::Took(took) = &mut last.what else {
                    panic!("the last change is an assembly");
                };
                took.retain(|c| c.0 != left);
            });
            assert!(write_now(&mut s.level()));
            OLDER.set(true);
            WRITES_EARLY.set(true);
            dies(s, &gone, &[]);
            WRITES_EARLY.set(false);
            assert_eq!(AGAIN_LANDED.get(), 1);
            let second = EARLY.take().unwrap();
            dies(s, &gone, &[(SECOND, &second)]);
            for p in cells() {
                let stands = s.level().block_name(p).as_deref() != Some(AIR);
                assert_eq!(stands, p == left, "{p:?}");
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

    fn one_stop() -> Vec<create_engine::schedule::Entry> {
        vec![create_engine::schedule::Entry {
            instruction: create_engine::schedule::Instruction::Destination("Alpha".to_owned()),
            conditions: Vec::new(),
        }]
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
            entries: one_stop(),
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
                let disk = [write(s, FIRST), write(s, SECOND)];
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
            let disk = [write(s, FIRST), write(s, SECOND)];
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

    /// The station has its slot, which holds `stack`.
    fn station_holds(s: &mut TestServer, stack: Option<ItemStack>) {
        s.whole_transactions = true;
        s.container(STATION, "create:track_station", create_engine::depot::SLOTS);
        assert!(items::set_slot(&mut s.level(), STATION, 0, stack));
    }

    fn held(s: &mut TestServer) -> Option<ItemStack> {
        items::slot(&s.level(), STATION, 0)
    }

    /// The schedule dropped as the train was taken apart lands on the station, which takes it.
    /// The railway's file has it until a save wrote the station: after a crash it is there once,
    /// whether or not the station's chunk was written with it.
    #[test]
    fn a_schedule_the_station_took_is_there_once_after_a_crash() {
        run(
            "a_schedule_the_station_took_is_there_once_after_a_crash",
            |s| {
                for written in [false, true] {
                    station_holds(s, None);
                    let_off(s, 99);
                    // With another progress than the train had.
                    let schedule = create_engine::schedule::Schedule {
                        entries: one_stop(),
                        cyclic: true,
                        saved_progress: 1,
                    };
                    assert!(assembly::station_takes(&mut s.level(), STATION, &schedule));
                    let on_disk = held(s).filter(|_| written);
                    assert_eq!(on_disk.is_some(), written);
                    railway_data::flush(&mut s.level());
                    let after = shot(s);
                    dies(s, &after, &[]);
                    station_holds(s, on_disk);
                    assert_eq!(schedules_waiting(), 1);
                    for _ in 0..GRACE_TICKS {
                        put_off_again(&mut s.level());
                    }
                    assert_eq!(held(s).map(|s| s.count()), Some(1), "written: {written}");
                    assert!(s.dropped.is_empty(), "written: {written}");
                    forget();
                }
            },
        );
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
            let disk = [write(s, FIRST), write(s, SECOND)];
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
                    entries: one_stop(),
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
                entries: one_stop(),
                cyclic: true,
                saved_progress: 0,
            };
            for had_one in [false, true] {
                with_world(|w| w.railway.assembling.insert(place, [1, 0, 0]));
                assert!(assemble(&mut s.level(), STATION));
                with_world(|w| w.railway.trains[0].schedule = Some(schedule.clone()));
                station_holds(s, None);
                if had_one {
                    let other = create_engine::schedule::Schedule {
                        cyclic: false,
                        ..schedule.clone()
                    };
                    assert!(assembly::station_takes(&mut s.level(), STATION, &other));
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
                assert_eq!(held(s).map(|s| s.count()), Some(1));
                // A save that may still be writing, then the game dies again.
                saves(s);
                railway_data::flush(&mut s.level());
                world_saved(&mut s.level(), false);
                let after = shot(s);
                dies(s, &after, &[]);
                // The item dropped beside it is in the entities that save wrote.
                assert_eq!(held(s).map(|s| s.count()), Some(1), "had one: {had_one}");
                assert_eq!(schedules_waiting(), 0, "had one: {had_one}");
                railway_data::mark_unsaved();
                railway_data::flush(&mut s.level());
                forget();
            }
        });
    }

    /// A schedule an older version kept in the railway's file goes into its station's slot once: not
    /// again once it was taken out, nor after a crash that has it in both.
    #[test]
    fn an_older_version_s_schedule_goes_into_the_slot_once() {
        run("an_older_version_s_schedule_goes_into_the_slot_once", |s| {
            let place = create_engine::network::Place {
                dim: 0,
                pos: STATION,
            };
            let schedule = create_engine::schedule::Schedule {
                entries: one_stop(),
                cyclic: true,
                saved_progress: 0,
            };
            station_holds(s, None);
            with_world(|w| {
                w.dims[0].depots.insert(STATION, None);
                w.railway.auto_schedules.insert(place, schedule.clone());
            });
            let tick = |s: &mut TestServer| super::super::conductor::tick(&mut s.level());
            let kept = || with_world(|w| w.railway.auto_schedules.len()).unwrap();
            s.set_entity_data(STATION, crate::platform::Compound::new());
            let saved = |s: &mut TestServer| {
                crate::glue::logistics::depot::save_depots(&mut s.level());
                s.entity_data[&STATION].contains_key(&"DepotState".into())
            };
            assert!(
                !saved(s),
                "a slot of its own on disk would lose the schedule"
            );
            tick(s);
            assert!(saved(s));
            assert_eq!(held(s).map(|s| s.count()), Some(1));
            assert_eq!(kept(), 1, "not on disk yet");
            station_holds(s, None);
            tick(s);
            assert!(held(s).is_none(), "taken out, and not put in again");
            with_world(|w| w.railway.slots_saved(false));
            assert_eq!(kept(), 1, "that save may not be written yet");
            with_world(|w| w.railway.slots_saved(false));
            assert_eq!(kept(), 0);
            // The file still has it as the game comes back with the slot written.
            with_world(|w| {
                w.railway.auto_schedules.insert(place, schedule.clone());
                let empty = create_engine::depot::SavedDepot {
                    held: None,
                    incoming: Vec::new(),
                };
                w.restore_depot(0, STATION, empty);
            });
            tick(s);
            assert_eq!(kept(), 0);
            assert!(held(s).is_none() && s.dropped.is_empty());
        });
    }

    /// `/setblock` over a station: the game keeps the slots' items, and has dropped them itself
    /// where a player breaks it.
    #[test]
    fn a_station_a_command_replaces_drops_its_schedules() {
        run("a_station_a_command_replaces_drops_its_schedules", |s| {
            use crate::platform::BlockUpdateFlags as Flags;
            let skips = Flags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS;
            s.place(STATION, "create:track_station");
            let was = s.level().block(STATION);
            for (flags, drops) in [
                (skips, 1),
                (skips | Flags::SUPPRESS_DROPS, 0),
                (Flags::NEIGHBORS, 0),
            ] {
                station_holds(s, None);
                let schedule = create_engine::schedule::Schedule {
                    entries: one_stop(),
                    cyclic: true,
                    saved_progress: 0,
                };
                assert!(assembly::station_takes(&mut s.level(), STATION, &schedule));
                super::super::conductor::slot_changed(&s.level(), STATION);
                station_holds(s, None);
                crate::glue::block_changed(0, STATION, was, 0, flags);
                let dropped = with_world(|w| std::mem::take(&mut w.dims[0].depot_drops)).unwrap();
                assert_eq!(dropped.len(), drops, "{flags:?}");
                assert!(dropped.iter().all(|(p, _, n)| (*p, *n) == (STATION, 1)));
                super::super::conductor::forget();
                crate::glue::block_changed(0, STATION, 0, was, Flags::NEIGHBORS);
            }
        });
    }

    /// `onHeldInserted`: the train standing there has it even if a hopper takes it out again in
    /// the same tick.
    #[test]
    fn a_schedule_that_only_passes_a_station_goes_to_its_train() {
        run(
            "a_schedule_that_only_passes_a_station_goes_to_its_train",
            |s| {
                let place = create_engine::network::Place {
                    dim: 0,
                    pos: STATION,
                };
                with_world(|w| w.railway.assembling.insert(place, [1, 0, 0]));
                assert!(assemble(&mut s.level(), STATION));
                station_holds(s, None);
                with_world(|w| w.dims[0].depots.insert(STATION, None));
                super::super::conductor::tick(&mut s.level());
                let schedule = create_engine::schedule::Schedule {
                    entries: one_stop(),
                    cyclic: true,
                    saved_progress: 0,
                };
                assert!(assembly::station_takes(&mut s.level(), STATION, &schedule));
                super::super::conductor::slot_changed(&s.level(), STATION);
                station_holds(s, None);
                super::super::conductor::slot_changed(&s.level(), STATION);
                super::super::conductor::tick(&mut s.level());
                assert_eq!(
                    with_world(|w| w.railway.trains[0].schedule.clone()).unwrap(),
                    Some(schedule)
                );
            },
        );
    }

    /// `applyAutoSchedule` replaces the schedule of the train standing there. One a player gave it
    /// drops at the station; another station's was only a copy.
    #[test]
    fn a_station_s_schedule_replaces_the_train_s_and_loses_none() {
        run(
            "a_station_s_schedule_replaces_the_train_s_and_loses_none",
            |s| {
                let place = create_engine::network::Place {
                    dim: 0,
                    pos: STATION,
                };
                let schedule = |cyclic| create_engine::schedule::Schedule {
                    entries: one_stop(),
                    cyclic,
                    saved_progress: 0,
                };
                with_world(|w| w.railway.assembling.insert(place, [1, 0, 0]));
                assert!(assemble(&mut s.level(), STATION));
                let runs = || {
                    with_world(|w| {
                        let t = &w.railway.trains[0];
                        (t.schedule.as_ref().map(|s| s.cyclic), t.runtime.auto)
                    })
                    .unwrap()
                };
                for by_hand in [true, false] {
                    let id = with_world(|w| w.railway.trains[0].id).unwrap();
                    assert!(super::super::conductor::set_schedule(
                        id,
                        schedule(false),
                        !by_hand
                    ));
                    s.dropped.clear();
                    station_holds(s, None);
                    with_world(|w| w.dims[0].depots.insert(STATION, None));
                    super::super::conductor::slot_changed(&s.level(), STATION);
                    assert!(assembly::station_takes(
                        &mut s.level(),
                        STATION,
                        &schedule(true)
                    ));
                    super::super::conductor::slot_changed(&s.level(), STATION);
                    super::super::conductor::tick(&mut s.level());
                    assert_eq!(runs(), (Some(true), true), "by hand: {by_hand}");
                    assert_eq!(held(s).map(|s| s.count()), Some(1), "it keeps its own");
                    assert_eq!(s.dropped.len(), usize::from(by_hand));
                }
            },
        );
    }

    /// The level's turn, through the mod's hooks, brings its columns up to what the file says.
    #[test]
    fn a_level_s_turn_puts_right_what_the_file_says() {
        let test = "glue::trains::changes::tests::a_level_s_turn_puts_right_what_the_file_says";
        isolated_assembly(test, || {
            let (mut s, world) = TestServer::with_create(&[], &[]);
            with_test_world(world, || {
                let change = Compound::from([
                    (ID.into(), Tag::Long(1)),
                    (LEVEL.into(), Tag::String("minecraft:overworld".into())),
                    (BLOCKS.into(), Tag::IntArray(Vec::new())),
                    (STATES.into(), Tag::List(Vec::new())),
                ]);
                let list = Tag::List(vec![Tag::Compound(change)]);
                world_opened(&s, &Compound::from([(CHANGES.into(), list)]));
                assert_eq!(ALL.with_borrow(Vec::len), 1);
                for _ in 0..2 {
                    s.server_tick(true, &["minecraft:overworld"]);
                }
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
            let good = railway_data::peek(s).unwrap();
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
            let again = railway_data::peek(s).unwrap();
            assert!(good.contains_key(&CHANGES.into()));
            assert!(again.get(&CHANGES.into()) == good.get(&CHANGES.into()));
            assert_eq!(AGAIN.get(), 0);
        });
    }

    /// A train the file can't be written with goes back at once: a crash would lose it.
    #[test]
    fn a_train_that_can_not_be_saved_is_not_assembled() {
        run("a_train_that_can_not_be_saved_is_not_assembled", |s| {
            let folder = crate::glue::world_data::folder(s).unwrap();
            let file = folder.join("railway.nbt");
            let good = std::fs::read(&file).unwrap();
            std::fs::remove_file(&file).unwrap();
            std::fs::create_dir(&file).unwrap();
            std::fs::write(file.join("in the way"), "").unwrap();
            assert!(!assemble(&mut s.level(), STATION));
            let failure = assembly::failure(0, STATION).unwrap();
            assert_eq!(failure.key, crate::glue::lang::NOT_SAVED);
            assert_eq!(trains(), 0);
            holds_all(s);
            nothing_dropped(s);
            let after = shot(s);
            let columns = [FIRST, SECOND].map(|c| (c, write(s, c)));
            let disk = columns.each_ref().map(|(c, data)| (*c, data));
            std::fs::remove_dir_all(&file).unwrap();
            std::fs::write(&file, good).unwrap();
            dies(s, &after, &disk);
            assert_eq!(trains(), 0);
            holds_all(s);
            nothing_dropped(s);
        });
    }

    /// #1462: who sat on a seat of a train that goes back at once still sits there.
    #[test]
    fn who_sits_on_a_train_that_can_not_be_saved_keeps_their_seat() {
        run(
            "who_sits_on_a_train_that_can_not_be_saved_keeps_their_seat",
            |s| {
                use crate::glue::contraptions::seats;
                use crate::platform::prelude::PlayersHost as _;

                s.join(7);
                let folder = crate::glue::world_data::folder(s).unwrap();
                let file = folder.join("railway.nbt");
                std::fs::remove_file(&file).unwrap();
                std::fs::create_dir(&file).unwrap();
                std::fs::write(file.join("in the way"), "").unwrap();
                s.standing.push((7, [15.5, 67.0, 0.5]));
                let player = s.player(7).unwrap().entity();
                let mob = s.mob(VILLAGER, 99, Compound::new());
                s.with_entity(SIGN_AT, PLATE, sign_kind(), sign_text());
                for rider in [player, mob] {
                    assert!(seats::sit_down(&mut s.level(), SIGN_AT, rider));
                    assert!(!assemble(&mut s.level(), STATION));
                    assert_eq!(trains(), 0);
                    let lv = s.level();
                    assert_eq!(seats::rider_on(&lv, SIGN_AT), Some(rider));
                    let on = rider.vehicle(&*lv.host).unwrap();
                    assert_eq!(crate::glue::passengers(on, &*lv.host), Some(vec![rider]));
                    rider.stop_riding(s);
                    seats::vacated(&mut s.level(), SIGN_AT);
                    assert!(!seats::occupied(0, SIGN_AT));
                }
                std::fs::remove_dir_all(&file).unwrap();
            },
        );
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
            let disk = [write(s, FIRST), write(s, SECOND)];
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
        write(s, FIRST);
        for _ in 0..3 {
            world_saved(&mut s.level(), flushed);
            assert_eq!(ALL.with_borrow(Vec::len), 1, "a column isn't written");
        }
        write(s, SECOND);
        world_saved(&mut s.level(), flushed);
        assert_eq!(ALL.with_borrow(Vec::is_empty), flushed);
        world_saved(&mut s.level(), flushed);
        assert!(ALL.with_borrow(Vec::is_empty));
        assert!(!write(s, FIRST).contains_key(&"landed".into()));
        assert_eq!(changes_in_file(s), 0);
    }
}
