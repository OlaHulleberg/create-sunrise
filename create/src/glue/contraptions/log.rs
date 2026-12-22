//! What structures took from the columns or set down in them, kept until it is on disk
//! (`create_engine::structure_log`), in a file of the world's folder written before the first
//! column that has a change others share. As a world opens, a column on disk from before such a
//! change is brought up to it before the mod reads the column, as if the game had written it then.

use super::{num, state_of_text, state_text, unnum};
use crate::glue::entity_data;
use crate::glue::kinetics::network_key;
use crate::glue::persist::{self, column_key};
use crate::glue::server::{ServerLevel, UPDATE_CLIENTS};
use crate::glue::states;
use crate::glue::world::{level_id, level_index};
use crate::glue::world_data;
use crate::platform::{BlockState, BlockUpdateFlags, Compound, Holder, ServerHost, Tag};
use create_engine::glue::Glue;
use create_engine::kept::column;
use create_engine::structure_log::{Change, Left, Log};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::rc::Rc;

type Column = [i32; 2];

const FILE: &str = "structures.nbt";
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
const NAMES: &str = "names";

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
    columns: BTreeSet<Column>,
    names: BTreeSet<i64>,
}

thread_local! {
    static LOGS: RefCell<Vec<Log<Block, Compound>>> = const { RefCell::new(Vec::new()) };
    static TOUCHED: RefCell<HashMap<usize, Touched>> = RefCell::new(HashMap::new());
    /// Cells brought up to the log, whose notices are still to come, with their new states.
    static PUT_RIGHT: RefCell<HashMap<(usize, [i32; 3]), BlockState>> = RefCell::new(HashMap::new());
    static STATE_TEXTS: RefCell<HashMap<u32, Rc<str>>> = RefCell::new(HashMap::new());
    /// The world's folder: a column is written where the world can't be asked for it.
    static FOLDER: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    /// Whether a level's tick runs.
    static IN_TICK: Cell<bool> = const { Cell::new(false) };
    /// Whether the file is there.
    static FILED: Cell<bool> = const { Cell::new(false) };
}

fn with_log<R>(dim: usize, f: impl FnOnce(&mut Log<Block, Compound>) -> R) -> R {
    LOGS.with_borrow_mut(|logs| {
        if logs.len() <= dim {
            logs.resize_with(dim + 1, Log::default);
        }
        f(&mut logs[dim])
    })
}

pub(super) fn forget() {
    LOGS.with_borrow_mut(Vec::clear);
    TOUCHED.with_borrow_mut(HashMap::clear);
    PUT_RIGHT.with_borrow_mut(HashMap::clear);
    STATE_TEXTS.with_borrow_mut(HashMap::clear);
    FOLDER.take();
    FILED.set(false);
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

/// `cells` changed for a cart, whose own data another file has: the log has nothing of them.
pub(crate) fn leave_to_cart(dim: usize, cells: impl IntoIterator<Item = [i32; 3]>) {
    let cells: Vec<_> = cells.into_iter().collect();
    TOUCHED.with_borrow_mut(|t| {
        if let Some(t) = t.get_mut(&dim) {
            for p in &cells {
                t.cells.remove(p);
            }
        }
    });
    with_log(dim, |l| l.forget(cells));
}

/// Change `id` of a train's, which the railway's file has, was to `columns`.
pub(crate) fn name_train(dim: usize, columns: impl IntoIterator<Item = Column>, id: i64) {
    let waits = TOUCHED.with_borrow_mut(|t| {
        let t = t.get_mut(&dim).filter(|t| !t.cells.is_empty());
        t.map(|t| t.names.insert(id)).is_some()
    });
    if !waits {
        with_log(dim, |l| l.named(columns, id));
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
/// time goes in the log as it is now.
fn published(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let Some(t) = TOUCHED.with_borrow_mut(|t| t.remove(&dim)) else {
        return;
    };
    let cells: Vec<_> = t
        .cells
        .into_iter()
        .filter(|p| lv.is_loaded(*p))
        .filter_map(|p| {
            let state = text(lv, num(lv.block_state(p)?))?;
            let entity = lv.host.block_entity(lv.level, p);
            let mut data = entity.and_then(|e| entity_data::saved(lv, p, e));
            // How a block turns is its network's: the log has nothing of it.
            if let Some(data) = &mut data {
                data.retain(|k, _| !network_key(&k.to_string_lossy()));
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
    let change = Change {
        cells,
        rests,
        names: t.names,
    };
    with_log(dim, |l| l.changed(super::kept::new_id(), change));
}

/// Column `chunk` of level `dim` is written now: the last change it has, for its data. The log
/// is on disk before it where it has to be.
pub(crate) fn written(dim: usize, chunk: Column) -> Option<impl FnOnce(&mut Compound)> {
    let write = with_log(dim, |l| l.write(chunk))?;
    if write.log_first {
        file();
    }
    Some(move |data: &mut Compound| {
        data.insert(CHANGED.into(), Tag::Long(write.name));
    })
}

pub(super) fn chunk_data_save(dim: usize, chunk: Column, data: &mut Compound) {
    if let Some(name) = with_log(dim, |l| l.name(chunk)) {
        data.insert(CHANGED.into(), Tag::Long(name));
    }
}

fn name_of(data: &Compound) -> i64 {
    match data.get(&CHANGED.into()) {
        Some(Tag::Long(id)) => *id,
        _ => 0,
    }
}

pub(super) fn chunk_load(dim: usize, chunk: Column, data: &Compound) {
    if data.contains_key(&CHANGED.into()) {
        with_log(dim, |l| l.came(chunk, name_of(data)));
    }
}

/// A world save ended.
pub(super) fn world_saved(flushed: bool) {
    let empty = LOGS.with_borrow_mut(|logs| {
        logs.iter_mut().for_each(|l| l.saved(flushed));
        logs.iter().all(Log::is_empty)
    });
    if empty
        && FILED.get()
        && FOLDER.with_borrow(|f| f.as_ref().is_some_and(|f| world_data::remove(f, FILE)))
    {
        FILED.set(false);
    }
}

fn file() {
    let data = LOGS.with_borrow(|logs| to_nbt(logs));
    let written =
        FOLDER.with_borrow(|f| f.as_ref().is_some_and(|f| world_data::put(f, FILE, data)));
    if written {
        FILED.set(true);
        LOGS.with_borrow_mut(|logs| logs.iter_mut().for_each(Log::filed));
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
    Compound::from([(LEVELS.into(), Tag::List(levels.collect()))])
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
    if let Some((id, rest)) = &left.rest {
        c.insert(REST_ID.into(), Tag::Long(*id));
        c.insert(REST_DATA.into(), Tag::Compound(rest.clone()));
    }
    if !left.names.is_empty() {
        let names = left.names.iter().flat_map(|(id, name)| [*id, *name]);
        c.insert(NAMES.into(), Tag::LongArray(names.collect()));
    }
    c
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
    if let (Some(Tag::Long(id)), Some(Tag::Compound(rest))) =
        (c.get(&REST_ID.into()), c.get(&REST_DATA.into()))
    {
        left.rest = Some((*id, rest.clone()));
    }
    if let Some(Tag::LongArray(names)) = c.get(&NAMES.into()) {
        left.names = names
            .as_chunks::<2>()
            .0
            .iter()
            .map(|n| (n[0], n[1]))
            .collect();
    }
    Some((at, left))
}

/// The world opened, before any of its columns: what the last game left.
pub(super) fn world_opened(host: &dyn ServerHost) {
    let folder = world_data::folder(host);
    let read = folder.as_ref().map(|f| world_data::read(f, FILE));
    let data = match read {
        Some(Ok(data)) => data,
        Some(Err(e)) => {
            // Not written over: it may be read again another time.
            log::error!("create: {FILE} can't be read, so structures a crash tore stay so: {e}");
            return;
        }
        None => None,
    };
    FOLDER.set(folder);
    FILED.set(data.is_some());
    let Some(Tag::List(levels)) = data.as_ref().and_then(|d| d.get(&LEVELS.into())) else {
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
                Some((c, left)) => with_log(dim, |l| l.read(c, left)),
                None => crate::create_log!("[create] skipped a damaged column of {FILE}"),
            }
        }
    }
}

/// Whether column `chunk` of level `dim` is yet to be brought up to the log: the mod reads it once
/// it is.
pub(crate) fn awaited(dim: usize, chunk: Column) -> bool {
    LOGS.with_borrow(|logs| logs.get(dim).is_some_and(|l| l.is_unread(chunk)))
}

/// As level `lv`'s first turn begins: each column of the log that is on disk from before a change
/// is brought up to it, then read.
pub(super) fn put_right(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let unread = with_log(dim, |l| l.unread());
    if unread.is_empty() {
        return;
    }
    let waited: BTreeSet<i64> = with_log(dim, |l| {
        let names = l.columns().flat_map(|(_, left)| &left.names);
        names.map(|n| -n.1).filter(|id| *id > 0).collect()
    });
    let mut there = Vec::new();
    for c in unread {
        let corner = [c[0] << 4, 0, c[1] << 4];
        super::load_columns(lv, &[(corner, 0)]);
        if !lv.is_loaded(corner) {
            continue;
        }
        let mut data = persist::read(lv, c);
        let left = with_log(dim, |l| l.compare(c, name_of(&data)));
        let mut changed = super::kept::landed_since(&mut data, &waited);
        if let Some(left) = left {
            bring_up(lv, &left);
            if let Some((_, rest)) = &left.rest {
                for key in REST {
                    let own = rest.get(&key.into()).cloned();
                    crate::glue::put_or_remove(&mut data, key, own);
                }
            }
            let trains = left.names.iter().map(|n| n.1).filter(|id| *id > 0);
            super::kept::name_landed(&mut data, trains);
            data.insert(CHANGED.into(), Tag::Long(left.last()));
            with_log(dim, |l| l.came(c, left.last()));
            changed = true;
        }
        if changed {
            if let Some(key) = column_key()
                && let Err(e) = key.set(&mut *lv.host, Holder::Chunk(c), data)
            {
                crate::create_log!("[create] column {c:?} of {}: {e:?}", lv.dimension);
            }
            persist::mark_unsaved(dim, c);
        }
        there.push(c);
    }
    for c in there {
        crate::glue::column_came(lv, c);
    }
}

/// The blocks of `left` as they were then, with what they held. Nothing drops and no neighbour
/// hears of it: the game goes on from a column it might have written. A block that was there turns
/// as the column says, as what drives it does, and any other as one just placed.
fn bring_up(lv: &mut ServerLevel<'_>, left: &Left<Block, Compound>) {
    let flags = UPDATE_CLIENTS
        | BlockUpdateFlags::KNOWN_SHAPE
        | BlockUpdateFlags::MOVE_BY_PISTON
        | BlockUpdateFlags::SUPPRESS_DROPS
        | BlockUpdateFlags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS;
    for (p, (_, block)) in &left.cells {
        let Some(state) = state_of_text(&*lv.host, &block.state) else {
            crate::create_log!("[create] no block {} for {p:?}", block.state);
            continue;
        };
        let Some(new) = unnum(state) else { continue };
        let old = lv.block_state(*p);
        let same = old
            .and_then(|old| text(lv, num(old)))
            .is_some_and(|old| states::split(&old).0 == states::split(&block.state).0);
        let turning = lv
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
        // Its speed may not be the one it was assembled at: it looks again, as when that changes.
        if let Some(data) = &mut data
            && of_create.is_some_and(|b| b != create_engine::Block::WindmillBearing)
            && super::STRUCTURES
                .iter()
                .any(|(_, key)| data.contains_key(&(*key).into()))
        {
            data.insert(super::ASSEMBLE.into(), Tag::Byte(1));
        }
        if let Some(data) = &data
            && let Some(entity) = lv.host.block_entity(lv.level, *p)
        {
            let turning = turning.into_iter().flatten();
            let turning = turning.filter(|(k, _)| network_key(&k.to_string_lossy()));
            let whole = data.clone().into_iter().chain(turning).collect();
            let _ = entity.replace_data(&mut *lv.host, whole);
            super::ropes::given(|q| lv.block_state(q), lv.dim, *p, data);
        }
        entity_data::put_right(lv, *p, of_create.zip(data.as_ref()));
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
