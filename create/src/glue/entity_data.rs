//! Create's own block entity fields (`SmartBlockEntity.write` and `read`) in each entity's saved
//! data, through `saveAdditional` and `loadAdditional`, so a chunk save, `/data`, loot and
//! pick-block-with-data all see them.
//!
//! A subsystem writes the fields of its block entities in a column
//! ([`Subsystem::save_entities`]) when the column is published; what it wrote is kept here by
//! entity and given to the entity's `saveAdditional`. The save hook cannot reach the item
//! registry a stack's NBT needs, so the fields are made at publication, which is also when a
//! changed entity is marked for its chunk's next save (`setChanged`). Saved data an entity loads
//! is given to every subsystem ([`Subsystem::load_entity`]) once its column's legacy data is in,
//! as Create's `read` runs before the block entity first ticks.
//!
//! `/clone` asks no `saveAdditional`: it copies the data the game itself holds. So the fields are
//! also kept there, as a copy has them ([`Subsystem::copied`]), when they change.

use super::SUBSYSTEMS;
use super::server::ServerLevel;
use super::states;
use super::subsystem::Subsystem;
use super::world::with_world;
use crate::platform::{
    BlockEntityLoadAdditionalEvent, BlockEntityOnLoadEvent, BlockEntityPart, BlockEntityRef,
    BlockEntitySaveAdditionalEvent, BlockEntityTypeKey, BlockPart, Compound, LevelHost, LevelRef,
    Registrar, Tag,
};
use create_engine::Block;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// What the subsystems write for the block entities of one column, by position.
pub type Entities = BTreeMap<[i32; 3], Compound>;

/// Marks data saved with the fields: what an older version put under the same keys (a drawn
/// filter's id, say) is not read as them, so its column's data stands. Data without it is read
/// unless it came with a column an older version saved (placing with data, `/data` and cloning
/// give a block entity Create's own keys alone, as `loadWithComponents` reads them).
pub(super) const MARKER: &str = "create:fields";

/// A block entity's fields as last published or loaded, and the block they were written for.
#[derive(Clone, Debug, PartialEq)]
struct Record {
    block: Block,
    fields: Compound,
}

/// Data a block entity loaded: its level and position, its fields, and whether they are known
/// to be them ([`loaded`]).
type Loaded = (LevelRef, [i32; 3], Record, bool);

/// What a block held whose data was not read: its level and position, its fields, and whether a
/// command cleared it first.
type Left = (LevelRef, [i32; 3], Record, bool);

/// A block entity the mod was not told of yet: its state's id, its block and its saved data.
#[derive(Clone)]
struct Arrived {
    entity: BlockEntityRef,
    state: u32,
    block: Block,
    data: Compound,
    /// It loaded other data since.
    changed: bool,
}

thread_local! {
    /// The columns whose saved data was read and that [`arrive`] has not seen in the level.
    static COMING: RefCell<BTreeSet<(String, [i32; 2])>> = const { RefCell::new(BTreeSet::new()) };
    /// What [`arrive`] found, until the mod is told of the column.
    static ARRIVED: RefCell<HashMap<(usize, [i32; 3]), Arrived>> = RefCell::new(HashMap::new());
    /// Each level's index and game time at its last publication, for the save hook's live fields.
    static CLOCKS: RefCell<HashMap<LevelRef, (usize, i64)>> = RefCell::new(HashMap::new());
    static RECORDS: RefCell<HashMap<(LevelRef, [i32; 3]), Record>> = RefCell::new(HashMap::new());
    /// Data block entities loaded that the subsystems have not read yet, and whether it is
    /// known to be the fields (saved with the marker, or loaded into an entity that has some).
    static PENDING: RefCell<Vec<Loaded>> = const { RefCell::new(Vec::new()) };
    /// Those of them that were placed: the mark of it ([`moved`]) is gone once they join the level.
    static PLACED: RefCell<HashSet<(LevelRef, [i32; 3])>> = RefCell::new(HashSet::new());
    /// What blocks held that went before their data was read, and is still to drop
    /// ([`Subsystem::drop_unread`]).
    static LEFT: RefCell<Vec<Left>> = const { RefCell::new(Vec::new()) };
    /// Block entities that loaded data and show a filter the world holds: data copied from
    /// another (`/clone`, a structure, pick-block) shows that one's, so it is shown again once read.
    static HELD: RefCell<Vec<(LevelRef, [i32; 3])>> = const { RefCell::new(Vec::new()) };
    /// The block entity the engine's block at each place belongs to.
    static ENTITIES: RefCell<HashMap<(LevelRef, [i32; 3]), BlockEntityRef>> =
        RefCell::new(HashMap::new());
    /// The places whose block entity the game has told the mod of (`block_entity_on_load`).
    static TOLD: RefCell<HashSet<(LevelRef, [i32; 3])>> = RefCell::new(HashSet::new());
}

/// Adds the saved-fields part to block entity type `kind`: every type of Create's has it.
pub fn attach(r: &mut dyn Registrar, kind: &BlockEntityTypeKey) {
    if let Err(e) = r.block_entity_part(kind, SavedFields) {
        crate::create_log!("[create] the saved-fields part was refused: {e:?}");
    }
    super::told::attach(r, kind);
}

fn keys<'a>(
    systems: &'a [&'a dyn Subsystem],
    block: Block,
) -> impl Iterator<Item = &'static str> + 'a {
    systems
        .iter()
        .flat_map(move |s| s.saved_keys(block).iter().copied())
        .chain([MARKER])
}

fn own_fields(systems: &[&dyn Subsystem], block: Block, tag: &Compound) -> Compound {
    keys(systems, block)
        .filter_map(|k| Some((k.into(), tag.get(&k.into())?.clone())))
        .collect()
}

struct SavedFields;

#[crate::platform::sunrise_part]
impl BlockPart for SavedFields {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for SavedFields {
    fn block_entity_save_additional(
        &self,
        level: &dyn LevelHost,
        event: &mut BlockEntitySaveAdditionalEvent<'_>,
    ) {
        let block = level
            .block_state(event.pos)
            .and_then(|s| states::level_block(level, s));
        write_record(SUBSYSTEMS, event.level, event.pos, block, event.tag);
        super::nested::pack_block(event.tag, event.pos);
    }

    fn block_entity_on_load(&self, event: &mut BlockEntityOnLoadEvent<'_>) {
        if let Some((entity, host)) = super::loaded_entity(&mut event.subject)
            && let Some(level) = entity.level(&*host)
            && let Some(pos) = entity.position(&*host)
        {
            ENTITIES.with_borrow_mut(|e| e.insert((level, pos), entity));
            TOLD.with_borrow_mut(|t| t.insert((level, pos)));
        }
    }

    fn block_entity_load_additional(&self, event: &mut BlockEntityLoadAdditionalEvent<'_>) {
        let Some((at, pos, state, entity)) = event
            .subject
            .with_view(|v| (v.level(), v.position(), v.state(), v.handle()))
        else {
            return;
        };
        let level = event.subject.host();
        let Some(block) = states::level_block(level, state) else {
            return;
        };
        let given = super::nested::read(event.tag);
        let given = given.as_ref();
        // `/data` loads what it changed into the entity that is there.
        let new = ENTITIES.with_borrow(|e| e.get(&(at, pos)) != Some(&entity));
        if let Some(dim) = super::world::level_of(at)
            && new
        {
            super::contraptions::ropes::loaded(level, dim, pos, given);
        }
        if let Some(dim) = super::world::level_of(at)
            && !new
        {
            untold_loads(dim, pos);
        }
        attached(at, pos, states::id_or_none(state), entity);
        super::kinetics::data_loaded(at, pos);
        loaded_held(at, pos, block);
        if matches!(block, Block::Chute | Block::SmartChute)
            && let Some(dim) = super::world::level_of(at)
        {
            super::logistics::chute::forget_at(dim, pos);
        }
        // Data without the marker isn't the port's own: a structure file of Create for Java, say.
        let mut java = None;
        if !given.contains_key(&MARKER.into()) {
            if let Some(dim) = super::world::level_of(at)
                && super::schematics::holds_javas(block, given)
            {
                super::kinetics::unmarked(dim, pos, given.clone());
                return;
            }
            java = super::schematics::settings_from_java(block, given);
        }
        let tag = java.as_ref().unwrap_or(given);
        let known = RECORDS.with_borrow(|r| r.contains_key(&(at, pos)));
        if let Some((fields, sure)) = loaded(SUBSYSTEMS, block, tag, known) {
            came(at, pos, Record { block, fields }, sure, tag);
        }
    }
}

/// `record`, of the data `tag`, came to the block entity at `pos`: it is read at the next tick.
fn came(level: LevelRef, pos: [i32; 3], mut record: Record, sure: bool, tag: &Compound) {
    if moved(level, pos) {
        if let Some((dim, source)) = super::world::level_of(level).zip(source(tag)) {
            with_world(|w| w.copy_came(dim, pos, source));
        }
        record.fields = copied(SUBSYSTEMS, record.block, &record.fields);
        PLACED.with_borrow_mut(|p| p.insert((level, pos)));
    }
    PENDING.with_borrow_mut(|p| {
        p.retain(|(l, q, _, _)| (*l, *q) != (level, pos));
        p.push((level, pos, record, sure));
    });
}

/// `entity` is the one at `pos` of `level` now, with the block `state` there. Where the engine
/// still has the block of another, or decor a placard's item, which no change told of (a copy put
/// over the same block), that one is gone with what it kept. So is one the mod was not told of yet.
fn attached(level: LevelRef, pos: [i32; 3], state: u32, entity: BlockEntityRef) {
    let before = ENTITIES.with_borrow_mut(|e| e.insert((level, pos), entity));
    if before != Some(entity) {
        TOLD.with_borrow_mut(|t| t.remove(&(level, pos)));
    }
    let Some(dim) = super::world::level_of(level) else {
        return;
    };
    let arrived = ARRIVED.with_borrow(|a| {
        let a = a.get(&(dim, pos)).filter(|a| !told(dim, pos, a.block))?;
        Some(a.entity)
    });
    if before.or(arrived).is_none_or(|before| before == entity) {
        return;
    }
    if arrived.is_some_and(|arrived| arrived != entity) {
        untold(dim, pos);
    }
    let engine_has = || with_world(|w| w.block_at(dim, pos)).flatten().is_some();
    if !unread(dim, pos)
        && !super::decor::holds_placard(dim, pos)
        && (moved(level, pos) || !engine_has())
    {
        return;
    }
    RECORDS.with_borrow_mut(|r| r.remove(&(level, pos)));
    super::entity_replaced(dim, pos, state);
    // What is left for after it is gone: the new one's data takes its place.
    let held = PENDING.with_borrow_mut(|p| {
        let i = p.iter().position(|(l, q, ..)| (*l, *q) == (level, pos))?;
        Some(p.remove(i).2)
    });
    PLACED.with_borrow_mut(|p| p.remove(&(level, pos)));
    if let Some(record) = held {
        LEFT.with_borrow_mut(|l| l.push((level, pos, record, true)));
    }
}

/// `/clone` puts the block entity at `source` over the one at `pos`, of a block of the same state.
#[cfg(test)]
pub(super) fn copied_over(lv: &ServerLevel<'_>, pos: [i32; 3], source: [i32; 3]) {
    let entity = lv.host.block_entity(lv.level, source).unwrap();
    attached(lv.level, pos, lv.block(pos), entity);
}

/// Where the block entity whose data `tag` is stood, if it held a belt's items or a curve's end.
fn source(tag: &Compound) -> Option<[i32; 3]> {
    if let Some(Tag::Compound(belt)) = tag.get(&super::kinetics::BELT_STATE.into()) {
        let segment = super::kinetics::belt_segment_from_nbt(belt)?;
        return (segment.index == 0).then_some(segment.controller);
    }
    let curves = super::trains::saved::curves_of(tag.get(&"Connections".into()));
    curves.first().map(|c| c.from)
}

/// Whether the block entity at `pos` of `level` was placed and not loaded since: data given to it
/// is another's (`wasMoved`).
fn moved(level: LevelRef, pos: [i32; 3]) -> bool {
    super::world::level_of(level)
        .and_then(|dim| with_world(|w| w.was_moved(dim, pos)))
        .unwrap_or(false)
}

/// The `block` at `pos` of `level` loaded data: what filter it shows is set again from the world
/// once the data is read, when the world holds it ([`super::logistics::holds_filter`]).
pub fn loaded_held(level: LevelRef, pos: [i32; 3], block: Block) {
    if super::logistics::holds_filter(block) {
        HELD.with_borrow_mut(|h| {
            if !h.contains(&(level, pos)) {
                h.push((level, pos));
            }
        });
    }
}

/// What `loadAdditional` gives `block`'s subsystems to read from `tag`: its own fields, and
/// whether they are known to be them (saved with the marker, or loaded into an entity that had
/// fields, `known`). None when the tag holds none of them.
fn loaded(
    systems: &[&dyn Subsystem],
    block: Block,
    tag: &Compound,
    known: bool,
) -> Option<(Compound, bool)> {
    let fields = own_fields(systems, block, tag);
    let marker = MARKER.into();
    if !known && fields.keys().all(|k| *k == marker) {
        return None;
    }
    Some((fields, known || tag.contains_key(&marker)))
}

/// Whether loaded fields are read: unless they came without the marker in a column an older
/// version saved (`legacy`), whose block entities held what it drew under the same keys.
fn read(sure: bool, legacy: bool) -> bool {
    sure || !legacy
}

/// `saveAdditional`: the entity's record replaces its block's saved keys (none for an entity
/// without one), unless data it loaded is still to be read (the tag is that data then). Every
/// entity saves the marker, so `/data merge` on one that never had fields is read.
fn write_record(
    systems: &[&dyn Subsystem],
    level: LevelRef,
    pos: [i32; 3],
    block: Option<Block>,
    tag: &mut Compound,
) {
    if PENDING.with_borrow(|p| p.iter().any(|(l, q, _, _)| (*l, *q) == (level, pos)))
        || super::world::level_of(level).is_some_and(|dim| super::kinetics::is_unmarked(dim, pos))
    {
        return;
    }
    let record = RECORDS.with_borrow(|r| r.get(&(level, pos)).cloned());
    let Some(block) = record.as_ref().map(|r| r.block).or(block) else {
        return;
    };
    for k in keys(systems, block) {
        tag.remove(&k.into());
    }
    if let Some(record) = record {
        tag.extend(record.fields);
    }
    if let Some((dim, now)) = CLOCKS.with_borrow(|c| c.get(&level).copied()) {
        for s in systems {
            s.live_fields(dim, now, pos, block, tag);
        }
    }
    tag.insert(MARKER.into(), Tag::Byte(1));
}

/// `saveWithoutMetadata` of block entity `entity` at `pos` of `lv`: what the game itself holds of it,
/// which is all it gives, and the fields.
pub fn saved(lv: &ServerLevel<'_>, pos: [i32; 3], entity: BlockEntityRef) -> Option<Compound> {
    let mut data = entity.data(&*lv.host)?;
    if let Some(block) = lv.create_block(pos) {
        write_record(SUBSYSTEMS, lv.level, pos, Some(block), &mut data);
    } else {
        super::contraptions::hinge::saved(lv, pos, &mut data);
    }
    Some(data)
}

/// The `wanted` keys of what [`write_record`] gives the `block` at `pos`, the rest of its record
/// neither cloned nor read. None when they encode to more than `limit` bytes.
pub fn read_keys(
    level: LevelRef,
    pos: [i32; 3],
    block: Block,
    wanted: &[&str],
    mut limit: usize,
) -> Option<Compound> {
    let (block, mut out) = RECORDS.with_borrow(|r| {
        let Some(record) = r.get(&(level, pos)) else {
            return Some((block, Compound::new()));
        };
        let mut out = Compound::new();
        for k in wanted {
            let k = (*k).into();
            if let Some(tag) = record.fields.get(&k) {
                if !fits(tag, &mut limit) {
                    return None;
                }
                out.insert(k, tag.clone());
            }
        }
        Some((record.block, out))
    })?;
    if let Some((dim, now)) = CLOCKS.with_borrow(|c| c.get(&level).copied()) {
        for s in SUBSYSTEMS {
            s.live_fields(dim, now, pos, block, &mut out);
        }
    }
    out.retain(|k, _| wanted.iter().any(|w| *k == (*w).into()));
    Some(out)
}

/// Takes the least bytes `tag` can encode to from `left`, stopping once they don't fit.
pub(super) fn fits(tag: &Tag, left: &mut usize) -> bool {
    let own = match tag {
        Tag::String(s) => 1 + s.modified_utf8_len(),
        Tag::ByteArray(v) => 4 + v.len(),
        Tag::IntArray(v) => 4 + v.len() * 4,
        Tag::LongArray(v) => 4 + v.len() * 8,
        Tag::Compound(c) => 1 + c.len() * 3,
        _ => 1,
    };
    let Some(rest) = left.checked_sub(own) else {
        return false;
    };
    *left = rest;
    match tag {
        Tag::List(l) => l.iter().all(|t| fits(t, left)),
        Tag::Compound(c) => c.values().all(|t| fits(t, left)),
        _ => true,
    }
}

/// Sets `inner` to `value` in the compound field `outer` of `fields`, when the record holds one.
pub fn patch(fields: &mut Compound, outer: &str, inner: &str, value: Tag) {
    if let Some(Tag::Compound(c)) = fields.get_mut(&outer.into()) {
        c.insert(inner.into(), value);
    }
}

/// The game time `lv` publishes at: what the save hook's live fields are counted from.
pub fn note_clock(lv: &ServerLevel<'_>) {
    let now = lv.game_time();
    CLOCKS.with_borrow_mut(|c| {
        c.insert(lv.level, (lv.dim, now));
    });
}

/// Data the mod merges itself, which comes with no `loadAdditional`: the `block` at `pos`
/// reads its fields in `data` as one placed with them does, once the engine has the block.
pub fn merged(lv: &ServerLevel<'_>, pos: [i32; 3], block: Block, data: &Compound) {
    let fields = own_fields(SUBSYSTEMS, block, data);
    super::kinetics::data_loaded(lv.level, pos);
    forget_loaded(lv.level, pos);
    loaded_held(lv.level, pos, block);
    PLACED.with_borrow_mut(|p| p.insert((lv.level, pos)));
    PENDING.with_borrow_mut(|p| p.push((lv.level, pos, Record { block, fields }, true)));
}

/// What came in at `pos` with its column is an older one's: the block entity there now, of `block`,
/// has `data` instead, and nothing read either yet.
pub fn put_right(lv: &ServerLevel<'_>, pos: [i32; 3], now: Option<(Block, &Compound)>) {
    let at = (lv.level, pos);
    forget_loaded(lv.level, pos);
    ARRIVED.with_borrow_mut(|a| a.remove(&(lv.dim, pos)));
    RECORDS.with_borrow_mut(|r| r.remove(&at));
    HELD.with_borrow_mut(|h| h.retain(|p| *p != at));
    if let Some((block, data)) = now {
        loaded_held(lv.level, pos, block);
        let fields = own_fields(SUBSYSTEMS, block, data);
        PENDING.with_borrow_mut(|p| p.push((lv.level, pos, Record { block, fields }, true)));
    }
}

/// The `block` at `pos` of level `dim` is gone: what its block entity loaded and nothing read yet,
/// and what it saved, are not the next one's there. The notice of a write of the mod's own comes
/// after data its new block was given ([`merged`]), which another block's going leaves.
pub fn gone(dim: usize, pos: [i32; 3], block: Block) {
    emptied(dim, pos, block);
    saved_gone(dim, pos, block);
}

/// The `block` at `pos` of level `dim` went by a write that drops nothing: what its block entity
/// loaded and nothing read yet is gone with it.
pub fn emptied(dim: usize, pos: [i32; 3], block: Block) {
    forget(|l, q, r| q == pos && r.block == block && super::world::level_of(l) == Some(dim));
}

/// The saved data of column `chunk` was read: the game has the column in its level by the next
/// tick, or a later one, and tells the mod of it in that tick, after commands and functions ran.
pub fn coming(dimension: &str, chunk: [i32; 2]) {
    COMING.with_borrow_mut(|c| c.insert((dimension.to_owned(), chunk)));
}

/// Whether column `chunk` of level `dim` was read and [`arrive`] has not seen it in the level.
pub(crate) fn is_coming(dim: usize, chunk: [i32; 2]) -> bool {
    super::world::level_id(dim)
        .is_some_and(|id| COMING.with_borrow(|c| c.contains(&(id.as_str().to_owned(), chunk))))
}

/// What the block entities hold of the columns that came and that the mod is yet to be told of,
/// before what runs now changes them. Data without the marker may be an older version's, whose
/// column says what it holds: it is left to that.
pub fn arrive(host: &dyn crate::platform::Host) {
    if COMING.with_borrow(BTreeSet::is_empty) && ARRIVED.with_borrow(HashMap::is_empty) {
        return;
    }
    ARRIVED.with_borrow_mut(|a| a.retain(|(dim, pos), a| !told(*dim, *pos, a.block)));
    COMING.with_borrow_mut(|c| {
        c.retain(|(dimension, chunk)| {
            let Some((dim, level)) = super::world::level_index(dimension)
                .and_then(|dim| Some((dim, super::world::level_handle(dim)?)))
            else {
                return true;
            };
            let there = |c: crate::platform::ChunkRef| c.loaded(host);
            if !level.chunk_ref(host, *chunk).is_some_and(there) {
                return !super::column_told(dim, *chunk);
            }
            arrived(host, dim, level, chunk.map(|v| v << 4));
            false
        });
    });
}

/// Whether the mod has been told of the `block` at `pos` of level `dim`: with its column. A belt's
/// segments break with one another, and the engine has each only once its block entity is told of,
/// in the level tick after.
fn told(dim: usize, pos: [i32; 3], block: Block) -> bool {
    super::column_told(dim, [pos[0] >> 4, pos[2] >> 4])
        && (block != Block::Belt || with_world(|w| w.block_at(dim, pos)).flatten().is_some())
}

/// The engine has the block entity at `pos` of level `dim` from here on. Where the mod breaks it, the
/// notice of that comes after the engine lost it: it is not one the mod is yet to be told of.
pub fn told_of(dim: usize, pos: [i32; 3]) {
    ARRIVED.with_borrow_mut(|a| a.remove(&(dim, pos)));
}

/// The block entity at `pos` of level `dim`, which the mod may not be told of yet, loads other
/// data than it came with.
fn untold_loads(dim: usize, pos: [i32; 3]) {
    ARRIVED.with_borrow_mut(|a| {
        if let Some(a) = a.get_mut(&(dim, pos)) {
            a.changed = true;
        }
    });
}

/// What `entity` at `pos` of level `dim`, which the engine has from here on ([`told_of`]), holds.
pub fn data_of(
    host: &dyn crate::platform::Host,
    dim: usize,
    pos: [i32; 3],
    entity: BlockEntityRef,
) -> Option<Compound> {
    ARRIVED
        .with_borrow_mut(|a| a.remove(&(dim, pos)))
        .filter(|a| a.entity == entity && !a.changed)
        .map(|a| a.data)
        .or_else(|| Some(super::nested::read(&entity.data(host)?).into_owned()))
}

fn arrived(host: &dyn crate::platform::Host, dim: usize, level: LevelRef, [x, z]: [i32; 2]) {
    let all = level.block_entities(host, [x, i32::MIN, z], [x + 16, i32::MAX, z + 16]);
    for pos in all.into_iter().flatten().map(|e| e.pos) {
        let state = level.block_state(host, pos);
        let entity = host.block_entity(level, pos);
        note_arrived(dim, pos, state, entity, |entity| entity.data(host));
        super::contraptions::hinge::arrived(host, dim, pos, state, entity);
    }
}

/// As [`arrive`], for the block at `pos` of level `dim` as it breaks, which a command can do before
/// the first tick of its column. A belt breaks whole.
pub fn arrive_at(level: &dyn LevelHost, dim: usize, pos: [i32; 3]) {
    let segment = |id| with_world(|w| w.table.belt_segment(id)).flatten();
    let see = |p: [i32; 3]| {
        let data = |entity| level.block_entity_data(entity);
        let (state, entity) = (level.block_state(p), level.block_entity(p));
        note_arrived(dim, p, state, entity, data).and_then(segment)
    };
    let first = see(pos).or_else(|| segment(states::id(level.block_state(pos)?)?));
    let Some(first) = first else {
        return;
    };
    for forward in [true, false] {
        let mut last = first.next(pos, forward);
        while let Some(p) = last {
            last = see(p).and_then(|s| s.next(p, forward));
        }
    }
}

/// Keeps what the block entity at `pos` holds by its `data` until the mod is told of it; its
/// state's id.
fn note_arrived(
    dim: usize,
    pos: [i32; 3],
    state: Option<crate::platform::BlockState>,
    entity: Option<BlockEntityRef>,
    data: impl FnOnce(BlockEntityRef) -> Option<Compound>,
) -> Option<u32> {
    let id = states::id(state?)?;
    let block = with_world(|w| w.table.get(id).map(|(b, _)| b)).flatten()?;
    if told(dim, pos, block) {
        return None;
    }
    keys(SUBSYSTEMS, block).any(|k| k != MARKER).then_some(())?;
    let entity = entity?;
    let data = data(entity).filter(|d| d.contains_key(&MARKER.into()))?;
    let data = super::nested::read(&data).into_owned();
    let arrived = Arrived {
        entity,
        state: id,
        block,
        data,
        changed: false,
    };
    ARRIVED.with_borrow_mut(|a| a.insert((dim, pos), arrived));
    Some(id)
}

/// The block at `pos` of level `dim` goes. If the mod was not told of its column yet, it comes in
/// now with its data still to be read ([`arrive`]), to go as any other does. So do the segments of
/// a belt beside it.
pub fn untold(dim: usize, pos: [i32; 3]) {
    if ARRIVED.with_borrow(HashMap::is_empty) {
        return;
    }
    let comes = |p: [i32; 3]| {
        let Arrived {
            state, block, data, ..
        } = ARRIVED.with_borrow(|a| a.get(&(dim, p)).cloned())?;
        if told(dim, p, block) {
            return None;
        }
        with_world(|w| {
            w.column_loaded(dim, p[0] >> 4, p[2] >> 4);
            super::kinetics::read_entity(w, dim, p, state, &data);
            // Read as the tick started: a command may have given it other data since.
            w.data_given(dim, p);
        });
        Some((block, data))
    };
    let came = comes(pos);
    ARRIVED.with_borrow_mut(|a| a.remove(&(dim, pos)));
    // A belt breaks whole.
    let segment = |p| with_world(|w| w.table.belt_segment(w.state_at(dim, p)?)).flatten();
    if let Some(first) = segment(pos) {
        for forward in [true, false] {
            let mut last = first.next(pos, forward);
            while let Some(p) = last {
                last = comes(p).and_then(|_| segment(p)?.next(p, forward));
            }
        }
    }
    if let Some((block, data)) = came
        && let Some(level) = super::world::level_handle(dim)
        && !unread(dim, pos)
    {
        let fields = own_fields(SUBSYSTEMS, block, &data);
        PENDING.with_borrow_mut(|p| p.push((level, pos, Record { block, fields }, true)));
    }
}

/// The `block` at `pos` of level `dim` goes, and data it loaded may not be read yet. What it holds
/// is what that data says, however it came by it (placed with it, come in with its chunk, changed by
/// `/data`): what the world has of an older one goes without dropping, and the data is read now, so
/// it goes as what was read before does. Nothing is read once it is gone, or the next block there
/// would have it. `cleared`: the write emptied it first (`Clearable.tryClear`); `drops`: what is
/// left in it then drops.
pub fn leaving(dim: usize, pos: [i32; 3], block: Block, cleared: bool, drops: bool) {
    let Some(level) = super::world::level_handle(dim) else {
        return;
    };
    let Some(fields) = PENDING.with_borrow_mut(|p| {
        let i = p
            .iter()
            .position(|(l, q, r, _)| (*l, *q) == (level, pos) && r.block == block)?;
        let mut kept: HashSet<&str> = HashSet::new();
        for s in SUBSYSTEMS.iter().filter(|s| s.reads_gone()) {
            let keys = s.saved_keys(block).iter();
            kept.extend(keys.filter(|k| p[i].2.fields.contains_key(&(**k).into())));
        }
        if kept.is_empty() {
            PLACED.with_borrow_mut(|p| p.remove(&(level, pos)));
            return Some(p.remove(i).2.fields);
        }
        let all = std::mem::take(&mut p[i].2.fields);
        let (late, now) = all.into_iter().partition(|(k, _)| {
            k.to_string_lossy() == MARKER || kept.contains(&*k.to_string_lossy())
        });
        p[i].2.fields = late;
        Some(now)
    }) else {
        return;
    };
    for s in SUBSYSTEMS {
        s.forget_held(dim, pos, block);
    }
    if !super::column_told(dim, [pos[0] >> 4, pos[2] >> 4]) {
        super::contraptions::kept::unread_gone(dim, pos, &fields);
    }
    // The original of a belt moved here drops what it held itself (`CreateWorld::settle_moves`).
    if !drops || with_world(|w| w.is_moved_copy(dim, pos)).unwrap_or(false) {
        return;
    }
    for s in SUBSYSTEMS {
        s.read_leaving(dim, pos, block, &fields);
    }
    let stays = !cleared || create_engine::drops::outlives_clearing(block);
    if stays {
        LEFT.with_borrow_mut(|l| l.push((level, pos, Record { block, fields }, cleared)));
    }
}

/// Whether [`drop_left`] has any to drop in `level`.
pub fn any_left(level: LevelRef) -> bool {
    LEFT.with_borrow(|l| l.iter().any(|(at, ..)| *at == level))
}

/// Drops the rest of what the blocks of `lv` held that went before their data was read.
pub fn drop_left(lv: &mut ServerLevel<'_>) {
    let left: Vec<([i32; 3], Record, bool)> = LEFT.with_borrow_mut(|l| {
        let mine = l.extract_if(.., |(level, ..)| *level == lv.level);
        mine.map(|(_, pos, r, cleared)| (pos, r, cleared)).collect()
    });
    for (pos, record, cleared) in left {
        for s in SUBSYSTEMS {
            s.drop_unread(lv, pos, record.block, &record.fields, cleared);
        }
    }
}

/// Whether the engine is yet to have the `block` at `pos` of `lv`, whose block entity the game has
/// not told of: its data was read with its column, and what the subsystems write for it now is not
/// all it holds. Never a track: the curves and binding it holds are the railway's, which has them
/// as soon as its data is read, and an addon's track never gets a state in the engine.
fn awaited(lv: &ServerLevel<'_>, pos: [i32; 3], block: Block) -> bool {
    block != Block::Track
        && create_engine::world::keeps_state(block)
        && !TOLD.with_borrow(|t| t.contains(&(lv.level, pos)))
        && with_world(|w| w.state_at(lv.dim, pos).is_none()) == Some(true)
}

/// Whether a block of column `chunk` of `lv` is one the engine is yet to have.
pub fn awaits(lv: &ServerLevel<'_>, chunk: [i32; 2]) -> bool {
    let mine: Vec<[i32; 3]> = ENTITIES.with_borrow(|e| {
        let here = e
            .keys()
            .filter(|(l, p)| *l == lv.level && [p[0] >> 4, p[2] >> 4] == chunk);
        here.map(|(_, p)| *p).collect()
    });
    mine.into_iter()
        .any(|p| lv.info(p).is_some_and(|(block, _)| awaited(lv, p, block)))
}

/// Whether the block entity of `block` at `pos` of level `dim` has its fields here: read from its
/// data, or written since.
pub fn known(dim: usize, pos: [i32; 3], block: Block) -> bool {
    let Some(level) = super::world::level_handle(dim) else {
        return false;
    };
    RECORDS.with_borrow(|r| r.get(&(level, pos)).is_some_and(|r| r.block == block))
}

/// Whether a block entity at `pos` of level `dim` loaded data that nothing read yet.
pub fn unread(dim: usize, pos: [i32; 3]) -> bool {
    PENDING.with_borrow(|p| {
        p.iter()
            .any(|(l, q, ..)| *q == pos && super::world::level_of(*l) == Some(dim))
    })
}

/// Gives `f` the level, position and fields of each `block` that loaded data nothing read yet.
pub fn each_unread(block: Block, mut f: impl FnMut(usize, [i32; 3], &Compound)) {
    PENDING.with_borrow(|p| {
        for (level, pos, record, _) in p.iter().filter(|(_, _, r, _)| r.block == block) {
            if let Some(dim) = super::world::level_of(*level) {
                f(dim, *pos, &record.fields);
            }
        }
    });
}

/// Whether the data a block entity at `pos` of level `dim` loaded names `key`; None once it is read.
pub fn unread_names(dim: usize, pos: [i32; 3], key: &str) -> Option<bool> {
    PENDING.with_borrow(|p| {
        p.iter()
            .find(|(l, q, ..)| *q == pos && super::world::level_of(*l) == Some(dim))
            .map(|(_, _, r, _)| r.fields.contains_key(&key.into()))
    })
}

/// The `block` at `pos` of level `dim` is gone: one placed there since saves none of its fields.
pub fn saved_gone(dim: usize, pos: [i32; 3], block: Block) {
    let Some(level) = super::world::level_handle(dim) else {
        return;
    };
    RECORDS.with_borrow_mut(|r| {
        if r.get(&(level, pos)).is_some_and(|r| r.block == block) {
            r.remove(&(level, pos));
        }
    });
}

/// Whether `key` is one the subsystems save for `block` or send its clients.
pub fn owned_key(block: Block, key: &str) -> bool {
    keys(SUBSYSTEMS, block).any(|k| k == key)
        || SUBSYSTEMS.iter().any(|s| s.synced_keys().contains(&key))
}

/// Takes the fields `keys` names for its block out of the data the one at `pos` loaded, not read
/// yet: newer ones were found.
pub fn forget_saved(
    level: LevelRef,
    pos: [i32; 3],
    keys: impl Fn(Block) -> &'static [&'static str],
) {
    PENDING.with_borrow_mut(|p| {
        for (_, _, r, _) in p.iter_mut().filter(|e| (e.0, e.1) == (level, pos)) {
            for key in keys(r.block) {
                r.fields.remove(&(*key).into());
            }
        }
    });
}

/// The columns of `lv` holding loaded data still to be read.
pub fn pending_columns(lv: &ServerLevel<'_>) -> Vec<[i32; 2]> {
    let mut columns: Vec<[i32; 2]> = PENDING.with_borrow(|p| {
        p.iter()
            .filter(|(l, _, _, _)| *l == lv.level)
            .map(|(_, q, _, _)| [q[0] >> 4, q[2] >> 4])
            .collect()
    });
    HELD.with_borrow(|h| {
        let mine = h.iter().filter(|(l, _)| *l == lv.level);
        columns.extend(mine.map(|(_, q)| [q[0] >> 4, q[2] >> 4]));
    });
    columns.sort_unstable();
    columns.dedup();
    columns
}

/// `SmartBlockEntity.read` for each block entity of column `chunk` of `lv` that loaded data;
/// `legacy`: the column's data is an older version's, so data without the marker is not read.
pub fn load(lv: &mut ServerLevel<'_>, chunk: [i32; 2], legacy: bool) {
    read_loaded(lv, chunk, legacy, false);
}

/// [`load`] as the column comes in: what was not placed since is what it saved.
pub fn load_with_column(lv: &mut ServerLevel<'_>, chunk: [i32; 2], legacy: bool) {
    read_loaded(lv, chunk, legacy, true);
}

fn read_loaded(lv: &mut ServerLevel<'_>, chunk: [i32; 2], legacy: bool, column: bool) {
    let level = lv.level;
    let loaded: Vec<([i32; 3], Record, bool)> = PENDING.with_borrow_mut(|p| {
        let (mine, rest) = std::mem::take(p)
            .into_iter()
            .partition(|(l, q, _, _)| *l == level && [q[0] >> 4, q[2] >> 4] == chunk);
        *p = rest;
        mine.into_iter()
            .map(|(l, q, r, sure)| (q, r, PLACED.with_borrow_mut(|p| p.remove(&(l, q))), sure))
            .filter(|(_, _, _, sure)| read(*sure, legacy))
            .map(|(q, r, placed, _)| (q, r, placed))
            .collect()
    });
    for (pos, record, placed) in loaded {
        for s in SUBSYSTEMS {
            if placed {
                s.load_placed(lv, pos, record.block, &record.fields);
            } else if column {
                s.load_saved(lv, pos, record.block, &record.fields);
            } else {
                s.load_entity(lv, pos, record.block, &record.fields);
            }
        }
        super::logistics::show_saved_filter(lv, pos, record.block, &record.fields);
        super::logistics::show_slot_filter(lv, pos, record.block);
        RECORDS.with_borrow_mut(|r| r.insert((level, pos), record));
    }
    let held: Vec<[i32; 3]> = HELD.with_borrow_mut(|h| {
        let (mine, rest) = std::mem::take(h)
            .into_iter()
            .partition(|(l, q)| *l == level && [q[0] >> 4, q[2] >> 4] == chunk);
        *h = rest;
        mine.into_iter().map(|(_, q)| q).collect()
    });
    for pos in held {
        super::logistics::show_held_filter(lv, pos);
    }
}

/// `SmartBlockEntity.write` for column `chunk` of `lv`: each block entity whose fields changed
/// keeps the new ones and is marked for its chunk's next save.
pub fn save(lv: &mut ServerLevel<'_>, chunk: [i32; 2]) {
    let mut fresh = Entities::new();
    for s in SUBSYSTEMS {
        s.save_entities(lv, chunk, &mut fresh);
    }
    let fresh: Vec<([i32; 3], Record)> = fresh
        .into_iter()
        .filter_map(|(pos, mut fields)| {
            fields.insert(MARKER.into(), Tag::Byte(1));
            let id = lv.block(pos);
            let block = with_world(|w| w.table.get(id).map(|(b, _)| b)).flatten()?;
            Some((pos, Record { block, fields }))
        })
        .collect();
    let awaited = |pos, block| {
        self::awaited(lv, pos, block) && lv.info(pos).is_some_and(|(at, _)| at == block)
    };
    for (pos, was) in changed(lv.level, chunk, fresh, awaited) {
        let marked = lv
            .host
            .block_entity(lv.level, pos)
            .is_some_and(|e| e.set_changed(&mut *lv.host).is_ok());
        if !marked {
            RECORDS.with_borrow_mut(|r| r.remove(&(lv.level, pos)));
            continue;
        }
        let record = RECORDS.with_borrow(|r| {
            let record = r.get(&(lv.level, pos))?;
            create_engine::filter_box::shows(record.block).then(|| record.clone())
        });
        if let Some(r) = record {
            super::logistics::show_saved_filter(lv, pos, r.block, &r.fields);
        }
        keep_copy(lv, pos, &was);
    }
}

/// The block entity at `pos` changed only what its chunk's save takes from the live state
/// (`Subsystem::live_fields`). False where it has no record for that.
pub fn went_on(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> bool {
    RECORDS.with_borrow(|r| r.contains_key(&(lv.level, pos)))
        && lv
            .host
            .block_entity(lv.level, pos)
            .is_some_and(|e| e.set_changed(&mut *lv.host).is_ok())
}

/// What a copy of the `block` that saved `fields` has of them.
fn copied(systems: &[&dyn Subsystem], block: Block, fields: &Compound) -> Compound {
    let mut fields = fields.clone();
    for s in systems {
        s.copied(block, &mut fields);
    }
    fields
}

/// Takes out of `data`, a `block`'s, what a copy of it doesn't have.
pub(super) fn strip_copy(block: Block, data: &mut Compound) {
    for s in SUBSYSTEMS {
        s.copied(block, data);
    }
}

/// Whether copies of a block are to have `now` written for them, which had `was`.
fn worth_writing(systems: &[&dyn Subsystem], was: &Record, now: &Record) -> bool {
    let settled = |block: Block, mut fields: Compound| {
        for s in systems {
            s.copied(block, &mut fields);
            s.steady(block, &mut fields);
        }
        fields
    };
    let (a, b) = differing(&was.fields, &now.fields);
    was.block != now.block || settled(was.block, a) != settled(now.block, b)
}

/// What `a` and `b` have that the other doesn't, down into the compounds both have: what they share
/// may be megabytes of an item's data.
fn differing(a: &Compound, b: &Compound) -> (Compound, Compound) {
    let (mut of_a, mut of_b) = (Compound::new(), Compound::new());
    for (key, tag) in a.iter() {
        match (tag, b.get(key)) {
            (Tag::Compound(one), Some(Tag::Compound(other))) => {
                let (one, other) = differing(one, other);
                if !one.is_empty() || !other.is_empty() {
                    of_a.insert(key.clone(), Tag::Compound(one));
                    of_b.insert(key.clone(), Tag::Compound(other));
                }
            }
            (tag, other) if other != Some(tag) => {
                of_a.insert(key.clone(), tag.clone());
                of_b.extend(other.map(|other| (key.clone(), other.clone())));
            }
            _ => {}
        }
    }
    let new = b.iter().filter(|(key, _)| !a.contains_key(key));
    of_b.extend(new.map(|(key, tag)| (key.clone(), tag.clone())));
    (of_a, of_b)
}

/// Takes what is at `path` out of `fields`; `*` is every entry of a compound or list.
pub fn strip(fields: &mut Compound, path: &[&str]) {
    let [key, rest @ ..] = path else { return };
    if rest.is_empty() {
        fields.remove(&(*key).into());
    } else if *key == "*" {
        for key in fields.keys().cloned().collect::<Vec<_>>() {
            if let Some(tag) = fields.get_mut(&key) {
                strip_tag(tag, rest);
            }
        }
    } else if let Some(tag) = fields.get_mut(&(*key).into()) {
        strip_tag(tag, rest);
    }
}

fn strip_tag(tag: &mut Tag, path: &[&str]) {
    match (tag, path) {
        (Tag::Compound(c), _) => strip(c, path),
        (Tag::List(l), ["*", rest @ ..]) => l.iter_mut().for_each(|tag| strip_tag(tag, rest)),
        _ => {}
    }
}

/// Puts 0 in the places `at` takes of the numbers at `path` in `fields`.
pub fn zero(fields: &mut Compound, [outer, inner]: [&str; 2], at: impl Fn(usize) -> bool) {
    if let Some(Tag::Compound(c)) = fields.get_mut(&outer.into())
        && let Some(Tag::IntArray(v)) = c.get_mut(&inner.into())
    {
        let chosen = v.iter_mut().enumerate().filter(|(i, _)| at(*i));
        chosen.for_each(|(_, n)| *n = 0);
    }
}

/// `data`, a block entity's of the game, with `fields` in place of those `was` and `now` save.
fn with_fields(
    systems: &[&dyn Subsystem],
    [was, now]: [Block; 2],
    mut data: Compound,
    fields: Compound,
) -> Compound {
    for key in keys(systems, was).chain(keys(systems, now)) {
        data.remove(&key.into());
    }
    data.extend(fields);
    data
}

/// Keeps what a copy of the block entity at `pos` has in the game's own data of it, where that
/// changed since `was`. Replaced whole, as a merge keeps what is gone from a nested compound.
/// Its clients aren't sent it: what they show goes through [`Subsystem::synced_keys`].
fn keep_copy(lv: &mut ServerLevel<'_>, pos: [i32; 3], was: &Record) {
    // Data it loaded and nothing read yet is newer than the record.
    if PENDING.with_borrow(|p| p.iter().any(|(l, q, _, _)| (*l, *q) == (lv.level, pos))) {
        return;
    }
    let at = lv.info(pos).map(|(block, _)| block);
    let Some((block, fields)) = RECORDS.with_borrow(|r| {
        let record = r.get(&(lv.level, pos))?;
        if at != Some(record.block) {
            return None;
        }
        worth_writing(SUBSYSTEMS, was, record).then(|| {
            (
                record.block,
                copied(SUBSYSTEMS, record.block, &record.fields),
            )
        })
    }) else {
        return;
    };
    if let Some(entity) = lv.host.block_entity(lv.level, pos)
        && let Some(data) = entity.data(&*lv.host)
    {
        let data = with_fields(SUBSYSTEMS, [was.block, block], data, fields);
        let _ = entity.replace_data_quiet(&mut *lv.host, data);
    }
}

/// The block entities of column `chunk` whose fields `fresh` changes, and what they were. One the
/// engine is yet to have (`awaited`) keeps the fields it loaded.
fn changed(
    level: LevelRef,
    chunk: [i32; 2],
    fresh: Vec<([i32; 3], Record)>,
    awaited: impl Fn([i32; 3], Block) -> bool,
) -> Vec<([i32; 3], Record)> {
    let inside = |p: &[i32; 3]| [p[0] >> 4, p[2] >> 4] == chunk;
    let mut fresh: HashMap<[i32; 3], Record> = fresh.into_iter().collect();
    RECORDS.with_borrow_mut(|r| {
        let mut changed: Vec<([i32; 3], Record)> = r
            .iter_mut()
            .filter(|((l, p), _)| *l == level && inside(p))
            .filter_map(|((_, p), old)| {
                let mut new = fresh.remove(p).unwrap_or(Record {
                    block: old.block,
                    fields: Compound::new(),
                });
                if awaited(*p, old.block) {
                    new.fields.extend(old.fields.clone());
                }
                (*old != new).then(|| (*p, std::mem::replace(old, new)))
            })
            .collect();
        for (p, new) in fresh {
            if !new.fields.is_empty() {
                let was = Record {
                    block: new.block,
                    fields: Compound::new(),
                };
                r.insert((level, p), new);
                changed.push((p, was));
            }
        }
        changed.sort_unstable_by_key(|(p, _)| *p);
        changed
    })
}

/// Splits column data whose lists hold compounds of block entities, each with its position under
/// `pos_key`, into the entities' fields: for each `(list, key)` of `names`, the entries of `list`
/// at a position, without it, are the list under `key` of the entity there.
pub fn split(lists: &Compound, pos_key: &str, names: &[(&str, &str)], out: &mut Entities) {
    for (list, key) in names {
        let Some(Tag::List(entries)) = lists.get(&(*list).into()) else {
            continue;
        };
        for entry in entries {
            let Tag::Compound(c) = entry else {
                continue;
            };
            let mut c = c.clone();
            let Some(Tag::IntArray(p)) = c.remove(&pos_key.into()) else {
                continue;
            };
            let Ok(pos) = <[i32; 3]>::try_from(p.as_slice()) else {
                continue;
            };
            let fields = out.entry(pos).or_default();
            if let Tag::List(l) = fields
                .entry((*key).into())
                .or_insert_with(|| Tag::List(Vec::new()))
            {
                l.push(Tag::Compound(c));
            }
        }
    }
}

/// What [`split`] took from column data for the block entity at `pos`, as column data again
/// (its entries at `pos`), for the column's reader.
pub fn join(tag: &Compound, pos: [i32; 3], pos_key: &str, names: &[(&str, &str)]) -> Compound {
    names
        .iter()
        .filter_map(|(list, key)| {
            let Tag::List(entries) = tag.get(&(*key).into())? else {
                return None;
            };
            let entries = entries
                .iter()
                .filter_map(|e| {
                    let Tag::Compound(c) = e else { return None };
                    let mut c = c.clone();
                    c.insert(pos_key.into(), Tag::IntArray(pos.to_vec()));
                    Some(Tag::Compound(c))
                })
                .collect();
            Some(((*list).into(), Tag::List(entries)))
        })
        .collect()
}

/// Column `chunk` of `level` left: its block entities were saved with it.
pub fn column_unloaded(level: LevelRef, chunk: [i32; 2]) {
    let outside = |p: &[i32; 3]| [p[0] >> 4, p[2] >> 4] != chunk;
    RECORDS.with_borrow_mut(|r| r.retain(|(l, p), _| *l != level || outside(p)));
    forget(|l, q, _| l == level && !outside(&q));
    HELD.with_borrow_mut(|h| h.retain(|(l, q)| *l != level || outside(q)));
    ENTITIES.with_borrow_mut(|e| e.retain(|(l, p), _| *l != level || outside(p)));
    TOLD.with_borrow_mut(|t| t.retain(|(l, p)| *l != level || outside(p)));
    let dim = super::world::level_of(level);
    ARRIVED.with_borrow_mut(|a| a.retain(|(d, p), _| Some(*d) != dim || outside(p)));
}

/// What the game writes now of the fields of the block entity at `pos`.
#[cfg(test)]
pub fn written(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Compound {
    let mut tag = Compound::new();
    write_record(SUBSYSTEMS, lv.level, pos, lv.create_block(pos), &mut tag);
    tag
}

/// `loadAdditional` of the `block` at `pos`.
#[cfg(test)]
pub fn read_fields(level: LevelRef, pos: [i32; 3], block: Block, tag: &Compound) {
    let known = RECORDS.with_borrow(|r| r.contains_key(&(level, pos)));
    if let Some((fields, sure)) = loaded(SUBSYSTEMS, block, tag, known) {
        came(level, pos, Record { block, fields }, sure, tag);
    }
}

#[cfg(test)]
pub fn record(level: LevelRef, pos: [i32; 3], block: Block, fields: Compound) {
    RECORDS.with_borrow_mut(|r| r.insert((level, pos), Record { block, fields }));
}

/// The block at `pos` of `level` broke before what it loaded was read.
pub fn forget_loaded(level: LevelRef, pos: [i32; 3]) {
    forget(|l, q, _| (l, q) == (level, pos));
}

/// Data loaded and not read yet is `gone`, and that it was given to one placed.
fn forget(gone: impl Fn(LevelRef, [i32; 3], &Record) -> bool) {
    PENDING.with_borrow_mut(|p| {
        p.retain(|(l, q, r, _)| {
            let gone = gone(*l, *q, r);
            if gone {
                PLACED.with_borrow_mut(|p| p.remove(&(*l, *q)));
            }
            !gone
        });
    });
}

#[cfg(test)]
pub fn note_loaded(level: LevelRef, pos: [i32; 3], block: Block, fields: Compound) {
    PENDING.with_borrow_mut(|p| p.push((level, pos, Record { block, fields }, true)));
}

/// The world closed.
pub fn clear() {
    COMING.with_borrow_mut(BTreeSet::clear);
    ARRIVED.with_borrow_mut(HashMap::clear);
    CLOCKS.with_borrow_mut(HashMap::clear);
    RECORDS.with_borrow_mut(HashMap::clear);
    PENDING.with_borrow_mut(Vec::clear);
    PLACED.with_borrow_mut(HashSet::clear);
    LEFT.with_borrow_mut(Vec::clear);
    HELD.with_borrow_mut(Vec::clear);
    ENTITIES.with_borrow_mut(HashMap::clear);
    TOLD.with_borrow_mut(HashSet::clear);
    super::kinetics::clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A structure file of Create for Java has Java's keys: a copycat's `Material` here.
    #[test]
    fn data_without_the_ports_marker_is_read_as_javas() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::platform::__private::{block_entity_type_key, resolve_block_entity_types};
        const PANEL: &str = "create:copycat_panel[facing=up,waterlogged=false]";
        const AT: [i32; 3] = [4, 64, 4];
        isolated_assembly(
            "glue::entity_data::tests::data_without_the_ports_marker_is_read_as_javas",
            || {
                let (mut s, world) = TestServer::with_create(&[(PANEL, 0)], &[]);
                resolve_block_entity_types(["create:copycat"], |_| Some(())).unwrap();
                let kind = block_entity_type_key("create:copycat").unwrap();
                crate::glue::world::with_test_world(world, || {
                    s.with_entity(AT, PANEL, kind, Compound::new());
                    let name = Tag::String("minecraft:stone".into());
                    let java = Compound::from([(
                        "Material".into(),
                        Tag::Compound(Compound::from([("Name".into(), name)])),
                    )]);
                    let mut own = java.clone();
                    own.insert(MARKER.into(), Tag::Byte(1));
                    for (data, read) in [(&java, true), (&own, false)] {
                        PENDING.take();
                        crate::glue::told::tests::load(&s, AT, kind, data);
                        let key = "CopycatMaterial".into();
                        let has = PENDING
                            .with_borrow(|p| p.iter().any(|p| p.2.fields.contains_key(&key)));
                        assert_eq!(has, read);
                    }
                });
            },
        );
    }

    /// An addon's item drain: only data no game with the port saved is read as Java's, and the
    /// addon's own keys stay as they are.
    #[test]
    fn a_block_acting_as_create_s_is_read_as_java_s_until_it_is_saved() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::platform::dispatch_block_entity_save_additional;
        const DRAIN: &str = "mymod:drain";
        const AT: [i32; 3] = [4, 64, 4];
        isolated_assembly(
            "glue::entity_data::tests::a_block_acting_as_create_s_is_read_as_java_s_until_it_is_saved",
            || {
                static KIND: std::sync::OnceLock<BlockEntityTypeKey> = std::sync::OnceLock::new();
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[(DRAIN, 0), ("create:item_drain", 0)],
                    |r| {
                        crate::glue::kinetics::register_kinetics(r);
                        r.block_key(DRAIN);
                        let kind = r.block_entity_type(DRAIN).blocks(&[DRAIN]).build();
                        crate::api::blocks::acts_as(r, DRAIN, &kind, "create:item_drain").unwrap();
                        let _ = KIND.set(kind);
                    },
                );
                let kind = *KIND.get().unwrap();
                crate::glue::world::with_test_world(world, || {
                    let level = s.level().level;
                    crate::glue::world::note_level(level, 0);
                    s.with_entity(AT, DRAIN, kind, Compound::new());
                    let stone = Tag::compound([
                        ("id", Tag::String("minecraft:stone".into())),
                        ("count", Tag::Int(1)),
                    ]);
                    let held = Tag::compound([("Item", stone)]);
                    let mut data =
                        Compound::from([("HeldItem".into(), held), ("Charge".into(), Tag::Int(7))]);
                    let javas = |s: &TestServer, data: &Compound| {
                        crate::glue::told::tests::load(s, AT, kind, data);
                        crate::glue::kinetics::is_unmarked(0, AT)
                    };
                    assert!(javas(&s, &data));
                    crate::glue::kinetics::clear();
                    PENDING.take();
                    let entity = s.level().host.block_entity(level, AT).unwrap();
                    let view = s.level_view();
                    dispatch_block_entity_save_additional(
                        &view, kind, entity, AT, level, &mut data,
                    );
                    assert!(data.contains_key(&MARKER.into()));
                    assert_eq!(data.get(&"Charge".into()), Some(&Tag::Int(7)));
                    assert!(!javas(&s, &data));
                });
            },
        );
    }

    #[test]
    fn saved_fields_never_share_a_key_with_what_clients_are_sent() {
        let synced: std::collections::HashSet<&str> = SUBSYSTEMS
            .iter()
            .flat_map(|s| s.synced_keys().iter().copied())
            .collect();
        for block in Block::ALL {
            let valve = create_engine::dye::is_valve_handle(block);
            for key in keys(SUBSYSTEMS, block) {
                let handle_only = key == super::super::sources::handles::SCROLL_VALUE;
                if handle_only && !valve {
                    continue;
                }
                assert!(!synced.contains(key), "{block:?} saves synced key {key}");
            }
        }
    }

    #[test]
    fn every_block_with_saved_fields_has_a_block_entity_type() {
        let own_type = |b: Block| {
            let name = b.name();
            ["_door", "_toolbox", "_table_cloth"]
                .iter()
                .any(|s| name.ends_with(s))
                || matches!(
                    b,
                    Block::Placard
                        | Block::Clipboard
                        | Block::CopycatPanel
                        | Block::CopycatStep
                        | Block::CreativeCrate
                        | Block::ItemHatch
                        | Block::SchematicTable
                        | Block::Schematicannon
                        | Block::SmallBogey
                        | Block::LargeBogey
                )
        };
        let saves_nothing = |b| b == Block::FakeTrack;
        let missing: Vec<Block> = Block::ALL
            .into_iter()
            .filter(|b| b.has_block_entity() && !own_type(*b) && !saves_nothing(*b))
            .filter(|b| !create_engine::world::keeps_state(*b))
            .collect();
        assert_eq!(missing, []);
    }

    #[test]
    fn data_placed_without_the_marker_is_read_outside_an_older_column() {
        let filter = Tag::Compound(Compound::from([(
            "id".into(),
            Tag::String("minecraft:diamond".into()),
        )]));
        // `block_entity_data` on an item: Create's keys alone, as `loadWithComponents` reads them.
        let placed = Compound::from([
            ("id".into(), Tag::String("create:kinetic".into())),
            ("Filter".into(), filter.clone()),
        ]);
        let (fields, sure) = loaded(SUBSYSTEMS, Block::BrassFunnel, &placed, false).unwrap();
        assert_eq!(fields.get(&"Filter".into()), Some(&filter));
        assert!(fields.get(&"id".into()).is_none());
        assert!(!sure);
        assert!(read(sure, false));
        assert!(!read(sure, true));
        // Saved with the fields, or loaded into an entity that had them: always read.
        let mut saved = placed.clone();
        saved.insert(MARKER.into(), Tag::Byte(1));
        let (_, sure) = loaded(SUBSYSTEMS, Block::BrassFunnel, &saved, false).unwrap();
        assert!(sure && read(sure, true));
        let (_, sure) = loaded(SUBSYSTEMS, Block::BrassFunnel, &placed, true).unwrap();
        assert!(sure && read(sure, true));
        // Nothing of the block's own: nothing to read.
        let other = Compound::from([("id".into(), Tag::String("create:kinetic".into()))]);
        assert!(loaded(SUBSYSTEMS, Block::BrassFunnel, &other, false).is_none());
        let marked = Compound::from([(MARKER.into(), Tag::Byte(1))]);
        assert!(loaded(SUBSYSTEMS, Block::BrassFunnel, &marked, false).is_none());
    }

    /// `BlazeBurnerBlockEntity.read`'s keys are a burner's own: a `/setblock` with them is read,
    /// and so is the `BurnerState` an older port saved.
    #[test]
    fn a_burner_s_fields_are_create_s_keys() {
        let placed = Compound::from([
            ("fuelLevel".into(), Tag::Int(1)),
            ("burnTimeRemaining".into(), Tag::Int(300)),
            ("isCreative".into(), Tag::Byte(0)),
            ("BurnerState".into(), Tag::Compound(Compound::new())),
            ("Other".into(), Tag::Int(1)),
        ]);
        let (fields, sure) = loaded(SUBSYSTEMS, Block::BlazeBurner, &placed, false).unwrap();
        assert!(!sure);
        let mut keys: Vec<_> = fields.keys().map(|k| k.to_string_lossy()).collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "BurnerState",
                "burnTimeRemaining",
                "fuelLevel",
                "isCreative"
            ]
        );
    }

    /// `MillstoneBlockEntity.write` saves its `Timer`, so a millstone's milling goes on after a
    /// reload: the field is its block entity's own, read back with the rest.
    #[test]
    fn a_millstone_reads_back_its_timer() {
        let saved = Compound::from([
            ("id".into(), Tag::String("create:kinetic".into())),
            ("Timer".into(), Tag::Int(87)),
            (MARKER.into(), Tag::Byte(1)),
        ]);
        let (fields, sure) = loaded(SUBSYSTEMS, Block::Millstone, &saved, false).unwrap();
        assert!(sure);
        assert_eq!(fields.get(&"Timer".into()), Some(&Tag::Int(87)));
        // Not another block's.
        assert!(
            loaded(SUBSYSTEMS, Block::Basin, &saved, false)
                .is_none_or(|(f, _)| !f.contains_key(&"Timer".into()))
        );
    }

    #[test]
    fn write_record_skips_marker_for_non_create_entities() {
        let level = LevelRef::new(
            crate::platform::WorldEpoch::new(0),
            crate::platform::DimensionKey::OVERWORLD,
        );
        let pos = [1, 64, 2];
        let mut tag = Compound::new();
        write_record(SUBSYSTEMS, level, pos, None, &mut tag);
        assert!(
            !tag.contains_key(&MARKER.into()),
            "an unrelated block or failed alias sharing a type must not receive create:fields"
        );
        write_record(SUBSYSTEMS, level, pos, Some(Block::Shaft), &mut tag);
        assert_eq!(tag.get(&MARKER.into()), Some(&Tag::Byte(1)));
    }

    /// #1250: a column read and saved before the game tells of its block entities
    /// (`block_entity_on_load`), as it closes or opens the world: they keep what they loaded.
    #[test]
    fn a_column_saved_before_its_blocks_are_told_of_keeps_their_settings() {
        use crate::glue::kinetics::{kind, read_entity, register_kinetics};
        use crate::glue::trains::test_server::{AIR, TestServer, isolated_assembly};
        const KEPT: [(&str, &[(&str, i32)]); 6] = [
            ("create:creative_motor[facing=west]", &[("ScrollValue", -8)]),
            (
                "create:rotation_speed_controller[axis=x]",
                &[("ScrollValue", 64)],
            ),
            (
                "create:pulse_repeater[facing=north,inverted=false,powered=false,powering=false]",
                &[("ScrollValue", 40), ("State", 0)],
            ),
            (
                "create:linear_chassis[axis=z,sticky_bottom=false,sticky_top=true]",
                &[("ChassisRange", 5)],
            ),
            (
                "create:mechanical_bearing[facing=up]",
                &[("ScrollOption", 1)],
            ),
            (
                "create:analog_lever[face=floor,facing=north]",
                &[("State", 7), ("ChangeTimer", 0)],
            ),
        ];
        isolated_assembly(
            "glue::entity_data::tests::a_column_saved_before_its_blocks_are_told_of_keeps_their_settings",
            || {
                let names = KEPT.map(|(name, _)| (name, 0));
                let (mut s, world) = TestServer::with_extra_states(&[], &names, |r| {
                    register_kinetics(r);
                    crate::glue::persist::register(r);
                });
                crate::glue::world::with_test_world(world, || {
                    let at = |i: usize| [2 * i as i32, 64, 0];
                    let level = s.level().level;
                    for (i, (name, fields)) in KEPT.iter().enumerate() {
                        s.place(at(i), name);
                        s.set_entity_kind(at(i), kind().unwrap());
                        let mut data: Compound = fields
                            .iter()
                            .map(|(k, v)| ((*k).into(), Tag::Int(*v)))
                            .collect();
                        data.insert(MARKER.into(), Tag::Byte(1));
                        s.entity_data.insert(at(i), data.clone());
                        let block = s.level().info(at(i)).unwrap().0;
                        note_loaded(level, at(i), block, data);
                    }
                    let saved = |s: &TestServer, when: &str| {
                        for (i, (name, fields)) in KEPT.iter().enumerate() {
                            let mut tag = s.entity_data[&at(i)].clone();
                            write_record(SUBSYSTEMS, level, at(i), None, &mut tag);
                            for (k, v) in *fields {
                                let got = tag.get(&(*k).into());
                                assert_eq!(got, Some(&Tag::Int(*v)), "{name} {k}, {when}");
                            }
                        }
                    };
                    let publish = |s: &mut TestServer| {
                        crate::glue::persist::mark_unsaved(0, [0, 0]);
                        crate::glue::persist::publish(&mut s.level());
                    };
                    crate::glue::load_entities(&mut s.level());
                    publish(&mut s);
                    saved(&s, "before they are told of");
                    for i in 0..KEPT.len() {
                        let state = s.level().block(at(i));
                        let data = s.entity_data[&at(i)].clone();
                        with_world(|w| read_entity(w, 0, at(i), state, &data));
                    }
                    publish(&mut s);
                    saved(&s, "after");
                    // One that is gone keeps nothing.
                    with_world(|w| w.dims[0] = Default::default());
                    s.place(at(0), AIR);
                    publish(&mut s);
                    let kept = [0, 1].map(|i| {
                        RECORDS.with_borrow(|r| {
                            let record = r.get(&(level, at(i)));
                            record.is_some_and(|r| r.fields.contains_key(&"ScrollValue".into()))
                        })
                    });
                    assert_eq!(kept, [false, true]);
                });
            },
        );
    }

    /// What an older version kept in the column for its blocks stays there until the engine has
    /// them to save it themselves.
    #[test]
    fn an_older_column_keeps_its_data_until_its_blocks_are_told_of() {
        use crate::glue::kinetics::{kind, read_entity, register_kinetics};
        use crate::glue::trains::test_server::{MOTOR, TestServer, isolated_assembly};
        use crate::platform::Holder;
        isolated_assembly(
            "glue::entity_data::tests::an_older_column_keeps_its_data_until_its_blocks_are_told_of",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[], |r| {
                    register_kinetics(r);
                    crate::glue::persist::register(r);
                });
                crate::glue::world::with_test_world(world, || {
                    let at = [4, 64, 4];
                    s.place(at, MOTOR);
                    s.set_entity_kind(at, kind().unwrap());
                    s.entity_data.insert(at, Compound::new());
                    let level = s.level().level;
                    let entity = s.level().host.block_entity(level, at).unwrap();
                    ENTITIES.with_borrow_mut(|e| e.insert((level, at), entity));
                    let motors = Tag::IntArray(vec![4, 64, 4, -8]);
                    let old = Compound::from([("motors".into(), motors)]);
                    crate::glue::trains::railway_data::mark_loaded();
                    let key = crate::glue::persist::column_key().unwrap();
                    key.set(&mut *s.level().host, Holder::Chunk([0, 0]), old.clone())
                        .unwrap();
                    crate::glue::ensure_column_in(&mut s.level(), [0, 0]);
                    crate::glue::persist::publish(&mut s.level());
                    assert_eq!(crate::glue::persist::read(&mut s.level(), [0, 0]), old);
                    assert!(crate::glue::persist::marked(0, at));
                    let state = s.level().block(at);
                    with_world(|w| read_entity(w, 0, at, state, &Compound::new()));
                    crate::glue::persist::publish(&mut s.level());
                    let left = crate::glue::persist::read(&mut s.level(), [0, 0]);
                    assert!(!crate::glue::persist::holds_legacy(&left));
                    let mut tag = Compound::new();
                    write_record(SUBSYSTEMS, level, at, None, &mut tag);
                    assert_eq!(tag.get(&"ScrollValue".into()), Some(&Tag::Int(-8)));
                });
            },
        );
    }

    const FROM: [i32; 3] = [4, 64, 4];
    const TO: [i32; 3] = [9, 70, 9];

    /// Runs `set` on a placed `name`, then gives the game's own data of it to one placed at
    /// [`TO`], as `/clone` does, and runs `check`.
    fn cloned(
        test: &str,
        name: &'static str,
        set: impl FnOnce(&mut ServerLevel<'_>),
        check: impl FnOnce(&mut ServerLevel<'_>),
    ) {
        use crate::glue::kinetics::{kind, register_kinetics};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(&format!("glue::entity_data::tests::{test}"), || {
            let (mut s, world) =
                TestServer::with_extra_states(&[], &[(name, 0)], register_kinetics);
            crate::glue::world::with_test_world(world, || {
                for pos in [FROM, TO] {
                    s.place(pos, name);
                    s.set_entity_kind(pos, kind().unwrap());
                    s.entity_data.insert(pos, Compound::new());
                }
                set(&mut s.level());
                save(&mut s.level(), [0, 0]);
                let data = s.entity_data[&FROM].clone();
                let mut lv = s.level();
                let block = lv.info(FROM).unwrap().0;
                let fields = copied(SUBSYSTEMS, block, &own_fields(SUBSYSTEMS, block, &data));
                for s in SUBSYSTEMS {
                    s.load_entity(&mut lv, TO, block, &fields);
                }
                check(&mut lv);
            });
        });
    }

    #[test]
    fn contraption_controls_are_copied_with_their_settings() {
        use create_engine::actors::Controls;
        let set = Controls {
            filter: Some("minecraft:diamond".into()),
            disabled: true,
            powered: false,
        };
        let want = set.clone();
        cloned(
            "contraption_controls_are_copied_with_their_settings",
            "create:contraption_controls[facing=north,open=false,waterlogged=false]",
            |lv| {
                with_world(|w| w.dims[lv.dim].controls.insert(FROM, set));
            },
            |lv| {
                let got = with_world(|w| w.dims[lv.dim].controls.get(&TO).cloned()).unwrap();
                assert_eq!(got, Some(want));
            },
        );
    }

    #[test]
    fn a_roller_is_copied_with_its_filter_and_mode() {
        let mode = create_engine::actors::RollingMode::ALL[1];
        cloned(
            "a_roller_is_copied_with_its_filter_and_mode",
            "create:mechanical_roller[facing=north,waterlogged=false]",
            |lv| {
                let settings = (Some("minecraft:stone".into()), mode);
                with_world(|w| w.dims[lv.dim].rollers.insert(FROM, settings));
            },
            |lv| {
                let got = with_world(|w| w.dims[lv.dim].rollers.get(&TO).cloned()).unwrap();
                assert_eq!(got, Some((Some("minecraft:stone".into()), mode)));
            },
        );
    }

    #[test]
    fn a_cart_assembler_is_copied_with_its_mode() {
        use crate::glue::trains::carts::{assembler_mode, set_assembler_mode};
        cloned(
            "a_cart_assembler_is_copied_with_its_mode",
            "create:cart_assembler[backwards=false,powered=false,rail_shape=north_south,rail_type=regular,waterlogged=false]",
            |lv| set_assembler_mode(lv.dim, FROM, 1),
            |lv| {
                assert_eq!(assembler_mode(lv.dim, TO), 1);
                // No one else keeps the option it loaded.
                assert_eq!(with_world(|w| w.dims[lv.dim].scroll_options.len()), Some(0));
            },
        );
    }

    /// The mode an older version kept in the world's file alone is copied once the column loads.
    #[test]
    fn an_older_cart_assembler_s_column_is_saved_again() {
        use crate::glue::trains::carts::{Carts, set_assembler_mode};
        cloned(
            "an_older_cart_assembler_s_column_is_saved_again",
            "create:cart_assembler[backwards=false,powered=false,rail_shape=north_south,rail_type=regular,waterlogged=false]",
            |_| {},
            |lv| {
                let load = |lv: &mut ServerLevel<'_>| {
                    crate::glue::persist::clear();
                    Carts.chunk_load(lv, [0, 0], &Compound::new());
                    crate::glue::persist::marked(lv.dim, FROM)
                };
                assert!(!load(lv));
                set_assembler_mode(lv.dim, FROM, 1);
                assert!(load(lv));
            },
        );
    }

    #[test]
    fn only_what_differs_is_compared() {
        let of = |entries: &[(&str, i32)]| -> Compound {
            entries
                .iter()
                .map(|(k, v)| ((*k).into(), Tag::Int(*v)))
                .collect()
        };
        let within = |c: Compound| Compound::from([("in".into(), Tag::Compound(c))]);
        let both = |a, b| differing(&within(a), &within(b));
        let empty = Compound::new;
        assert_eq!(both(of(&[("x", 1)]), of(&[("x", 1)])), (empty(), empty()));
        assert_eq!(
            both(of(&[("x", 1), ("y", 2)]), of(&[("x", 1), ("y", 3)])),
            (within(of(&[("y", 2)])), within(of(&[("y", 3)])))
        );
        assert_eq!(
            both(of(&[("x", 1)]), of(&[("x", 1), ("z", 4)])),
            (within(empty()), within(of(&[("z", 4)])))
        );
        assert_eq!(
            differing(&of(&[("x", 1)]), &empty()),
            (of(&[("x", 1)]), empty())
        );
    }

    #[test]
    fn a_copy_has_no_structure_of_its_original() {
        let structure = Tag::Compound(Compound::new());
        for (block, gone) in [
            (Block::MechanicalBearing, "Bearing"),
            (Block::MechanicalPiston, "Piston"),
            (Block::RopePulley, "Lift"),
        ] {
            let fields = Compound::from([
                (gone.into(), structure.clone()),
                ("AssembleNextTick".into(), Tag::Byte(1)),
                (MARKER.into(), Tag::Byte(1)),
            ]);
            let kept = copied(SUBSYSTEMS, block, &fields);
            assert_eq!(kept.len(), 1, "{block:?}");
        }
    }

    /// What changes every tick as a machine works costs no write; its items and settings do.
    #[test]
    fn progress_alone_is_not_written_for_copies() {
        let nested = |entries: &[(&str, Tag)]| -> Tag {
            Tag::Compound(
                entries
                    .iter()
                    .map(|(k, v)| ((*k).into(), v.clone()))
                    .collect(),
            )
        };
        let belt = |at: i32, count: i32| {
            let items = ("items", Tag::IntArray(vec![at, at, at, count, 0]));
            [("Inventory", nested(&[items]))]
        };
        let pipe = |progress: i32, fluid: i32| {
            let flow = nested(&[("Progress", Tag::Int(progress)), ("Fluid", Tag::Int(fluid))]);
            [(
                "Connections",
                nested(&[("south", nested(&[("Flow", flow)]))]),
            )]
        };
        let conveyor = |at: i32, item: i32| {
            let package = nested(&[("Position", Tag::Int(at)), ("Item", Tag::Int(item))]);
            let looping = nested(&[("LoopingPackages", Tag::List(vec![package]))]);
            [("ChainConveyor", Tag::List(vec![looping]))]
        };
        let burner = |left: i32| [("burnTimeRemaining", Tag::Int(left))];
        let timer = |left: i32| [("Timer", Tag::Int(left))];
        let gauge = |count: i32, age: i32| {
            let promise = nested(&[("Count", Tag::IntArray(vec![count, age]))]);
            let panel = nested(&[("Promises", Tag::List(vec![promise]))]);
            [("GaugePanels", Tag::List(vec![panel]))]
        };
        for (block, was, now, writes) in [
            (Block::Belt, belt(1, 3), belt(2, 3), false),
            (Block::Belt, belt(1, 3), belt(1, 2), true),
            (Block::FluidPipe, pipe(1, 4), pipe(2, 4), false),
            (Block::FluidPipe, pipe(1, 4), pipe(1, 5), true),
            (Block::ChainConveyor, conveyor(1, 4), conveyor(2, 4), false),
            (Block::ChainConveyor, conveyor(1, 4), conveyor(1, 5), true),
            (Block::BlazeBurner, burner(300), burner(299), false),
            (Block::BlazeBurner, burner(201), burner(200), true),
            (Block::Millstone, timer(9), timer(8), false),
            (Block::FactoryGauge, gauge(3, 40), gauge(3, 41), false),
            (Block::FactoryGauge, gauge(3, 40), gauge(2, 40), true),
        ] {
            let [was, now] = [was, now].map(|entries| Record {
                block,
                fields: entries.map(|(k, v)| (k.into(), v)).into_iter().collect(),
            });
            assert_eq!(worth_writing(SUBSYSTEMS, &was, &now), writes, "{block:?}");
        }
    }

    #[test]
    fn fields_gone_from_the_record_go_from_the_game_s_data() {
        let nested = |keys: &[&str]| -> Tag {
            Tag::Compound(keys.iter().map(|k| ((*k).into(), Tag::Int(1))).collect())
        };
        let deployer = Block::Deployer;
        let data = Compound::from([
            ("DeployerState".into(), nested(&["Held", "Mode"])),
            ("Items".into(), Tag::Int(3)),
        ]);
        let now = Compound::from([("DeployerState".into(), nested(&["Mode"]))]);
        let got = with_fields(SUBSYSTEMS, [deployer; 2], data.clone(), now);
        assert_eq!(got.get(&"DeployerState".into()), Some(&nested(&["Mode"])));
        assert_eq!(got.get(&"Items".into()), Some(&Tag::Int(3)));
        let got = with_fields(SUBSYSTEMS, [deployer; 2], data, Compound::new());
        assert_eq!(
            got.len(),
            1,
            "a record gone empty leaves what isn't the port's"
        );
    }

    /// Settings an older version put in the column after this one saved the block entity win.
    #[test]
    fn an_older_column_s_settings_win_over_the_block_entity_s() {
        use crate::glue::contraptions::Contraptions;
        use create_engine::actors::RollingMode;
        for (name, set, mode) in [("set", "minecraft:dirt", 2), ("untouched", "", 0)] {
            cloned(
                "an_older_column_s_settings_win_over_the_block_entity_s",
                "create:mechanical_roller[facing=north,waterlogged=false]",
                |_| {},
                |lv| {
                    let fields = Compound::from([
                        (MARKER.into(), Tag::Byte(1)),
                        ("Filter".into(), Tag::String("minecraft:stone".into())),
                        ("ScrollValue".into(), Tag::Int(1)),
                    ]);
                    let block = Block::MechanicalRoller;
                    PENDING.with_borrow_mut(|p| {
                        p.push((lv.level, FROM, Record { block, fields }, true));
                    });
                    let rollers = Compound::from([
                        ("nums".into(), Tag::IntArray([&FROM[..], &[mode]].concat())),
                        ("filters".into(), Tag::List(vec![Tag::String(set.into())])),
                    ]);
                    let glue = Compound::from([("rollers".into(), Tag::Compound(rollers))]);
                    let column = Compound::from([("create_glue".into(), Tag::Compound(glue))]);
                    Contraptions.chunk_load(lv, [0, 0], &column);
                    load(lv, [0, 0], false);
                    let got = with_world(|w| w.dims[lv.dim].rollers[&FROM].clone()).unwrap();
                    let want = if set.is_empty() {
                        ("minecraft:stone", 1)
                    } else {
                        (set, 2)
                    };
                    assert_eq!(
                        got,
                        (Some(want.0.into()), RollingMode::ALL[want.1]),
                        "{name}"
                    );
                },
            );
        }
    }

    #[test]
    fn the_data_of_a_belt_s_controller_and_of_a_track_names_where_it_was() {
        use crate::glue::trains::saved::curves_to_nbt;
        let belt = |index| {
            let state = Compound::from([
                ("Controller".into(), Tag::IntArray(vec![1, 2, 3])),
                ("Index".into(), Tag::Int(index)),
                ("Length".into(), Tag::Int(3)),
            ]);
            let key = crate::glue::kinetics::BELT_STATE;
            Compound::from([(key.into(), Tag::Compound(state))])
        };
        assert_eq!(source(&belt(0)), Some([1, 2, 3]));
        assert_eq!(source(&belt(1)), None);
        let curve = create_engine::track_curves::Saved::from_numbers([1, 2, 3, 9, 2, 8], [0.; 18]);
        let track = Compound::from([("Connections".into(), curves_to_nbt(&[curve]))]);
        assert_eq!(source(&track), Some([1, 2, 3]));
        assert_eq!(source(&Compound::new()), None);
    }

    /// `/clone` of one segment over one of another belt: that belt breaks and its item drops. With
    /// the controller copied over too the item is gone, whichever comes first.
    #[test]
    fn a_segment_copied_over_a_belt_breaks_it() {
        use crate::glue::kinetics::{kind, register_kinetics};
        use crate::glue::trains::test_server::{
            BELT_EAST, BELT_END_EAST, BELT_MIDDLE_EAST, TestServer, isolated_assembly,
        };
        isolated_assembly(
            "glue::entity_data::tests::a_segment_copied_over_a_belt_breaks_it",
            || {
                let names = [BELT_EAST, BELT_MIDDLE_EAST, BELT_END_EAST];
                let (mut s, world) = TestServer::with_extra_states(&[], &[], register_kinetics);
                crate::glue::world::with_test_world(world, || {
                    for (out, taken, dropped, broken) in [
                        (None, vec![1], 1, vec![2, 0]),
                        (None, vec![2], 1, vec![1]),
                        (None, vec![0], 0, vec![1]),
                        (None, vec![0, 1, 2], 0, vec![]),
                        (None, vec![2, 1, 0], 0, vec![]),
                        (None, vec![1, 0], 0, vec![2]),
                        // Its end went by another command, which dropped the item.
                        (Some(2), vec![1, 0], 1, vec![]),
                    ] {
                        let at = |x: i32| [x, 64, 0];
                        let states: Vec<u32> = (0..)
                            .zip(names)
                            .map(|(x, name)| {
                                s.place(at(x), name);
                                s.set_entity_kind(at(x), kind().unwrap());
                                states::id(s.level().block_state(at(x)).unwrap()).unwrap()
                            })
                            .collect();
                        let item = create_engine::belt::Item::new("minecraft:stick", 3, 0, false);
                        with_world(|w| {
                            w.dims[0] = Default::default();
                            for (x, state) in (0..).zip(&states) {
                                w.apply_block_change(0, at(x), 0, *state, false);
                            }
                            let mut turns = w.block_entity_ticks(0, 0);
                            while turns.next(w).is_some() {}
                            let belt = w.dims[0].belts.get_mut(&at(0)).unwrap();
                            belt.items.items.push(item);
                        });
                        if let Some(x) = out {
                            let old = states[x as usize];
                            with_world(|w| w.apply_block_change(0, at(x), old, 0, false));
                        }
                        for &x in &taken {
                            crate::glue::entity_replaced(0, at(x), states[x as usize]);
                        }
                        with_world(|w| {
                            let d = &w.dims[0];
                            assert_eq!(d.belt_drops.len(), dropped, "{taken:?}");
                            assert_eq!(
                                d.belt_breaks,
                                broken.iter().map(|x| at(*x)).collect::<Vec<_>>()
                            );
                        });
                    }
                });
            },
        );
    }

    /// The mod is told of a column before its segments' block entities are: one that a function cuts
    /// in between takes the ones beside it along.
    #[test]
    fn a_belt_cut_before_its_block_entities_are_told_of_breaks() {
        use crate::glue::kinetics::{kind, register_kinetics};
        use crate::glue::trains::test_server::{
            AIR, BELT_EAST, BELT_END_EAST, BELT_MIDDLE_EAST, TestServer, isolated_assembly,
        };
        isolated_assembly(
            "glue::entity_data::tests::a_belt_cut_before_its_block_entities_are_told_of_breaks",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[], register_kinetics);
                crate::glue::world::with_test_world(world, || {
                    let at = |x: i32| [x, 64, 0];
                    for (x, name) in (0..).zip([BELT_EAST, BELT_MIDDLE_EAST, BELT_END_EAST]) {
                        s.place(at(x), name);
                        s.set_entity_kind(at(x), kind().unwrap());
                        let marked = Compound::from([(MARKER.into(), Tag::Byte(1))]);
                        s.entity_data.insert(at(x), marked);
                    }
                    crate::glue::COLUMNS.with_borrow_mut(|c| c.insert((0, [0, 0])));
                    let cut = s.level().block(at(1));
                    // Whether the one that is cut was told of before the others, with its column.
                    for known in [false, true] {
                        s.place(at(1), BELT_MIDDLE_EAST);
                        s.set_entity_kind(at(1), kind().unwrap());
                        with_world(|w| {
                            w.dims[0] = Default::default();
                            if known {
                                let data = Compound::new();
                                crate::glue::kinetics::read_entity(w, 0, at(1), cut, &data);
                            }
                        });
                        arrive_at(&crate::glue::trains::test_server::LevelView(&s), 0, at(1));
                        s.place(at(1), AIR);
                        let flags = crate::glue::server::update_all();
                        crate::glue::block_changed(0, at(1), cut, 0, flags);
                        let breaks = with_world(|w| w.dims[0].belt_breaks.clone());
                        assert_eq!(breaks.unwrap(), [at(2), at(0)], "{known}");
                    }
                });
            },
        );
    }

    /// The mod's own write takes a segment out of the engine at once, and the host's notice of it
    /// comes later.
    #[test]
    fn a_belt_the_mod_broke_as_its_column_came_stays_gone() {
        use crate::glue::kinetics::{kind, read_entity, register_kinetics, write_now};
        use crate::glue::trains::test_server::{
            AIR, BELT_EAST, BELT_END_EAST, BELT_MIDDLE_EAST, LevelView, TestServer,
            isolated_assembly,
        };
        isolated_assembly(
            "glue::entity_data::tests::a_belt_the_mod_broke_as_its_column_came_stays_gone",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[], register_kinetics);
                crate::glue::world::with_test_world(world, || {
                    let at = |x: i32| [x, 64, 0];
                    let marked = Compound::from([(MARKER.into(), Tag::Byte(1))]);
                    for (x, name) in (0..).zip([BELT_EAST, BELT_MIDDLE_EAST, BELT_END_EAST]) {
                        s.place(at(x), name);
                        s.set_entity_kind(at(x), kind().unwrap());
                        s.entity_data.insert(at(x), marked.clone());
                    }
                    let old = [0, 1, 2].map(|x| s.level().block(at(x)));
                    crate::glue::COLUMNS.with_borrow_mut(|c| c.insert((0, [0, 0])));
                    arrive_at(&LevelView(&s), 0, at(1));
                    assert_eq!(ARRIVED.with_borrow(HashMap::len), 3);
                    for x in 0..3 {
                        with_world(|w| read_entity(w, 0, at(x), old[x as usize], &marked));
                    }
                    let air = s.state(AIR);
                    let flags = crate::glue::server::update_all();
                    s.held_notices = Some(Vec::new());
                    for x in 0..3 {
                        let lv = &mut s.level();
                        assert!(write_now(lv, at(x), |lv| lv.set_state(at(x), air, flags)));
                    }
                    s.release_notices();
                    let left = with_world(|w| [0, 1, 2].map(|x| w.state_at(0, at(x))));
                    assert_eq!(left, Some([None; 3]));
                });
            },
        );
    }

    /// `/clone` over the same block: the host tells no change, only data of a new block entity.
    #[test]
    fn a_block_copied_over_the_same_block_starts_afresh() {
        use crate::glue::kinetics::{kind, register_kinetics};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::entity_data::tests::a_block_copied_over_the_same_block_starts_afresh",
            || {
                let name = "create:deployer[axis_along_first=false,facing=south]";
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &[(name, 0)], register_kinetics);
                crate::glue::world::with_test_world(world, || {
                    // The fake level names every entity at a place alike: one of another place
                    // stands for the old one.
                    let [(level, state, old), (_, _, new)] = [TO, FROM].map(|pos| {
                        s.place(pos, name);
                        s.set_entity_kind(pos, kind().unwrap());
                        let lv = s.level();
                        let state = states::id(lv.block_state(pos).unwrap()).unwrap();
                        (
                            lv.level,
                            state,
                            lv.host.block_entity(lv.level, pos).unwrap(),
                        )
                    });
                    crate::glue::world::note_level(level, 0);
                    let held = || with_world(|w| w.dims[0].deployers[&FROM].held.clone()).unwrap();
                    let sword = Some(("minecraft:iron_sword".to_owned(), 1));
                    let update = crate::glue::server::update_all();
                    crate::glue::block_changed(0, FROM, 0, state, update);
                    with_world(|w| {
                        w.take_moved(0, FROM);
                        w.dims[0].deployers.get_mut(&FROM).unwrap().held = sword.clone();
                    });
                    attached(level, FROM, state, old);
                    attached(level, FROM, state, old);
                    assert_eq!(held(), sword, "data merged into it");
                    attached(level, FROM, state, new);
                    assert_eq!(held(), None);
                    assert!(moved(level, FROM), "the data is another's");
                });
            },
        );
    }

    /// A curve's data at the place it names: in the chunk it was saved with the curve is there,
    /// its other end loaded or not. A copy needs a track there, whichever level it came from.
    #[test]
    fn a_copied_curve_needs_its_other_end_in_every_level() {
        use crate::glue::kinetics::{kind, register_kinetics};
        use crate::glue::trains::saved::curves_to_nbt;
        use crate::glue::trains::test_server::{AIR, TestServer, isolated_assembly};
        use crate::platform::BlockUpdateFlags as Flags;
        const TRACK: &str = "create:track[shape=xo,turn=true,waterlogged=false]";
        const NETHER: &str = "minecraft:the_nether";
        const ENDS: [[i32; 3]; 2] = [[1, 64, 1], [9, 64, 9]];
        const UP: [[i32; 3]; 2] = [[1, 67, 1], [9, 67, 9]];
        enum Step {
            /// A track written, with the data of the first end or without.
            Placed([i32; 3], bool),
            /// The source of `/clone … move`.
            Moved([i32; 3]),
            /// Data loaded again, after the track joined the level.
            Again([i32; 3]),
        }
        use Step::*;
        let [[a, b], [a2, b2]] = [ENDS, UP];
        // What is there before, the commands of one tick, then the curves kept and dropped.
        let cases: &[(bool, &[Step], usize, usize)] = &[
            // From another level.
            (false, &[Placed(a, true)], 0, 0),
            (false, &[Placed(a, true), Again(a)], 0, 0),
            (false, &[Placed(a, true), Placed(b, false)], 1, 0),
            (false, &[Placed(a2, true)], 0, 0),
            // Within the level.
            (
                true,
                &[
                    Moved(a),
                    Moved(b),
                    Placed(a2, true),
                    Placed(b2, false),
                    Moved(a2),
                    Placed(a, true),
                ],
                0,
                1,
            ),
            (
                true,
                &[
                    Moved(a),
                    Moved(b),
                    Placed(a2, true),
                    Placed(b2, false),
                    Moved(a2),
                    Moved(b2),
                    Placed(a, true),
                    Placed(b, false),
                ],
                1,
                0,
            ),
        ];
        isolated_assembly(
            "glue::entity_data::tests::a_copied_curve_needs_its_other_end_in_every_level",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[], register_kinetics);
                crate::glue::world::with_test_world(world, || {
                    let curve =
                        create_engine::track_curves::Saved::from_numbers([1, 64, 1, 9, 64, 9], {
                            let mut f = [0.; 18];
                            f[..12].copy_from_slice(&[
                                1.5, 64., 1.5, 9.5, 64., 9.5, 1., 0., 0., 0., 0., -1.,
                            ]);
                            (f[13], f[16]) = (1., 1.);
                            f
                        });
                    let data = Compound::from([(
                        "Connections".into(),
                        curves_to_nbt(std::slice::from_ref(&curve)),
                    )]);
                    for (dim, name) in [(0, "minecraft:overworld"), (1, NETHER)] {
                        let level = s.level().level;
                        crate::glue::world::note_level(level, dim);
                        let write = |s: &mut TestServer, pos, is: &str, flags| {
                            let old = s.level_as(dim, name).block(pos);
                            s.place(pos, is);
                            let new = s.level_as(dim, name).block(pos);
                            crate::glue::block_changed(dim, pos, old, new, flags);
                        };
                        let arrives = |pos| {
                            let fields = own_fields(SUBSYSTEMS, Block::Track, &data);
                            let block = Block::Track;
                            came(level, pos, Record { block, fields }, true, &data);
                            with_world(|w| w.take_moved(dim, pos));
                        };
                        let curves = |s: &mut TestServer| {
                            // The overworld ticks first, and settles every level.
                            with_world(|w| w.settle_moves());
                            load(&mut s.level_as(dim, name), [0, 0], false);
                            with_world(|w| {
                                let c = &mut w.dims[dim].track_curves;
                                let dropped = std::mem::take(&mut c.dropped).len();
                                (c.column(0, 0).len(), dropped)
                            })
                            .unwrap()
                        };
                        let update = crate::glue::server::update_all();
                        for (n, (there, steps, kept, dropped)) in cases.iter().enumerate() {
                            with_world(|w| {
                                w.ensure_dimension(1);
                                w.dims[dim] = Default::default();
                            });
                            for pos in ENDS.into_iter().chain(UP) {
                                s.place(pos, AIR);
                            }
                            if *there {
                                for pos in ENDS {
                                    write(&mut s, pos, TRACK, update);
                                    s.set_entity_kind(pos, kind().unwrap());
                                }
                                arrives(a);
                                assert_eq!(curves(&mut s), (1, 0), "{name} {n}: before");
                            }
                            for step in *steps {
                                match *step {
                                    Placed(pos, with) => {
                                        write(&mut s, pos, TRACK, update);
                                        s.set_entity_kind(pos, kind().unwrap());
                                        if with {
                                            arrives(pos);
                                        }
                                    }
                                    Moved(pos) => {
                                        let set = Flags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS;
                                        write(&mut s, pos, AIR, set | Flags::SUPPRESS_DROPS);
                                    }
                                    Again(pos) => arrives(pos),
                                }
                            }
                            assert_eq!(curves(&mut s), (*kept, *dropped), "{name} {n}");
                        }
                        // A copy whose data isn't read leaves no mark either.
                        with_world(|w| w.dims[dim] = Default::default());
                        for pos in ENDS {
                            s.place(pos, AIR);
                        }
                        write(&mut s, a, TRACK, update);
                        let fields = own_fields(SUBSYSTEMS, Block::Track, &data);
                        let block = Block::Track;
                        came(level, a, Record { block, fields }, false, &data);
                        load(&mut s.level_as(dim, name), [0, 0], true);
                        // A chunk coming in: its blocks are not placed.
                        with_world(|w| w.dims[dim] = Default::default());
                        for pos in ENDS {
                            s.place(pos, AIR);
                        }
                        s.place(a, TRACK);
                        arrives(a);
                        assert_eq!(curves(&mut s), (1, 0), "{name}: loaded with its chunk");
                        arrives(a);
                        write(&mut s, a, AIR, update);
                        assert_eq!(curves(&mut s), (0, 1), "{name}: changed with /data, broken");
                        s.place(a, TRACK);
                        arrives(a);
                        write(&mut s, a, AIR, update);
                        assert_eq!(curves(&mut s), (0, 1), "{name}: broken as it loads");
                        s.place(a, TRACK);
                        arrives(a);
                        assert_eq!(curves(&mut s), (1, 0), "{name}: loaded again");
                        let fields = Compound::new();
                        let none = Record {
                            block: Block::Track,
                            fields: fields.clone(),
                        };
                        came(level, a, none, true, &fields);
                        write(&mut s, a, AIR, update);
                        assert_eq!(curves(&mut s), (0, 0), "{name}: taken out with /data");
                        with_world(|w| w.dims[dim] = Default::default());
                        s.place(a, AIR);
                        // A copy that came and went just before leaves no mark on it.
                        write(&mut s, a, TRACK, update);
                        arrives(a);
                        let set = Flags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS;
                        write(&mut s, a, AIR, set | Flags::SUPPRESS_DROPS);
                        write(&mut s, a, TRACK, update);
                        s.set_entity_kind(a, kind().unwrap());
                        merged(&s.level_as(dim, name), a, Block::Track, &data);
                        assert_eq!(curves(&mut s), (0, 0), "{name}: printed first");
                        // Its other end printed next, with its copy of the curve, joins them.
                        write(&mut s, b, TRACK, update);
                        s.set_entity_kind(b, kind().unwrap());
                        let copy = crate::glue::trains::saved::secondary_to_nbt(&curve);
                        let other = Compound::from([("Connections".into(), Tag::List(vec![copy]))]);
                        merged(&s.level_as(dim, name), b, Block::Track, &other);
                        assert_eq!(curves(&mut s), (1, 0), "{name}: printed second");
                    }
                });
            },
        );
    }

    #[test]
    fn an_entity_told_of_is_read_again_only_if_it_loaded_other_data() {
        use crate::glue::trains::test_server::{SHAFT_X, TestServer, isolated_assembly};
        isolated_assembly(
            "glue::entity_data::tests::an_entity_told_of_is_read_again_only_if_it_loaded_other_data",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[(SHAFT_X, 0)], |_| {});
                let at = [0, 64, 0];
                s.place(at, SHAFT_X);
                s.stand_entity(at);
                let holds = |n| Compound::from([("N".into(), Tag::Int(n))]);
                crate::glue::world::with_test_world(world, || {
                    for changed in [false, true] {
                        let lv = s.level();
                        let arrived = Arrived {
                            entity: lv.host.block_entity(lv.level, at).unwrap(),
                            state: lv.block(at),
                            block: Block::Shaft,
                            data: holds(1),
                            changed: false,
                        };
                        ARRIVED.with_borrow_mut(|a| a.insert((0, at), arrived));
                        s.entity_data.insert(at, holds(2));
                        if changed {
                            untold_loads(0, at);
                        }
                        let lv = s.level();
                        let entity = lv.host.block_entity(lv.level, at).unwrap();
                        let data = data_of(&*lv.host, 0, at, entity).unwrap();
                        let n = if changed { 2 } else { 1 };
                        assert_eq!(data.get(&"N".into()), Some(&Tag::Int(n)));
                        assert!(ARRIVED.with_borrow(HashMap::is_empty));
                    }
                });
            },
        );
    }

    #[test]
    fn a_part_read_before_the_mod_is_told_of_it_is_written_again() {
        use crate::glue::kinetics::{SAVED_KINETICS, read_entity, saved_kinetics_to_nbt};
        use crate::glue::trains::test_server::{SHAFT_X, TestServer, isolated_assembly};
        isolated_assembly(
            "glue::entity_data::tests::a_part_read_before_the_mod_is_told_of_it_is_written_again",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[(SHAFT_X, 0)], |_| {});
                let at = [0, 64, 0];
                s.place(at, SHAFT_X);
                s.stand_entity(at);
                crate::glue::world::with_test_world(world, || {
                    let written = |s: &mut TestServer, told: bool| {
                        with_world(|w| w.dims[0] = Default::default());
                        let kinetics = Tag::Compound(saved_kinetics_to_nbt(Default::default()));
                        let data = Compound::from([(SAVED_KINETICS.into(), kinetics)]);
                        let lv = s.level();
                        let (entity, state) =
                            (lv.host.block_entity(lv.level, at).unwrap(), lv.block(at));
                        if told {
                            with_world(|w| read_entity(w, 0, at, state, &data));
                        } else {
                            let arrived = Arrived {
                                entity,
                                state,
                                block: Block::Shaft,
                                data,
                                changed: false,
                            };
                            ARRIVED.with_borrow_mut(|a| a.insert((0, at), arrived));
                            untold(0, at);
                        }
                        with_world(|w| {
                            w.tick(0, &mut Vec::new());
                            w.take_kinetic_changes(0).contains(&at)
                        })
                        .unwrap()
                    };
                    assert!(!written(&mut s, true));
                    assert!(written(&mut s, false));
                });
            },
        );
    }

    /// `/clone … move` by the data the game has of `from`, and the writes of other commands.
    struct Commands<'a> {
        s: &'a mut crate::glue::trains::test_server::TestServer,
        name: &'static str,
        block: Block,
        data: HashMap<[i32; 3], Compound>,
    }

    impl Commands<'_> {
        fn write(&mut self, pos: [i32; 3], is: &str, flags: crate::platform::BlockUpdateFlags) {
            let old = self.s.level().block(pos);
            self.s.place(pos, is);
            self.s.entity_data.remove(&pos);
            let new = self.s.level().block(pos);
            crate::glue::block_changed(0, pos, old, new, flags);
            self.data.remove(&pos);
        }

        fn place(&mut self, pos: [i32; 3], data: Compound) {
            self.write(pos, self.name, crate::glue::server::update_all());
            self.s
                .set_entity_kind(pos, crate::glue::kinetics::kind().unwrap());
            let level = self.s.level().level;
            let fields = own_fields(SUBSYSTEMS, self.block, &data);
            note_loaded(level, pos, self.block, fields);
            PLACED.with_borrow_mut(|p| p.insert((level, pos)));
            self.data.insert(pos, data);
        }

        /// The block at `pos` is there with its chunk, and the mod is not told of either yet.
        fn come_untold(&mut self, pos: [i32; 3], mut data: Compound) {
            self.s.place(pos, self.name);
            self.s
                .set_entity_kind(pos, crate::glue::kinetics::kind().unwrap());
            data.insert(MARKER.into(), Tag::Byte(1));
            crate::glue::forget_column(0, [pos[0] >> 4, pos[2] >> 4]);
            self.s.entity_data.insert(pos, data.clone());
            let lv = self.s.level();
            let arrived = Arrived {
                entity: lv.host.block_entity(lv.level, pos).unwrap(),
                state: lv.block(pos),
                block: self.block,
                data,
                changed: false,
            };
            ARRIVED.with_borrow_mut(|a| a.insert((0, pos), arrived));
        }

        /// `/data` on the block that stands at `pos`: its entity loads all it holds again.
        fn data(&mut self, pos: [i32; 3]) {
            let level = self.s.level().level;
            let fields = own_fields(SUBSYSTEMS, self.block, &self.data[&pos]);
            note_loaded(level, pos, self.block, fields);
        }

        fn copy(&mut self, from: [i32; 3], to: [i32; 3], moved: bool) {
            let level = self.s.level().level;
            let mut data = self.data.get(&from).cloned().unwrap_or_default();
            write_record(SUBSYSTEMS, level, from, Some(self.block), &mut data);
            if moved {
                self.clear(from, true);
            }
            self.place(to, data);
        }

        fn clear(&mut self, pos: [i32; 3], moved: bool) {
            use crate::platform::BlockUpdateFlags as Flags;
            let air = crate::glue::trains::test_server::AIR;
            let set = Flags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS;
            let flags = if moved {
                set | Flags::SUPPRESS_DROPS
            } else {
                set
            };
            self.write(pos, air, flags);
        }

        fn destroy(&mut self, pos: [i32; 3]) {
            let air = crate::glue::trains::test_server::AIR;
            // Its block's drops have it (`glue::drops`), also where no tick began since it came.
            ARRIVED.with_borrow_mut(|a| a.remove(&(0, pos)));
            arrive_at(&crate::glue::trains::test_server::LevelView(self.s), 0, pos);
            untold(0, pos);
            if self.block == Block::Clipboard
                && let Some(stack) = crate::glue::decor::dropped_clipboard(0, pos)
            {
                self.s.dropped.push((pos.map(f64::from), stack.count()));
            }
            self.write(pos, air, crate::glue::server::update_all());
        }

        /// The next tick, and what dropped in it.
        fn dropped(&mut self) -> usize {
            let lv = &mut self.s.level();
            crate::glue::load_entities(lv);
            crate::glue::packages::Packages.level_tick(lv);
            crate::glue::decor::tick::settle(lv);
            crate::glue::copycat::Copycats.level_tick(lv);
            crate::glue::contraptions::controller::Controller.level_tick(lv);
            save(lv, [0, 0]);
            std::mem::take(&mut self.s.dropped).len()
        }
    }

    const FILTER: &str = "create:filter";
    const STONE: &str = "minecraft:stone";
    const BOX: &str = "create:cardboard_package_12x12";

    /// The data of a `block` that holds something.
    fn held(s: &crate::glue::trains::test_server::TestServer, block: Block) -> Compound {
        let stack = |s: &crate::glue::trains::test_server::TestServer, id: &str, n: u32| {
            Tag::Compound(s.stack_of(id, n).to_nbt(s).unwrap())
        };
        let filter = || stack(s, FILTER, 1);
        let text = |t: &str| Tag::String(t.into());
        let list = |c| Tag::List(vec![c]);
        let gold = || text("minecraft:gold_ingot");
        let coal = Tag::compound([
            ("Values", Tag::IntArray(vec![1, 3, 0])),
            ("Item", text("minecraft:coal")),
        ]);
        let data: Vec<(&str, Tag)> = match block {
            Block::Deployer => vec![
                ("Filter", filter()),
                (
                    "DeployerState",
                    Tag::compound([
                        ("Values", Tag::IntArray(vec![0, 0, 0, 5, 0, 0, 0])),
                        ("HeldItem", gold()),
                        ("Inventory", list(coal)),
                    ]),
                ),
            ],
            Block::ItemDrain => vec![(
                "DrainTank",
                Tag::compound([(
                    "HeldItem",
                    Tag::compound([("Item", gold()), ("Count", Tag::Int(5))]),
                )]),
            )],
            Block::MechanicalArm => vec![(
                "ArmState",
                Tag::compound([
                    ("v", Tag::IntArray(vec![0, 0, 0, 0, -1, 0, 0, 0, 5, 0])),
                    ("held", gold()),
                ]),
            )],
            Block::MechanicalSaw => vec![
                ("Filter", filter()),
                (
                    "Inventory",
                    Tag::compound([(
                        "Items",
                        list(Tag::compound([
                            ("Slot", Tag::Byte(0)),
                            ("id", gold()),
                            ("count", Tag::Int(5)),
                        ])),
                    )]),
                ),
            ],
            Block::CrushingWheelController => {
                vec![(
                    "CrusherState",
                    Tag::compound([(
                        "Items",
                        list(Tag::compound([("id", gold()), ("count", Tag::Int(5))])),
                    )]),
                )]
            }
            Block::MechanicalCrafter => vec![
                ("Phase", text("WAITING")),
                ("CountDown", Tag::Int(100)),
                ("Cover", Tag::Byte(1)),
                (
                    "GroupedItems",
                    Tag::compound([(
                        "Grid",
                        list(Tag::compound([
                            ("x", Tag::Int(0)),
                            ("y", Tag::Int(0)),
                            (
                                "item",
                                Tag::compound([("id", gold()), ("count", Tag::Int(1))]),
                            ),
                        ])),
                    )]),
                ),
            ],
            Block::WeightedEjector => vec![(
                "EjectorState",
                Tag::compound([
                    ("v", Tag::IntArray(vec![0, 0, 0, 3, 0, 1, 0, 0, 0, 0, 5])),
                    ("flying", list(gold())),
                ]),
            )],
            Block::Belt => vec![(
                "Inventory",
                Tag::compound([
                    ("items", Tag::IntArray(vec![1_056_964_608, 0, 0, 5, 0])),
                    ("ids", list(gold())),
                    ("positive", Tag::IntArray(vec![1])),
                ]),
            )],
            Block::BrassTunnel => vec![(
                "Filters",
                list(Tag::compound([("Side", Tag::Int(4)), ("Filter", filter())])),
            )],
            Block::SmartFluidPipe => {
                vec![("SmartPipe", Tag::compound([("Item", filter())]))]
            }
            Block::StockTicker => vec![(
                "StockTicker",
                list(Tag::compound([
                    ("ReceivedPayments", list(stack(s, "minecraft:stone", 5))),
                    ("Categories", list(filter())),
                ])),
            )],
            Block::FactoryGauge => vec![(
                "GaugePanels",
                Tag::List(
                    (0..3)
                        .map(|i| Tag::compound([("Slot", Tag::Byte(i))]))
                        .collect(),
                ),
            )],
            Block::Placard => vec![("PlacardItem", stack(s, STONE, 1))],
            Block::ItemHatch => vec![("HatchFilter", filter())],
            Block::Clipboard => vec![("ClipboardItem", stack(s, "create:clipboard", 1))],
            Block::Shaft => {
                let bracket = [("Wooden", Tag::Byte(1)), ("Kind", Tag::Int(2))];
                vec![("BracketState", Tag::compound(bracket))]
            }
            Block::Packager => {
                let held = Tag::compound([("Item", stack(s, BOX, 1))]);
                vec![("Packager", list(Tag::compound([("HeldBox", held)])))]
            }
            Block::LecternController => {
                let blank = vec![Tag::String("".into()); 12];
                vec![("ControllerData", Tag::List(blank))]
            }
            Block::CopycatPanel => vec![("CopycatItem", stack(s, STONE, 1))],
            _ => vec![("Filter", filter())],
        };
        data.into_iter().map(|(k, t)| (k.into(), t)).collect()
    }

    /// A block set with its data and gone in the same tick: what it held drops once, or goes as
    /// the command cleared it, and the next one there has none of it.
    #[test]
    fn what_a_block_gone_before_its_data_was_read_held_drops_once() {
        use crate::glue::kinetics::register_kinetics;
        use crate::glue::stock::dropping;
        use crate::glue::trains::test_server::{BELT_EAST, TestServer, isolated_assembly};
        const AT: [i32; 3] = [4, 64, 4];
        /// All that waits to drop in the level, taken. With `effects` a removal's side effects run
        /// (`spill_removed`); without, only the deployers a command left drop.
        fn falls(effects: bool) -> usize {
            let engine = with_world(|w| {
                let d = &mut w.dims[0];
                let left = std::mem::take(&mut d.deployers_left);
                let deployers = std::mem::take(&mut d.removed_deployers)
                    .into_iter()
                    .filter(|(at, _)| effects || left.iter().any(|(p, _)| p == at))
                    .map(|(_, dp)| dp);
                let slots = std::mem::take(&mut d.removed_inventories)
                    .into_values()
                    .filter(|_| effects);
                d.crafter_ejected.clear();
                deployers
                    .map(|dp| create_engine::deployer::discarded(&dp, Vec::new()).len())
                    .chain(slots.map(|v| v.iter().flatten().count()))
                    .sum::<usize>()
                    + std::mem::take(&mut d.drain_drops).len()
                    + std::mem::take(&mut d.arm_drops).len()
                    + std::mem::take(&mut d.ejector_drops).len()
                    + std::mem::take(&mut d.crafter_drops).len()
                    + std::mem::take(&mut d.belt_drops).len()
                    + std::mem::take(&mut d.dropped_filters).len()
                    + std::mem::take(&mut d.detectors.dropped).len()
            });
            engine.unwrap() + dropping(0)
        }
        fn tick(c: &mut Commands) {
            with_world(|w| w.settle_moves());
            crate::glue::load_entities(&mut c.s.level());
        }
        // Each with what drops as it is broken, and what `/setblock` leaves to drop.
        let blocks: [(&'static str, Block, usize, usize); 19] = [
            (
                "create:deployer[facing=down,axis_along_first=false]",
                Block::Deployer,
                3,
                2,
            ),
            ("create:item_drain", Block::ItemDrain, 1, 0),
            (
                "create:mechanical_arm[ceiling=false]",
                Block::MechanicalArm,
                1,
                0,
            ),
            (
                "create:mechanical_saw[facing=up,axis_along_first=true,flipped=false]",
                Block::MechanicalSaw,
                2,
                0,
            ),
            (
                "create:crushing_wheel_controller[facing=down,valid=true]",
                Block::CrushingWheelController,
                1,
                0,
            ),
            (
                "create:mechanical_crafter[facing=south,pointing=up]",
                Block::MechanicalCrafter,
                2,
                2,
            ),
            (
                "create:weighted_ejector[facing=east]",
                Block::WeightedEjector,
                1,
                1,
            ),
            ("create:basin[facing=down]", Block::Basin, 1, 0),
            ("create:smart_chute[powered=false]", Block::SmartChute, 1, 0),
            (
                "create:brass_funnel[facing=up,extracting=false,powered=false]",
                Block::BrassFunnel,
                1,
                0,
            ),
            (
                "create:brass_tunnel[axis=x,shape=straight]",
                Block::BrassTunnel,
                1,
                1,
            ),
            (BELT_EAST, Block::Belt, 1, 0),
            (
                "create:mechanical_roller[facing=south]",
                Block::MechanicalRoller,
                1,
                1,
            ),
            (
                "create:contraption_controls[facing=south]",
                Block::ContraptionControls,
                1,
                0,
            ),
            (
                "create:smart_fluid_pipe[face=floor,facing=east]",
                Block::SmartFluidPipe,
                1,
                0,
            ),
            (
                "create:content_observer[facing=south,powered=false,target=wall]",
                Block::ContentObserver,
                1,
                0,
            ),
            (
                "create:stockpile_switch[facing=south,target=wall]",
                Block::StockpileSwitch,
                1,
                0,
            ),
            (
                "create:stock_ticker[facing=north]",
                Block::StockTicker,
                2,
                0,
            ),
            (
                "create:factory_gauge[face=floor,facing=north,powered=false]",
                Block::FactoryGauge,
                2,
                2,
            ),
        ];
        isolated_assembly(
            "glue::entity_data::tests::what_a_block_gone_before_its_data_was_read_held_drops_once",
            || {
                let names: Vec<(&str, u16)> = blocks
                    .iter()
                    .filter(|b| b.1 != Block::Belt)
                    .map(|b| (b.0, 0))
                    .collect();
                let (mut s, world) =
                    TestServer::with_extra_states_and_items(&names, &[FILTER], register_kinetics);
                crate::glue::world::with_test_world(world, || {
                    crate::glue::world::note_level(s.level().level, 0);
                    crate::glue::load_entities(&mut s.level());
                    for (name, block, broken, set) in blocks {
                        let data = held(&s, block);
                        let mut c = Commands {
                            s: &mut s,
                            name,
                            block,
                            data: HashMap::new(),
                        };
                        type Goes = fn(&mut Commands);
                        let goes: [(&str, Goes, usize); 3] = [
                            ("broken", |c| c.destroy(AT), broken),
                            ("set", |c| c.clear(AT, false), set),
                            ("moved", |c| c.clear(AT, true), 0),
                        ];
                        for (how, goes, want) in goes {
                            for late in ["at once", "untold", "later", "after /data", "emptied"] {
                                let stood = !matches!(late, "at once" | "untold");
                                // Belts form with their tick; that read is the chain's.
                                if stood && block == Block::Belt {
                                    continue;
                                }
                                // Their data is never without what they hold.
                                let always = [Block::ItemDrain, Block::CrushingWheelController];
                                if late == "emptied" && always.contains(&block) {
                                    continue;
                                }
                                if late == "untold" {
                                    c.come_untold(AT, data.clone());
                                } else {
                                    c.place(AT, data.clone());
                                }
                                if stood {
                                    tick(&mut c);
                                }
                                let mut want = want;
                                if late == "after /data" {
                                    c.data(AT);
                                } else if late == "emptied" {
                                    // What a deployer holds is read once, as it comes.
                                    want = match (block, how) {
                                        (Block::Deployer, "broken" | "set") => 2,
                                        _ => 0,
                                    };
                                    c.data.insert(AT, Compound::new());
                                    c.data(AT);
                                }
                                goes(&mut c);
                                tick(&mut c);
                                assert_eq!(falls(how == "broken"), want, "{name} {how} {late}");
                                c.write(AT, name, crate::glue::server::update_all());
                                tick(&mut c);
                                c.destroy(AT);
                                tick(&mut c);
                                assert_eq!(falls(true), 0, "{name} {how} {late}: the next one");
                            }
                        }
                        if block == Block::Deployer {
                            // Another put over it in the same tick: the game tells no change.
                            let other = AT.map(|v| v + 1);
                            c.place(other, data.clone());
                            c.place(AT, data.clone());
                            let lv = c.s.level();
                            let (level, state) = (lv.level, lv.block(AT));
                            let entity = |at| lv.host.block_entity(level, at).unwrap();
                            let (was, is) = (entity(AT), entity(other));
                            ENTITIES.with_borrow_mut(|e| e.insert((level, AT), was));
                            attached(level, AT, state, is);
                            tick(&mut c);
                            assert_eq!(falls(false), set, "{name} replaced");
                            c.destroy(AT);
                            c.destroy(other);
                            tick(&mut c);
                            falls(true);
                        }
                    }
                });
            },
        );
    }

    /// A belt moved by `/clone … move` whose copy breaks before its data is read: what it held drops
    /// from where it was, and not from the copy too.
    #[test]
    fn a_moved_belt_whose_only_copy_breaks_drops_its_items_once() {
        use crate::glue::trains::test_server::{BELT_EAST, TestServer, isolated_assembly};
        isolated_assembly(
            "glue::entity_data::tests::a_moved_belt_whose_only_copy_breaks_drops_its_items_once",
            || {
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[],
                    crate::glue::kinetics::register_kinetics,
                );
                crate::glue::world::with_test_world(world, || {
                    crate::glue::world::note_level(s.level().level, 0);
                    let [here, there, second] = [[4, 64, 4], [4, 70, 4], [4, 75, 4]];
                    for (copies, want) in [(&[there][..], 1), (&[there, second], 1)] {
                        let data = held(&s, Block::Belt);
                        let mut c = Commands {
                            s: &mut s,
                            name: BELT_EAST,
                            block: Block::Belt,
                            data: HashMap::new(),
                        };
                        c.place(here, data);
                        crate::glue::load_entities(&mut c.s.level());
                        for (i, to) in copies.iter().enumerate() {
                            with_world(|w| w.copy_came(0, *to, here));
                            c.copy(here, *to, i + 1 == copies.len());
                        }
                        c.destroy(there);
                        let fell = with_world(|w| {
                            w.settle_moves();
                            std::mem::take(&mut w.dims[0].belt_drops).len()
                        });
                        assert_eq!(fell, Some(want), "{copies:?}");
                        for at in copies {
                            c.clear(*at, false);
                        }
                        crate::glue::load_entities(&mut c.s.level());
                        with_world(|w| w.dims[0].belt_drops.clear());
                    }
                });
            },
        );
    }

    /// What a block held lies in the level before the save of the tick it went in, before the level
    /// ticks (the game may write the column then) and as the server stops, once.
    #[test]
    fn what_gone_blocks_held_lies_there_before_anything_is_written() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::platform::{dispatch_server_stopping, dispatch_world_save_start};
        type End = fn(&mut TestServer);
        const AT: [i32; 3] = [4, 64, 4];
        let blocks: [(&'static str, Block, usize, usize); 13] = [
            ("create:item_drain", Block::ItemDrain, 1, 0),
            (
                "create:mechanical_arm[ceiling=false]",
                Block::MechanicalArm,
                1,
                0,
            ),
            (
                "create:mechanical_crafter[facing=south,pointing=up]",
                Block::MechanicalCrafter,
                2,
                2,
            ),
            (
                "create:weighted_ejector[facing=east]",
                Block::WeightedEjector,
                1,
                1,
            ),
            (
                "create:brass_tunnel[axis=x,shape=straight]",
                Block::BrassTunnel,
                1,
                1,
            ),
            (
                "create:stock_ticker[facing=north]",
                Block::StockTicker,
                2,
                0,
            ),
            (
                "create:factory_gauge[face=floor,facing=north,powered=false]",
                Block::FactoryGauge,
                1,
                1,
            ),
            (
                "create:placard[face=wall,facing=north,powered=false,waterlogged=false]",
                Block::Placard,
                1,
                1,
            ),
            (
                "create:item_hatch[facing=north,open=false,waterlogged=false]",
                Block::ItemHatch,
                1,
                0,
            ),
            ("create:shaft[axis=x,waterlogged=false]", Block::Shaft, 1, 1),
            (
                "create:packager[facing=north,linked=false,powered=false]",
                Block::Packager,
                1,
                0,
            ),
            (
                "create:copycat_panel[facing=up,waterlogged=false]",
                Block::CopycatPanel,
                1,
                0,
            ),
            (
                "create:lectern_controller[facing=north,has_book=true,powered=false]",
                Block::LecternController,
                1,
                1,
            ),
        ];
        isolated_assembly(
            "glue::entity_data::tests::what_gone_blocks_held_lies_there_before_anything_is_written",
            || {
                let names = blocks.map(|b| (b.0, 0));
                let items = [
                    STONE,
                    FILTER,
                    BOX,
                    "minecraft:gold_ingot",
                    "create:crafter_slot_cover",
                    "create:factory_gauge",
                    "create:wooden_bracket",
                    "create:linked_controller",
                ];
                let (mut s, world) = TestServer::with_create(&names, &items);
                crate::glue::world::with_test_world(world, || {
                    crate::glue::world::note_level(s.level().level, 0);
                    let ends: [(&str, End); 4] = [
                        ("tick", |s| {
                            let level = s.level().level;
                            crate::platform::dispatch_level_tick_pre(
                                crate::platform::HostSide::Server(s),
                                level,
                            );
                        }),
                        ("frozen tick", |s| {
                            crate::glue::world::set_running(false);
                            let level = s.level().level;
                            crate::platform::dispatch_level_tick_pre(
                                crate::platform::HostSide::Server(s),
                                level,
                            );
                            crate::glue::world::set_running(true);
                        }),
                        ("save", |s| dispatch_world_save_start(s, true)),
                        ("stop", |s| dispatch_server_stopping(s, true)),
                    ];
                    for (name, block, broken, set) in blocks {
                        let data = held(&s, block);
                        for (how, end) in ends {
                            for (breaks, want) in [(true, broken), (false, set)] {
                                let mut c = Commands {
                                    s: &mut s,
                                    name,
                                    block,
                                    data: HashMap::new(),
                                };
                                c.s.whole_transactions = true;
                                if block == Block::CopycatPanel {
                                    // Its material is the game's to look up.
                                    c.place(AT, Compound::new());
                                    crate::glue::load_entities(&mut c.s.level());
                                    let stone = c.s.stack_of(STONE, 1);
                                    crate::glue::copycat::fill_copycat(AT, stone);
                                } else {
                                    c.place(AT, data.clone());
                                    crate::glue::load_entities(&mut c.s.level());
                                }
                                c.s.dropped_items.clear();
                                if breaks {
                                    c.destroy(AT);
                                } else {
                                    c.clear(AT, false);
                                }
                                assert_eq!(c.s.dropped_items.len(), 0, "{name} {how} {breaks}");
                                end(c.s);
                                let fell = std::mem::take(&mut c.s.dropped_items);
                                assert_eq!(fell.len(), want, "{name} {how} {breaks}: {fell:?}");
                                end(c.s);
                                assert_eq!(c.dropped(), fell.len(), "{name} {how}: once");
                            }
                        }
                    }
                });
            },
        );
    }

    /// A block gone before the mod read its data: what it held lies there before the save, once.
    #[test]
    fn what_a_block_held_that_went_unread_lies_there_before_the_save() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::platform::{dispatch_server_stopping, dispatch_world_save_start};
        type End = fn(&mut TestServer);
        const AT: [i32; 3] = [4, 64, 4];
        let blocks: [(&'static str, Block); 8] = [
            ("create:item_drain", Block::ItemDrain),
            ("create:mechanical_arm[ceiling=false]", Block::MechanicalArm),
            (
                "create:weighted_ejector[facing=east]",
                Block::WeightedEjector,
            ),
            ("create:stock_ticker[facing=north]", Block::StockTicker),
            (
                "create:placard[face=wall,facing=north,powered=false,waterlogged=false]",
                Block::Placard,
            ),
            (
                "create:item_hatch[facing=north,open=false,waterlogged=false]",
                Block::ItemHatch,
            ),
            (
                "create:packager[facing=north,linked=false,powered=false]",
                Block::Packager,
            ),
            (
                "create:copycat_panel[facing=up,waterlogged=false]",
                Block::CopycatPanel,
            ),
        ];
        isolated_assembly(
            "glue::entity_data::tests::what_a_block_held_that_went_unread_lies_there_before_the_save",
            || {
                let names = blocks.map(|b| (b.0, 0));
                let items = [STONE, FILTER, BOX, "minecraft:gold_ingot"];
                let (mut s, world) = TestServer::with_create(&names, &items);
                crate::glue::world::with_test_world(world, || {
                    crate::glue::world::note_level(s.level().level, 0);
                    let mut fell = |name, block, arrived: bool, end: Option<End>| {
                        let data = held(&s, block);
                        let mut c = Commands {
                            s: &mut s,
                            name,
                            block,
                            data: HashMap::new(),
                        };
                        c.s.whole_transactions = true;
                        if arrived {
                            c.come_untold(AT, data);
                        } else {
                            c.place(AT, data);
                        }
                        c.s.dropped_items.clear();
                        c.destroy(AT);
                        if let Some(end) = end {
                            end(c.s);
                        }
                        let saved = c.s.dropped_items.len();
                        for _ in 0..2 {
                            let level = c.s.level().level;
                            crate::platform::dispatch_level_tick_pre(
                                crate::platform::HostSide::Server(c.s),
                                level,
                            );
                        }
                        (saved, std::mem::take(&mut c.s.dropped_items).len())
                    };
                    for (name, block) in blocks {
                        for arrived in [false, true] {
                            let (_, want) = fell(name, block, arrived, None);
                            assert!(want > 0, "{name} {arrived}");
                            let ends: [End; 2] = [
                                |s| dispatch_world_save_start(s, true),
                                |s| dispatch_server_stopping(s, true),
                            ];
                            for end in ends {
                                let got = fell(name, block, arrived, Some(end));
                                assert_eq!(got, (want, want), "{name} {arrived}");
                            }
                        }
                    }
                    // What still waits once the world is closed is not the next one's.
                    let (name, block) = blocks[4];
                    let data = held(&s, block);
                    let mut c = Commands {
                        s: &mut s,
                        name,
                        block,
                        data: HashMap::new(),
                    };
                    c.place(AT, data);
                    c.destroy(AT);
                    let level = c.s.level().level;
                    assert!(any_left(level));
                    clear();
                    assert!(!any_left(level));
                });
            },
        );
    }

    /// A belt cut and a crafter of a chain broken before a save: what they and the ones beside them
    /// held lies there, and the save has those without it. What waits in another level stays.
    #[test]
    fn what_goes_with_a_gone_block_is_saved_without_what_it_dropped() {
        use crate::glue::trains::test_server::{
            BELT_EAST, BELT_END_EAST, BELT_MIDDLE_EAST, TestServer, isolated_assembly,
        };
        use crate::platform::dispatch_world_save_start as save;
        use create_engine::network::Place;
        const CRAFTER: &str = "create:mechanical_crafter[facing=south,pointing=left]";
        const GOLD: &str = "minecraft:gold_ingot";
        isolated_assembly(
            "glue::entity_data::tests::what_goes_with_a_gone_block_is_saved_without_what_it_dropped",
            || {
                let items = [GOLD, "create:crafter_slot_cover", "create:schedule"];
                let shaft = "create:shaft[axis=z,waterlogged=false]";
                let (mut s, world) = TestServer::with_create(&[(CRAFTER, 0), (shaft, 0)], &items);
                crate::glue::world::with_test_world(world, || {
                    crate::glue::world::note_level(s.level().level, 0);
                    let at = |x: i32| [x, 64, 0];
                    let kind = || crate::glue::kinetics::kind().unwrap();
                    let fell = |s: &mut TestServer| {
                        let fell = s.dropped_items.drain(..).map(|d| d.1);
                        fell.collect::<Vec<_>>()
                    };
                    let states: Vec<u32> = (0..)
                        .zip([BELT_EAST, BELT_MIDDLE_EAST, BELT_END_EAST])
                        .map(|(x, name)| {
                            s.place(at(x), name);
                            s.set_entity_kind(at(x), kind());
                            s.level().block(at(x))
                        })
                        .collect();
                    with_world(|w| {
                        for (x, state) in (0..).zip(&states) {
                            w.apply_block_change(0, at(x), 0, *state, false);
                        }
                        let mut turns = w.block_entity_ticks(0, 0);
                        while turns.next(w).is_some() {}
                        let belt = w.dims[0].belts.get_mut(&at(0)).unwrap();
                        let item = create_engine::belt::Item::new(GOLD, 3, 0, false);
                        belt.items.items.push(item);
                    });
                    s.whole_transactions = true;
                    let set = crate::platform::BlockUpdateFlags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS;
                    s.place(at(1), crate::glue::trains::test_server::AIR);
                    crate::glue::block_changed(0, at(1), states[1], 0, set);
                    save(&mut s, true);
                    assert_eq!(fell(&mut s), [GOLD], "the belt");
                    let left = |s: &mut TestServer| [0, 2].map(|x| s.level().block(at(x)));
                    assert!(left(&mut s).iter().all(|b| !states.contains(b)));
                    save(&mut s, true);
                    assert_eq!(fell(&mut s), [""; 0]);

                    let data = Compound::from([
                        ("Cover".into(), Tag::Byte(0)),
                        ("Phase".into(), Tag::String("WAITING".into())),
                        ("CountDown".into(), Tag::Int(100)),
                        (
                            "GroupedItems".into(),
                            held(&s, Block::MechanicalCrafter)
                                .remove(&"GroupedItems".into())
                                .unwrap(),
                        ),
                    ]);
                    let mut c = Commands {
                        s: &mut s,
                        name: CRAFTER,
                        block: Block::MechanicalCrafter,
                        data: HashMap::new(),
                    };
                    c.place(at(8), data.clone());
                    c.place(at(9), data);
                    crate::glue::load_entities(&mut c.s.level());
                    crate::glue::persist::publish(&mut c.s.level());
                    let grid = |c: &mut Commands| {
                        let level = c.s.level().level;
                        let record = RECORDS.with_borrow(|r| r.get(&(level, at(9))).cloned());
                        match record.unwrap().fields.get(&"GroupedItems".into()) {
                            Some(Tag::Compound(items)) => {
                                matches!(items.get(&"Grid".into()), Some(Tag::List(l)) if !l.is_empty())
                            }
                            _ => false,
                        }
                    };
                    assert!(grid(&mut c));
                    c.s.dropped_items.clear();
                    c.destroy(at(8));
                    save(c.s, true);
                    assert_eq!(fell(c.s), [GOLD, GOLD], "both grids");
                    assert!(!grid(&mut c), "the other crafter is saved without its own");
                    save(c.s, true);
                    assert_eq!(fell(c.s), [""; 0]);

                    let schedule = create_engine::schedule::Schedule {
                        entries: Vec::new(),
                        cyclic: true,
                        saved_progress: 0,
                    };
                    with_world(|w| {
                        for dim in [0, 1] {
                            let place = Place { dim, pos: at(3) };
                            let waits = &mut w.railway.dropped_schedules;
                            waits.push((place, schedule.clone()));
                        }
                        let d = &mut w.dims[0];
                        d.depot_drops.push((at(3), GOLD.to_owned(), 2));
                    });
                    save(&mut s, true);
                    let mut there = fell(&mut s);
                    there.sort();
                    assert_eq!(there, ["create:schedule", GOLD]);
                    let waits = with_world(|w| w.railway.dropped_schedules.len());
                    assert_eq!(waits, Some(1), "the other level's");
                });
            },
        );
    }

    /// Every step is a command of the same tick: what a block holds is never there twice after it,
    /// nor gone with a block broken before its data was read.
    #[test]
    fn what_several_commands_move_in_one_tick_is_there_once() {
        use crate::glue::kinetics::register_kinetics;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        const COPYCAT: &str = "create:copycat_panel[facing=up,waterlogged=false]";
        const A: [i32; 3] = [4, 64, 4];
        const B: [i32; 3] = [4, 64, 8];
        const C: [i32; 3] = [4, 64, 12];
        let blocks = [
            (
                "create:placard[face=wall,facing=north,powered=false,waterlogged=false]",
                Block::Placard,
            ),
            (
                "create:item_hatch[facing=north,open=false,waterlogged=false]",
                Block::ItemHatch,
            ),
            (
                "create:clipboard[face=wall,facing=north,written=true]",
                Block::Clipboard,
            ),
            ("create:shaft[axis=x,waterlogged=false]", Block::Shaft),
            (
                "create:packager[facing=north,linked=false,powered=false]",
                Block::Packager,
            ),
            (COPYCAT, Block::CopycatPanel),
            (
                "create:lectern_controller[facing=north,has_book=true,powered=false]",
                Block::LecternController,
            ),
        ];
        isolated_assembly(
            "glue::entity_data::tests::what_several_commands_move_in_one_tick_is_there_once",
            || {
                let names = blocks.map(|(name, _)| (name, 0));
                let items = [
                    STONE,
                    FILTER,
                    BOX,
                    "create:clipboard",
                    "create:wooden_bracket",
                    "create:linked_controller",
                ];
                let (mut s, world) =
                    TestServer::with_extra_states_and_items(&names, &items, register_kinetics);
                crate::glue::decor::register_clipboard(s.stack_of("create:clipboard", 1).item());
                crate::glue::world::with_test_world(world, || {
                    crate::glue::world::note_level(s.level().level, 0);
                    crate::glue::load_entities(&mut s.level());
                    for (name, block) in blocks {
                        let data = held(&s, block);
                        let mut c = Commands {
                            s: &mut s,
                            name,
                            block,
                            data: HashMap::new(),
                        };
                        type Step = fn(&mut Commands);
                        // These drop what they hold whatever sets the block.
                        let set = usize::from(matches!(
                            block,
                            Block::Placard | Block::Shaft | Block::LecternController
                        ));
                        let cases: [(Step, usize, usize); 9] = [
                            (|c| c.copy(A, B, true), 0, 1),
                            (
                                |c| {
                                    c.copy(A, B, true);
                                    c.copy(B, A, true);
                                },
                                0,
                                1,
                            ),
                            (
                                |c| {
                                    c.copy(A, B, true);
                                    c.copy(B, C, true);
                                },
                                0,
                                1,
                            ),
                            (
                                |c| {
                                    c.copy(A, B, false);
                                    c.copy(B, C, true);
                                },
                                0,
                                2,
                            ),
                            (
                                |c| {
                                    c.copy(A, B, true);
                                    c.destroy(B);
                                },
                                1,
                                0,
                            ),
                            (
                                |c| {
                                    c.copy(A, B, false);
                                    c.destroy(A);
                                    c.copy(B, A, true);
                                },
                                1,
                                1,
                            ),
                            (
                                |c| {
                                    c.copy(A, B, true);
                                    c.write(A, c.name, crate::glue::server::update_all());
                                    c.copy(A, C, true);
                                },
                                0,
                                1,
                            ),
                            (
                                |c| {
                                    c.copy(A, B, true);
                                    c.clear(B, false);
                                },
                                set,
                                0,
                            ),
                            (|c| c.clear(A, false), set, 0),
                        ];
                        // A lectern set without data has a blank controller, a clipboard is one
                        // with nothing on it.
                        let blank = matches!(block, Block::LecternController | Block::Clipboard);
                        for (n, (steps, drops, left)) in cases.iter().enumerate() {
                            // A copycat's material is the game's to look up.
                            if block == Block::CopycatPanel && n != 4 {
                                continue;
                            }
                            c.place(A, data.clone());
                            if block != Block::CopycatPanel {
                                assert_eq!(c.dropped(), 0, "{name} {n}: before");
                            }
                            steps(&mut c);
                            assert_eq!(c.dropped(), *drops, "{name} {n}: dropped");
                            for pos in [A, B, C] {
                                if c.s.level().block(pos) != 0 {
                                    c.destroy(pos);
                                }
                            }
                            let left = left + usize::from(blank && n == 6);
                            assert_eq!(c.dropped(), left, "{name} {n}: left");
                        }
                        if block == Block::Clipboard {
                            // One with nothing on it: its data names no item.
                            c.come_untold(A, Compound::new());
                            c.destroy(A);
                            assert_eq!(c.dropped(), 1, "plain, as its chunk comes in");
                            c.place(A, data.clone());
                            assert_eq!(c.dropped(), 0);
                            c.data
                                .insert(A, Compound::from([(MARKER.into(), Tag::Byte(1))]));
                            c.data(A);
                            c.destroy(A);
                            assert_eq!(c.dropped(), 1, "wiped with /data");
                        }
                        let goes: [(Step, usize); 2] =
                            [(|c| c.destroy(A), 1), (|c| c.clear(A, false), set)];
                        for (goes, want) in goes {
                            // Another, whose data is read before.
                            c.place(B, data.clone());
                            c.come_untold(A, data.clone());
                            goes(&mut c);
                            assert_eq!(c.dropped(), want, "{name}: as its chunk comes in");
                            c.destroy(B);
                            let other = usize::from(block != Block::CopycatPanel);
                            assert_eq!(c.dropped(), other, "{name}: the other one");
                            c.write(A, name, crate::glue::server::update_all());
                            c.dropped();
                            c.destroy(A);
                            let blank = usize::from(blank);
                            assert_eq!(c.dropped(), blank, "{name}: the next one");
                            if block == Block::CopycatPanel {
                                continue;
                            }
                            c.place(A, data.clone());
                            assert_eq!(c.dropped(), 0);
                            c.data(A);
                            goes(&mut c);
                            assert_eq!(c.dropped(), want, "{name}: changed with /data");
                        }
                        if block == Block::LecternController {
                            c.place(A, data.clone());
                            assert_eq!(c.dropped(), 0);
                            c.copy(A, B, true);
                            assert_eq!(c.dropped(), 0, "read before it moved");
                            c.destroy(B);
                            assert_eq!(c.dropped(), 1);
                            // One that stood, broken, and another set there and broken.
                            c.place(A, data.clone());
                            assert_eq!(c.dropped(), 0);
                            c.destroy(A);
                            c.place(A, data.clone());
                            c.destroy(A);
                            assert_eq!(c.dropped(), 2, "two in turn");
                        }
                        if set == 1 {
                            // Another put over it in the tick it was set: the game tells no change.
                            c.place(B, data.clone());
                            c.place(A, data.clone());
                            let lv = c.s.level();
                            let (level, state) = (lv.level, lv.block(A));
                            let entity = |at| lv.host.block_entity(level, at).unwrap();
                            let (was, is) = (entity(A), entity(B));
                            ENTITIES.with_borrow_mut(|e| e.insert((level, A), was));
                            attached(level, A, state, is);
                            let fields = own_fields(SUBSYSTEMS, block, &data);
                            note_loaded(level, A, block, fields);
                            assert_eq!(c.dropped(), 1, "{name}: the one replaced");
                            c.destroy(A);
                            c.destroy(B);
                            assert_eq!(c.dropped(), 2, "{name}: both that stood");
                            // The one replaced stood, and `/data` changed it in that tick.
                            c.place(B, data.clone());
                            c.place(A, data.clone());
                            assert_eq!(c.dropped(), 0);
                            ENTITIES.with_borrow_mut(|e| e.insert((level, A), was));
                            c.data(A);
                            attached(level, A, state, is);
                            let fields = own_fields(SUBSYSTEMS, block, &data);
                            note_loaded(level, A, block, fields);
                            assert_eq!(c.dropped(), 1, "{name}: the one changed and replaced");
                            c.destroy(A);
                            c.destroy(B);
                            assert_eq!(c.dropped(), 2, "{name}: both that stood then");
                        }
                        if block == Block::Placard {
                            // A copy put over it: the game tells no change.
                            c.place(B, data.clone());
                            c.place(A, data.clone());
                            assert_eq!(c.dropped(), 0);
                            let lv = c.s.level();
                            let copy = lv.host.block_entity(lv.level, B).unwrap();
                            let (level, state) = (lv.level, lv.block(A));
                            let known = lv.host.block_entity(level, A).unwrap();
                            ENTITIES.with_borrow_mut(|e| e.insert((level, A), known));
                            attached(level, A, state, known);
                            assert_eq!(c.dropped(), 0, "its own data again");
                            attached(level, A, state, copy);
                            assert_eq!(c.dropped(), 1, "the old one's item");
                            c.destroy(A);
                            c.destroy(B);
                            assert_eq!(c.dropped(), 1);
                        }
                    }
                });
            },
        );
    }
}
