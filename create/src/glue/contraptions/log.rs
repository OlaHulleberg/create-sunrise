//! What structures took from the columns or set down in them, kept until it is on disk
//! (`create_engine::structure_log`), in a file of the world's folder written before the first
//! column that has a change others share. What trains took or gave back goes to disk with the train,
//! in the railway's file, which has the whole log then: of the two files the later one counts. As a
//! world opens, a column on disk from before such a
//! change is brought up to it before the mod reads the column, as if the game had written it then.

use super::{cart_log, num, state_of_text, state_text, unnum};
use crate::glue::entity_data;
use crate::glue::kinetics::{network_key, saved_turning};
use crate::glue::persist::{self, column_key};
use crate::glue::server::{ServerLevel, UPDATE_CLIENTS};
use crate::glue::states;
use crate::glue::trains::trades;
use crate::glue::world::{level_id, level_index};
use crate::glue::world_data;
use crate::platform::{BlockState, BlockUpdateFlags, Compound, Holder, ServerHost, Tag};
use create_engine::glue::Glue;
use create_engine::kept::column;
use create_engine::parts::assembles_by_speed;
use create_engine::structure_log::{Change, Left, Log, Taken, Times};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

type Column = [i32; 2];

const FILE: &str = "structures.nbt";
/// The key in the railway's file of the log as it was then.
const IN_RAILWAY: &str = "structures";
/// The key of a number that is higher in a later file.
const SERIAL: &str = "serial";
/// The key of the world's times it goes with.
const TIMES: &str = "times";
/// The key in a column's data of the last change it has.
const CHANGED: &str = "changed";
/// What a column keeps for structures besides its blocks: super glue and moving gantries.
const REST: [&str; 2] = ["create_glue", "gantries"];

const LEVELS: &str = "levels";
const LEVEL: &str = "level";
const COLUMNS: &str = "columns";
const AT: &str = "at";
const STATES: &str = "states";
const CELLS: &str = "cells";
const IDS: &str = "ids";
const DATA: &str = "data";
const REST_ID: &str = "rest_id";
const REST_DATA: &str = "rest";
/// The key in an anchor's data here, if it turned.
const TURNED: &str = "turned";
const NAMES: &str = "names";
const SHARED: &str = "shared";
const CARTS: &str = "carts";
const CARGO: &str = "cargo";
const TRADES: &str = "trades";
const TAKEN: &str = "taken";
const ID: &str = "id";
const ITEM: &str = "item";
const COUNT: &str = "count";

/// A block as a change left it: its state and its block entity's data.
#[derive(Clone)]
struct Block {
    state: Rc<str>,
    data: Option<Compound>,
}

/// What structures did to a level since it was last published.
#[derive(Default)]
struct Touched {
    cells: BTreeSet<[i32; 3]>,
    /// The items a machine took from stores there, each as one of it is saved.
    taken: Vec<Taken<Compound>>,
    columns: BTreeSet<Column>,
    names: BTreeSet<i64>,
    of_cart: bool,
}

thread_local! {
    static LOGS: RefCell<Vec<Log<Block, Compound>>> = const { RefCell::new(Vec::new()) };
    static TOUCHED: RefCell<HashMap<usize, Touched>> = RefCell::new(HashMap::new());
    /// Cells brought up to the log, whose notices are still to come, with their new states.
    static PUT_RIGHT: RefCell<HashMap<(usize, [i32; 3]), BlockState>> = RefCell::new(HashMap::new());
    /// What stores brought up to the log still hold of what was taken from them, by level.
    static OWED: RefCell<HashMap<usize, Vec<Taken<Compound>>>> = RefCell::new(HashMap::new());
    static STATE_TEXTS: RefCell<HashMap<u32, Rc<str>>> = RefCell::new(HashMap::new());
    /// The world's folder: a column is written where the world can't be asked for it.
    static FOLDER: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    /// Whether a level's tick runs.
    static IN_TICK: Cell<bool> = const { Cell::new(false) };
    /// The world's times the file goes with.
    static WORLD_TIMES: Cell<Times> = const { Cell::new(Times([0; 2])) };
    /// Whether the file is there.
    static FILED: Cell<bool> = const { Cell::new(false) };
    /// Whether the railway's file has a log.
    static EMBEDDED: Cell<bool> = const { Cell::new(false) };
    /// Whether that is the later one.
    static NEWER: Cell<bool> = const { Cell::new(false) };
    /// Whether the railway's file is to have the log, and before the log's own file: trains were
    /// changed by what both say.
    static RAILWAY_FIRST: Cell<bool> = const { Cell::new(false) };
}

fn with_log<R>(dim: usize, f: impl FnOnce(&mut Log<Block, Compound>) -> R) -> R {
    LOGS.with_borrow_mut(|logs| {
        if logs.len() <= dim {
            logs.resize_with(dim + 1, Log::default);
        }
        f(&mut logs[dim])
    })
}

pub(crate) fn forget() {
    LOGS.with_borrow_mut(Vec::clear);
    cart_log::forget();
    trades::forget();
    TOUCHED.with_borrow_mut(HashMap::clear);
    PUT_RIGHT.with_borrow_mut(HashMap::clear);
    OWED.with_borrow_mut(HashMap::clear);
    STATE_TEXTS.with_borrow_mut(HashMap::clear);
    FOLDER.take();
    FILED.set(false);
    EMBEDDED.set(false);
    NEWER.set(false);
    RAILWAY_FIRST.set(false);
    IN_TICK.set(false);
}

fn touched<R>(dim: usize, f: impl FnOnce(&mut Touched) -> R) -> R {
    TOUCHED.with_borrow_mut(|t| f(t.entry(dim).or_default()))
}

/// A structure took the block at each of `cells` of level `dim` or set one down there, or `cells`
/// are where its anchor is.
pub(crate) fn touch(dim: usize, cells: impl IntoIterator<Item = [i32; 3]>) {
    touched(dim, |t| t.cells.extend(cells));
}

/// A machine on a cart placed the blocks at `cells` of level `dim` out of what it carries.
pub(super) fn touch_of_cart(dim: usize, cells: impl IntoIterator<Item = [i32; 3]>) {
    touched(dim, |t| {
        t.cells.extend(cells);
        t.of_cart = true;
    });
}

/// Column `c` of level `dim` has change `id`, whose other half is on a cart.
pub(crate) fn names(dim: usize, c: Column, id: i64) {
    with_log(dim, |l| l.came(c, id));
    persist::mark_unsaved(dim, c);
}

/// A machine took `taken` from stores of level `dim`, in the change its cells are in.
pub(crate) fn touch_taken(dim: usize, taken: impl IntoIterator<Item = Taken<Compound>>) {
    touched(dim, |t| t.taken.extend(taken));
}

/// Super glue of level `dim` went with a structure or came back with one.
pub(super) fn touch_glue(dim: usize, glue: &Glue) {
    let (x, z) = glue.column();
    touched(dim, |t| t.columns.insert([x, z]));
}

/// The structure that waited as `id`, its anchor at `pos` gone, lands.
pub(super) fn touch_removed(dim: usize, pos: [i32; 3], id: i64) {
    touched(dim, |t| {
        t.cells.insert(pos);
        t.names.insert(-id);
    });
}

/// A cart just took a structure from level `lv` or put it down: the change that is, in the saved
/// data and the log at once. The structure on the cart goes to the game's file for entities, which
/// is written at another moment than the columns.
pub(super) fn cart_change(lv: &mut ServerLevel<'_>) -> i64 {
    touched(lv.dim, |t| t.of_cart = true);
    persist::publish(lv);
    published(lv).unwrap_or_else(super::kept::new_id)
}

/// Whether the log has what is at `pos`.
#[cfg(test)]
pub(crate) fn has(dim: usize, pos: [i32; 3]) -> bool {
    with_log(dim, |l| {
        l.columns()
            .any(|(c, left)| c == column(pos) && left.cells.contains_key(&pos))
    })
}

/// What the log says was taken from the store at `pos`.
#[cfg(test)]
pub(crate) fn taken_from(dim: usize, pos: [i32; 3]) -> Vec<Taken<Compound>> {
    with_log(dim, |l| {
        let all = l.columns().flat_map(|(_, left)| &left.taken);
        let here = all.filter(|t| t.1.at == pos);
        here.map(|t| t.1.clone()).collect()
    })
}

/// What the log has of column `c` besides its blocks.
#[cfg(test)]
pub(crate) fn rest_of(dim: usize, c: Column) -> Option<Compound> {
    with_log(dim, |l| {
        let left = l.columns().find(|(at, _)| *at == c)?.1;
        left.rest.as_ref().map(|r| r.1.clone())
    })
}

/// What a train took from level `lv` or gave back to it just now is its change `id`: in the saved
/// data and the log at once, blocks with what they hold, for the railway's file to have with the
/// train.
pub(crate) fn train_changed(lv: &mut ServerLevel<'_>, id: i64) {
    touched(lv.dim, |t| t.names.insert(id));
    persist::publish(lv);
    published(lv);
}

/// The log for the railway's file `data`, written now, unless the log's own file has all of it.
/// Whether it went in.
pub(crate) fn to_railway(data: &mut Compound) -> bool {
    let wanted = LOGS.with_borrow(|logs| {
        let unfiled =
            || cart_log::is_unfiled() || trades::is_unfiled() || logs.iter().any(Log::is_unfiled);
        RAILWAY_FIRST.get() || !is_empty(logs) && (NEWER.get() || unfiled())
    });
    if wanted {
        let log = LOGS.with_borrow(|logs| to_nbt(logs));
        data.insert(IN_RAILWAY.into(), Tag::Compound(log));
    }
    wanted
}

/// The railway's file was written, with the log or without.
pub(crate) fn railway_written(with_log: bool) {
    EMBEDDED.set(with_log);
    NEWER.set(with_log);
    if with_log {
        RAILWAY_FIRST.set(false);
        filed();
        // Its own file too: 0.2.8 knows only that one.
        file();
    } else {
        remove_empty();
    }
}

/// Outside its level's tick, which publishes as it ends, what a structure took or set down is in
/// the saved data at once: the game may write the columns before that.
pub(crate) fn publish_landed(lv: &mut ServerLevel<'_>) {
    if !IN_TICK.get() && TOUCHED.with_borrow(|t| t.contains_key(&lv.dim)) {
        persist::publish(lv);
        published(lv);
    }
}

fn text(lv: &ServerLevel<'_>, state: u32) -> Option<Rc<str>> {
    if let Some(text) = STATE_TEXTS.with_borrow(|t| t.get(&state).cloned()) {
        return Some(text);
    }
    let text: Rc<str> = state_text(&*lv.host, state)?.into();
    STATE_TEXTS.with_borrow_mut(|t| t.insert(state, text.clone()));
    Some(text)
}

fn rest(data: &Compound) -> Compound {
    let own = |k: &str| Some((k.into(), data.get(&k.into())?.clone()));
    REST.into_iter().filter_map(own).collect()
}

/// `lv` was published with no change of a structure's half done: what they did to it since the last
/// time goes in the log as it is now. The change that is.
fn published(lv: &mut ServerLevel<'_>) -> Option<i64> {
    let dim = lv.dim;
    let t = TOUCHED.with_borrow_mut(|t| t.remove(&dim))?;
    let cells: Vec<_> = t
        .cells
        .into_iter()
        .filter(|p| lv.is_loaded(*p))
        .filter_map(|p| {
            let state = text(lv, num(lv.block_state(p)?))?;
            let entity = lv.host.block_entity(lv.level, p);
            let mut data = entity.and_then(|e| entity_data::saved(lv, p, e));
            // How a block turns is its network's: the log has only that an anchor did.
            if let Some(data) = &mut data {
                let turned = saved_turning(data, p);
                data.retain(|k, _| !network_key(&k.to_string_lossy()));
                if turned && lv.create_block(p).is_some_and(assembles_by_speed) {
                    data.insert(TURNED.into(), Tag::Byte(1));
                }
            }
            Some((p, Block { state, data }))
        })
        .collect();
    let columns: BTreeSet<Column> = cells.iter().map(|c| column(c.0)).chain(t.columns).collect();
    let mut rests = Vec::new();
    for c in columns {
        if lv.is_loaded([c[0] << 4, 0, c[1] << 4]) {
            rests.push((c, rest(&persist::read(lv, c))));
        }
    }
    let mut taken = t.taken;
    taken.retain(|t| lv.is_loaded(t.at));
    let change = Change {
        cells,
        taken,
        rests,
        names: t.names,
        of_cart: t.of_cart,
    };
    let id = super::kept::new_id();
    with_log(dim, |l| l.changed(id, change));
    Some(id)
}

/// Column `chunk` of level `dim` is written now: the last change it has, for its data. The log
/// is on disk before it where it has to be.
pub(crate) fn written(dim: usize, chunk: Column) -> Option<impl FnOnce(&mut Compound)> {
    let cart_first = cart_log::column_written(dim, chunk) | trades::column_written(dim, chunk);
    let write = with_log(dim, |l| l.write(chunk))?;
    if write.log_first || cart_first {
        file();
    }
    Some(move |data: &mut Compound| {
        data.insert(CHANGED.into(), Tag::Long(write.name));
    })
}

/// What trains hold was put right by the log: it is to be on disk without that in the same write
/// as they are.
pub(crate) fn filed_is_old() {
    RAILWAY_FIRST.set(true);
}

/// One of the game's files is about to be written: what it has is older than the log then.
pub(crate) fn file_first() {
    if cart_log::is_unfiled() || trades::is_unfiled() {
        file();
    }
}

pub(super) fn chunk_data_save(dim: usize, chunk: Column, data: &mut Compound) {
    if let Some(name) = with_log(dim, |l| l.name(chunk)) {
        data.insert(CHANGED.into(), Tag::Long(name));
    }
}

fn name_of(data: &Compound) -> i64 {
    let Some(Tag::Long(id)) = data.get(&CHANGED.into()) else {
        return 0;
    };
    super::kept::known(*id);
    *id
}

pub(super) fn chunk_load(dim: usize, chunk: Column, data: &Compound) {
    if data.contains_key(&CHANGED.into()) {
        with_log(dim, |l| l.came(chunk, name_of(data)));
    }
}

/// A world save begins: the file goes with the time it writes too.
pub(crate) fn world_save_start(now: i64) {
    file_first();
    let times = WORLD_TIMES.get().save_starts(now);
    if WORLD_TIMES.replace(times) != times && (FILED.get() || NEWER.get()) {
        file();
    }
}

/// A world save ended.
pub(crate) fn world_saved(flushed: bool) {
    LOGS.with_borrow_mut(|logs| logs.iter_mut().for_each(|l| l.saved(flushed)));
    let fewer_carts = cart_log::saved(flushed);
    trades::saved(flushed);
    remove_empty();
    if FILED.get() && fewer_carts {
        // One on disk that says a cart carries what became an item since would put it down again.
        file();
    }
}

fn is_empty(logs: &[Log<Block, Compound>]) -> bool {
    cart_log::is_empty() && trades::is_empty() && logs.iter().all(Log::is_empty)
}

fn filed() {
    LOGS.with_borrow_mut(|logs| logs.iter_mut().for_each(Log::filed));
    cart_log::filed();
    trades::filed();
}

fn remove_empty() {
    if !LOGS.with_borrow(|logs| is_empty(logs)) {
        return;
    }
    if EMBEDDED.get() {
        // Without this file the older one would count.
        crate::glue::trains::railway_data::mark_unsaved();
    } else if FILED.get()
        && FOLDER.with_borrow(|f| f.as_ref().is_some_and(|f| world_data::remove(f, FILE)))
    {
        FILED.set(false);
    }
}

pub(crate) fn file() {
    if RAILWAY_FIRST.get() {
        return;
    }
    let data = LOGS.with_borrow(|logs| to_nbt(logs));
    let written =
        FOLDER.with_borrow(|f| f.as_ref().is_some_and(|f| world_data::put(f, FILE, data)));
    if written {
        FILED.set(true);
        NEWER.set(false);
        filed();
    }
}

fn to_nbt(logs: &[Log<Block, Compound>]) -> Compound {
    let levels = logs.iter().enumerate().filter(|(_, l)| !l.is_empty());
    let levels = levels.filter_map(|(dim, log)| {
        let columns = log
            .columns()
            .map(|(c, left)| Tag::Compound(column_nbt(c, left)));
        Some(Tag::Compound(Compound::from([
            (LEVEL.into(), Tag::String(level_id(dim)?.as_str().into())),
            (COLUMNS.into(), Tag::List(columns.collect())),
        ])))
    });
    Compound::from([
        (SERIAL.into(), Tag::Long(super::kept::new_id())),
        (TIMES.into(), Tag::LongArray(WORLD_TIMES.get().0.to_vec())),
        (LEVELS.into(), Tag::List(levels.collect())),
        (CARTS.into(), cart_log::to_nbt()),
        (CARGO.into(), cart_log::cargo_to_nbt()),
        (TRADES.into(), trades::to_nbt()),
    ])
}

fn column_nbt(at: Column, left: &Left<Block, Compound>) -> Compound {
    let mut states: Vec<Rc<str>> = Vec::new();
    let mut known: HashMap<Rc<str>, i32> = HashMap::new();
    let (mut cells, mut ids, mut data) = (Vec::new(), Vec::new(), Vec::new());
    for (i, (p, (id, block))) in (0..).zip(&left.cells) {
        let state = *known.entry(block.state.clone()).or_insert_with(|| {
            states.push(block.state.clone());
            states.len() as i32 - 1
        });
        cells.extend([p[0], p[1], p[2], state]);
        ids.push(*id);
        if let Some(d) = &block.data {
            data.push(Tag::Compound(Compound::from([
                (AT.into(), Tag::Int(i)),
                (DATA.into(), Tag::Compound(d.clone())),
            ])));
        }
    }
    let states = states.iter().map(|s| Tag::String((&**s).into())).collect();
    let mut c = Compound::from([
        (AT.into(), Tag::IntArray(at.to_vec())),
        (STATES.into(), Tag::List(states)),
        (CELLS.into(), Tag::IntArray(cells)),
        (IDS.into(), Tag::LongArray(ids)),
        (DATA.into(), Tag::List(data)),
    ]);
    if !left.taken.is_empty() {
        let taken = left.taken.iter().map(|(id, t)| {
            Tag::Compound(Compound::from([
                (ID.into(), Tag::Long(*id)),
                (AT.into(), Tag::IntArray(t.at.to_vec())),
                (ITEM.into(), Tag::Compound(t.item.clone())),
                (COUNT.into(), Tag::Long(t.count)),
            ]))
        });
        c.insert(TAKEN.into(), Tag::List(taken.collect()));
    }
    if let Some((id, rest)) = &left.rest {
        c.insert(REST_ID.into(), Tag::Long(*id));
        c.insert(REST_DATA.into(), Tag::Compound(rest.clone()));
    }
    if !left.names.is_empty() {
        let names = left.names.iter().flat_map(|(id, name)| [*id, *name]);
        c.insert(NAMES.into(), Tag::LongArray(names.collect()));
    }
    if !left.shared.is_empty() {
        let shared = left.shared.iter().flat_map(|(id, columns)| [*id, *columns]);
        c.insert(SHARED.into(), Tag::LongArray(shared.collect()));
    }
    c
}

fn taken_from_nbt(t: &Tag) -> Option<(i64, Taken<Compound>)> {
    let Tag::Compound(t) = t else { return None };
    let (Tag::Long(id), Tag::IntArray(at), Tag::Compound(item), Tag::Long(count)) = (
        t.get(&ID.into())?,
        t.get(&AT.into())?,
        t.get(&ITEM.into())?,
        t.get(&COUNT.into())?,
    ) else {
        return None;
    };
    let (at, item, count) = (at.as_slice().try_into().ok()?, item.clone(), *count);
    Some((*id, Taken { at, item, count }))
}

fn column_from_nbt(c: &Compound) -> Option<(Column, Left<Block, Compound>)> {
    let Some(Tag::IntArray(at)) = c.get(&AT.into()) else {
        return None;
    };
    let at: Column = at.as_slice().try_into().ok()?;
    let (Some(Tag::List(states)), Some(Tag::IntArray(cells)), Some(Tag::LongArray(ids))) = (
        c.get(&STATES.into()),
        c.get(&CELLS.into()),
        c.get(&IDS.into()),
    ) else {
        return None;
    };
    let states: Vec<Rc<str>> = states
        .iter()
        .map(|t| match t {
            Tag::String(s) => Some(Rc::from(&*s.to_string_lossy())),
            _ => None,
        })
        .collect::<Option<_>>()?;
    let mut data: HashMap<i32, &Compound> = HashMap::new();
    if let Some(Tag::List(list)) = c.get(&DATA.into()) {
        for t in list {
            let Tag::Compound(t) = t else { continue };
            if let (Some(Tag::Int(i)), Some(Tag::Compound(d))) =
                (t.get(&AT.into()), t.get(&DATA.into()))
            {
                data.insert(*i, d);
            }
        }
    }
    let mut left = Left::default();
    for (i, (&[x, y, z, state], id)) in (0..).zip(cells.as_chunks::<4>().0.iter().zip(ids)) {
        let block = Block {
            state: states.get(usize::try_from(state).ok()?)?.clone(),
            data: data.get(&i).map(|d| (*d).clone()),
        };
        left.cells.insert([x, y, z], (*id, block));
    }
    if let Some(Tag::List(taken)) = c.get(&TAKEN.into()) {
        left.taken = taken.iter().filter_map(taken_from_nbt).collect();
    }
    if let (Some(Tag::Long(id)), Some(Tag::Compound(rest))) =
        (c.get(&REST_ID.into()), c.get(&REST_DATA.into()))
    {
        left.rest = Some((*id, rest.clone()));
    }
    let pairs = |key: &str| match c.get(&key.into()) {
        Some(Tag::LongArray(l)) => l.as_chunks::<2>().0,
        _ => &[],
    };
    left.names = pairs(NAMES).iter().map(|n| (n[0], n[1])).collect();
    left.shared = pairs(SHARED).iter().map(|n| (n[0], n[1])).collect();
    Some((at, left))
}

/// The world opens with the log as it is now.
#[cfg(test)]
pub(crate) fn reopened() {
    let data = LOGS.with_borrow(|logs| to_nbt(logs));
    forget();
    read_levels(&data);
}

/// The world opened, before any of its columns: what the last game left.
pub(crate) fn world_opened(host: &dyn ServerHost) {
    let overworld = host.level("minecraft:overworld");
    let now = overworld.and_then(|l| l.game_time(host));
    WORLD_TIMES.set(Times::opened(now.unwrap_or(0)));
    let folder = world_data::folder(host);
    let filed = folder.as_deref().and_then(|f| read_back(f, now));
    FILED.set(filed.is_some());
    FOLDER.set(folder);
    // One that can't be read is told of as the railway opens.
    let railway = crate::glue::trains::railway_data::peek(host).unwrap_or_default();
    let embedded = match railway.get(&IN_RAILWAY.into()) {
        Some(Tag::Compound(log)) if goes_with(log, now) => Some(log),
        _ => None,
    };
    EMBEDDED.set(embedded.is_some());
    let filed_first = filed.as_ref().map(serial) >= embedded.map(serial);
    NEWER.set(!filed_first);
    let data = if filed_first {
        filed.as_ref()
    } else {
        embedded
    };
    if let Some(data) = data {
        read_levels(data);
    }
    for (dim, columns) in crate::glue::trains::changes::world_opened(host, &railway) {
        with_log(dim, |l| columns.into_iter().for_each(|c| l.expect(c)));
    }
}

/// A higher number for a later log; one without it is as late as its last change.
fn serial(data: &Compound) -> i64 {
    if let Some(Tag::Long(n)) = data.get(&SERIAL.into()) {
        super::kept::known(*n);
        return *n;
    }
    let Some(Tag::List(levels)) = data.get(&LEVELS.into()) else {
        return 0;
    };
    let columns = levels.iter().filter_map(|t| match t {
        Tag::Compound(t) => t.get(&COLUMNS.into()),
        _ => None,
    });
    let columns = columns.flat_map(|t| match t {
        Tag::List(l) => l.as_slice(),
        _ => &[],
    });
    let last = columns.filter_map(|c| match c {
        Tag::Compound(c) => Some(column_from_nbt(c)?.1.last()),
        _ => None,
    });
    last.max().unwrap_or(0)
}

fn read_levels(data: &Compound) {
    trades::read_back(data.get(&TRADES.into()));
    cart_log::read_back(data.get(&CARTS.into()));
    cart_log::read_cargo_back(data.get(&CARGO.into()));
    let Some(Tag::List(levels)) = data.get(&LEVELS.into()) else {
        return;
    };
    for t in levels {
        let Tag::Compound(t) = t else { continue };
        let (Some(Tag::String(level)), Some(Tag::List(columns))) =
            (t.get(&LEVEL.into()), t.get(&COLUMNS.into()))
        else {
            continue;
        };
        let Some(dim) = level_index(&level.to_string_lossy()) else {
            continue;
        };
        for c in columns {
            let read = match c {
                Tag::Compound(c) => column_from_nbt(c),
                _ => None,
            };
            match read {
                Some((c, left)) => {
                    super::kept::known(left.last());
                    with_log(dim, |l| l.read(c, left));
                }
                None => crate::create_log!("[create] skipped a damaged column of {FILE}"),
            }
        }
    }
}

/// The file in the world's folder `dir`, if it is this world's as it was saved at `now`.
fn read_back(dir: &Path, now: Option<i64>) -> Option<Compound> {
    let data = world_data::read(dir, FILE).unwrap_or_else(|e| {
        log::error!("create: {FILE} can't be read, so structures a crash tore stay so: {e}");
        world_data::put_aside(dir, FILE);
        None
    })?;
    if goes_with(&data, now) {
        return Some(data);
    }
    log::warn!("create: the world went on without {FILE}, so it is left out");
    world_data::remove(dir, FILE);
    None
}

/// Whether the log in `data` is the world's as it was saved at `now`.
fn goes_with(data: &Compound, now: Option<i64>) -> bool {
    let times = match data.get(&TIMES.into()) {
        Some(Tag::LongArray(t)) => t.as_slice().try_into().ok().map(Times),
        _ => None,
    };
    times.zip(now).is_some_and(|(t, now)| t.fits(now))
}

/// Whether column `chunk` of level `dim` is yet to be brought up to the log: the mod reads it once
/// it is.
pub(crate) fn awaited(dim: usize, chunk: Column) -> bool {
    LOGS.with_borrow(|logs| logs.get(dim).is_some_and(|l| l.is_unread(chunk)))
}

/// As level `lv`'s first turn begins: each column of the log that is torn from another on disk
/// is brought up to it, then all are read. Blocks a train took that the log says nothing of, as an
/// older version left them, go in the same write.
pub(crate) fn put_right(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    for c in cart_log::telling(dim)
        .into_iter()
        .chain(trades::telling(dim))
    {
        with_log(dim, |l| l.expect(c));
    }
    let unread = with_log(dim, |l| l.unread());
    if unread.is_empty() {
        trades::settle(lv);
        return;
    }
    let mut there = Vec::new();
    for c in unread {
        let corner = [c[0] << 4, 0, c[1] << 4];
        super::load_columns(lv, &[(corner, 0)]);
        if lv.is_loaded(corner) {
            there.push((c, persist::read(lv, c)));
        }
    }
    let on_disk: BTreeMap<_, _> = there
        .iter()
        .map(|(c, data)| {
            let by_trains = with_log(dim, |l| l.last_by_trains(*c, super::kept::named(data)));
            (*c, name_of(data).max(by_trains))
        })
        .collect();
    let told = cart_log::told(dim, &on_disk);
    let (torn, left_out) = with_log(dim, |l| l.compare(&on_disk));
    let cells = torn.values().flat_map(|left| &left.cells);
    trades::told(dim, &on_disk, cells.map(|(p, (id, _))| (*p, *id)));
    let has: BTreeMap<Column, BTreeSet<i64>> = there
        .iter()
        .map(|(c, data)| {
            let brought = torn.get(c).into_iter().flat_map(|left| &left.names);
            let named = super::kept::named(data).iter().copied();
            (*c, named.chain(brought.map(|n| n.1)).collect())
        })
        .collect();
    let mut cells: BTreeMap<Column, BTreeMap<[i32; 3], Block>> = BTreeMap::new();
    for (c, left) in &torn {
        let blocks = left.cells.iter().map(|(p, (_, block))| (*p, block.clone()));
        cells.insert(*c, blocks.collect());
    }
    let left_by_trains = {
        let state = |p: [i32; 3]| match cells.get(&column(p)).and_then(|c| c.get(&p)) {
            Some(block) => unnum(state_of_text(&*lv.host, &block.state)?),
            None => lv.block_state(p),
        };
        let logged = |p: [i32; 3]| Some(torn.get(&column(p))?.cells.get(&p)?.0);
        crate::glue::trains::changes::recover(lv, &has, state, logged)
    };
    for (p, state) in &left_by_trains.cleared {
        if let Some(state) = text(lv, num(*state)) {
            let block = Block { state, data: None };
            cells.entry(column(*p)).or_default().insert(*p, block);
        }
    }
    let taken: Vec<[i32; 3]> = left_by_trains.cleared.iter().map(|c| c.0).collect();
    let names = torn.values().flat_map(|left| &left.names);
    let waited: BTreeSet<i64> = names.map(|n| -n.1).filter(|id| *id > 0).collect();
    for (c, data) in &mut there {
        let c = *c;
        let mut changed = super::kept::landed_since(data, &waited);
        if let Some(cells) = cells.get(&c) {
            bring_up(lv, cells);
        }
        if let Some(left) = torn.get(&c) {
            if let Some((_, rest)) = &left.rest {
                for key in REST {
                    let own = rest.get(&key.into()).cloned();
                    crate::glue::put_or_remove(data, key, own);
                }
            }
            let trains = left.names.iter().map(|n| n.1).filter(|id| *id > 0);
            super::kept::name_landed(data, trains);
            data.insert(CHANGED.into(), Tag::Long(left.last()));
            with_log(dim, |l| l.came(c, left.last()));
            changed = true;
        }
        if left_by_trains.lacking.contains(&c) {
            changed |= super::actors::glue_taken(data, &taken);
        }
        if changed {
            if let Some(key) = column_key()
                && let Err(e) = key.set(&mut *lv.host, Holder::Chunk(c), std::mem::take(data))
            {
                crate::create_log!("[create] column {c:?} of {}: {e:?}", lv.dimension);
            }
            persist::mark_unsaved(dim, c);
        }
    }
    trades::settle(lv);
    if left_out || told {
        // Changes made from now on would look like the ones left out reached the disk.
        file();
        remove_empty();
    }
    for (c, _) in there {
        crate::glue::column_came(lv, c);
    }
    crate::glue::trains::changes::put_back(dim);
    let owed = torn.into_values().flat_map(|left| left.taken);
    let owed: Vec<_> = owed.map(|t| t.1).collect();
    // Now, as the game may unload a column within the tick, and it names the change already.
    let late = crate::glue::schematics::collect(lv, &owed);
    if !late.is_empty() {
        OWED.with_borrow_mut(|o| o.entry(dim).or_default().extend(late));
    }
}

/// What is still to go from the stores of level `lv` that are loaded, once: those a mod answers
/// for, which may do so only after their first tick. Any other waits until its column comes.
pub(crate) fn owed(lv: &ServerLevel<'_>) -> Vec<Taken<Compound>> {
    let Some(all) = OWED.with_borrow_mut(|o| o.remove(&lv.dim)) else {
        return Vec::new();
    };
    let (here, away): (Vec<_>, Vec<_>) = all.into_iter().partition(|t| lv.is_loaded(t.at));
    if !away.is_empty() {
        OWED.with_borrow_mut(|o| o.insert(lv.dim, away));
    }
    here
}

/// Whether a structure moves on the anchor that has `data`.
fn moves(data: &Compound) -> bool {
    let mut keys = super::STRUCTURES.iter();
    keys.any(|(_, key)| data.contains_key(&(*key).into()))
}

/// The blocks `cells` as they were then, with what they held. Nothing drops and no neighbour
/// hears of it: the game goes on from a column it might have written. A block that was there turns
/// as the column says, as what drives it does, and any other as one just placed.
fn bring_up(lv: &mut ServerLevel<'_>, cells: &BTreeMap<[i32; 3], Block>) {
    let flags = UPDATE_CLIENTS
        | BlockUpdateFlags::KNOWN_SHAPE
        | BlockUpdateFlags::MOVE_BY_PISTON
        | BlockUpdateFlags::SUPPRESS_DROPS
        | BlockUpdateFlags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS;
    for (p, block) in cells {
        let Some(state) = state_of_text(&*lv.host, &block.state) else {
            crate::create_log!("[create] no block {} for {p:?}", block.state);
            continue;
        };
        let Some(new) = unnum(state) else { continue };
        let old = lv.block_state(*p);
        let same = old
            .and_then(|old| text(lv, num(old)))
            .is_some_and(|old| states::split(&old).0 == states::split(&block.state).0);
        let on_disk = lv
            .host
            .block_entity(lv.level, *p)
            .filter(|_| same)
            .and_then(|e| e.data(&*lv.host));
        if old != Some(new) {
            PUT_RIGHT.with_borrow_mut(|m| m.insert((lv.dim, *p), new));
            let written = lv.level.set_block(&mut *lv.host, *p, new, flags);
            if !matches!(written, Ok(true)) {
                crate::create_log!("[create] {p:?} could not be put right: {written:?}");
                PUT_RIGHT.with_borrow_mut(|m| m.remove(&(lv.dim, *p)));
                continue;
            }
        }
        let of_create = lv.create_block(*p);
        let mut data = block.data.clone();
        let turned = data
            .as_mut()
            .is_some_and(|d| d.remove(&TURNED.into()).is_some());
        let starts = || !turned && on_disk.as_ref().is_some_and(|d| saved_turning(d, *p));
        // Its speed may not be the one it was assembled at, or it turns on disk and stood in the
        // log: it looks again, as when its speed changes.
        if let Some(data) = &mut data
            && of_create.is_some_and(assembles_by_speed)
            && (moves(data) || starts())
        {
            data.insert(super::ASSEMBLE.into(), Tag::Byte(1));
        }
        if let Some(data) = &data
            && let Some(entity) = lv.host.block_entity(lv.level, *p)
        {
            // A windmill turns by what it carries, not by what drives it.
            let windmill = of_create == Some(create_engine::Block::WindmillBearing);
            let turning = on_disk.filter(|d| !windmill || moves(d) == moves(data));
            let turning = turning.into_iter().flatten();
            let turning = turning.filter(|(k, _)| network_key(&k.to_string_lossy()));
            let whole = data.clone().into_iter().chain(turning).collect();
            let _ = entity.replace_data(&mut *lv.host, whole);
            super::ropes::given(|q| lv.block_state(q), lv.dim, *p, data);
        }
        entity_data::put_right(lv, *p, of_create.zip(data.as_ref()));
        super::hinge::put_right(lv.dim, *p, data.as_ref());
    }
}

/// The notice of a write at `pos` of level `dim` that left `new` there: whether it was
/// [`bring_up`]'s, which the mod read already.
pub(crate) fn was_put_right(dim: usize, pos: [i32; 3], new: BlockState) -> bool {
    PUT_RIGHT.with_borrow_mut(|m| !m.is_empty() && m.remove(&(dim, pos)) == Some(new))
}

/// The mod's part of a level's tick begins.
pub(crate) fn tick_begins() {
    IN_TICK.set(true);
}

/// Level `lv`'s tick was published: the notices of its beginning came too.
pub(crate) fn tick_ended(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    published(lv);
    IN_TICK.set(false);
    PUT_RIGHT.with_borrow_mut(|m| m.retain(|(d, _), _| *d != dim));
}
