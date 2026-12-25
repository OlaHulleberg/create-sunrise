//! Structures that wait to go back after their anchor went, kept in their column's saved data
//! (`removed`), and the columns that name one as landed there (`landed`): the engine says which
//! (`create_engine::kept`). Java puts them back inside the write that takes the anchor, so its
//! columns never need either.

use super::{Names, STRUCTURES, actors, add, bearings, lifts, unnum};
use crate::glue::persist::{mark_unsaved, rewrite};
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use crate::platform::{CodecContext, Compound, ItemStack, LevelHost, Tag};
use create_engine::actors::Carried;
use create_engine::contraption;
use create_engine::glue::Glue;
use create_engine::kept::column;
use create_engine::kinetics::Dir;
use create_engine::lifts::Held;
use create_engine::pos::saturating_sub;
use create_engine::world::{BearingKind, RemovedAnchor, Structure};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::time::{SystemTime, UNIX_EPOCH};

const REMOVED: &str = "removed";
const LANDED: &str = "landed";
const ID: &str = "id";
const WRITTEN: &str = "written";
const FACING: &str = "facing";
const LIFTS: &str = STRUCTURES[2].0;

thread_local! {
    /// The waiting structures as a save keeps them, by their number: a column is written where
    /// no block's or item's name can be asked for.
    static RECORDS: RefCell<HashMap<i64, Compound>> = RefCell::new(HashMap::new());
    static LAST: Cell<i64> = const { Cell::new(0) };
}

pub(crate) fn forget() {
    RECORDS.with_borrow_mut(HashMap::clear);
}

/// The names of a level that is only read.
struct Read<'a>(&'a dyn LevelHost, usize);

impl Names for Read<'_> {
    fn dim(&self) -> usize {
        self.1
    }
    fn state_text(&self, id: u32) -> Option<String> {
        self.0.state_string(unnum(id)?)
    }
    /// `ItemStack::to_nbt`, which needs a host.
    fn item_nbt(&self, stack: &ItemStack) -> Option<Compound> {
        let mut patch = stack
            .components()
            .map(|c| c.as_nbt().clone())
            .unwrap_or_default();
        if let Some(damage) = stack.damage_component() {
            patch.insert("minecraft:damage".into(), Tag::Int(damage as i32));
        }
        let id = CodecContext::empty().item_key_id(stack.item())?.into();
        let mut c = Compound::from([
            ("id".into(), Tag::String(id)),
            ("count".into(), Tag::Int(stack.count() as i32)),
        ]);
        if !patch.is_empty() {
            c.insert("components".into(), Tag::Compound(patch));
        }
        Some(c)
    }
}

/// The first number no structure has, in any game of this world.
fn first_free() -> i64 {
    let clock = SystemTime::now().duration_since(UNIX_EPOCH);
    clock
        .map_or(0, |t| t.as_nanos() as i64)
        .max(LAST.get().saturating_add(1))
}

/// Number `id` is in the world's files: later ones are higher, though the clock was set back.
pub(crate) fn known(id: i64) {
    LAST.set(LAST.get().max(id));
}

/// A number of its own for a train's change, which columns name as they do a structure.
pub(crate) fn new_id() -> i64 {
    let id = first_free();
    LAST.set(id);
    id
}

/// The block at `pos` of level `dim` goes before the mod was told of its column: what it moved is
/// in the `fields` it saved, and waits like that of any other anchor that went.
pub(crate) fn unread_gone(dim: usize, pos: [i32; 3], fields: &Compound) {
    let mut record = crate::glue::entity_data::join(fields, pos, "pos", &STRUCTURES);
    if record.is_empty() || super::anchor_moves(dim, pos) {
        return;
    }
    // One anchor has one, which a record holds as it is ([`to_nbt`]).
    if let Some(Tag::List(lifts)) = record.get(&LIFTS.into()) {
        let Some(lift) = lifts.first().cloned() else {
            return;
        };
        record.insert(LIFTS.into(), lift);
    }
    let facing = with_world(|w| w.table.get(w.state_at(dim, pos)?)?.1.facing);
    if let Some(facing) = facing.flatten() {
        record.insert(FACING.into(), Tag::Int(facing.index()));
    }
    unread_waits(dim, pos, record);
}

/// The structure saved in `record`, which nothing read, waits to go back at the anchor at `pos`
/// that went.
pub(super) fn unread_waits(dim: usize, pos: [i32; 3], mut record: Compound) {
    let id = new_id();
    with_world(|w| w.dims[dim].unread_anchor_removed(id, pos));
    record.insert(ID.into(), Tag::Long(id));
    RECORDS.with_borrow_mut(|m| m.insert(id, record));
}

/// Reads what `r` moved from its saved data if that is still to do. False when it is damaged:
/// nothing lands then.
pub(super) fn read_unread(lv: &ServerLevel<'_>, r: &mut RemovedAnchor) -> bool {
    if !matches!(r.structure, Structure::Unread) {
        return true;
    }
    let record = RECORDS.with_borrow(|m| m.get(&r.id).cloned());
    let Some((_, structure)) = record.and_then(|c| from_nbt(lv, &c)) else {
        crate::create_log!("[create] skipped a damaged structure at {:?}", r.pos);
        RECORDS.with_borrow_mut(|m| m.remove(&r.id));
        with_world(|w| w.dims[lv.dim].on_disk.landed(r.id, BTreeSet::new()));
        return false;
    };
    r.structure = structure;
    // A hinge's turn is saved as it was asked for.
    if let Structure::Bearing(_, w) = &mut r.structure
        && w.kind == BearingKind::Hinge
    {
        w.turn.settle(lv.game_time());
    }
    true
}

/// After a block of Create's changed in level `dim`: the structure of an anchor that went is
/// written down, for the game may write the column before it lands.
pub(crate) fn note_removed(level: &dyn LevelHost, dim: usize) {
    if with_world(|w| w.dims[dim].removed_anchors.iter().all(|r| r.id != 0)) != Some(false) {
        return;
    }
    let first = first_free();
    let removed = with_world(|w| w.dims[dim].number_removed(first)).unwrap_or_default();
    LAST.set(first.saturating_add(removed.len() as i64));
    for r in removed {
        if let Some(record) = to_nbt(&Read(level, dim), &r) {
            RECORDS.with_borrow_mut(|m| m.insert(r.id, record));
        }
    }
}

/// Whether the structure of the anchor at `pos` waits to go back, the anchor gone.
pub(super) fn anchor_gone(dim: usize, pos: [i32; 3]) -> bool {
    with_world(|w| w.dims[dim].removed_anchors.iter().any(|r| r.pos == pos)) == Some(true)
}

/// What the structure of the anchor at `pos` carries is back with it, taken while its actors
/// worked: where one of them broke the anchor, what was written down as it went lacks it.
pub(super) fn carried_again(lv: &ServerLevel<'_>, pos: [i32; 3]) {
    if !anchor_gone(lv.dim, pos) {
        return;
    }
    let removed = with_world(|w| {
        let all = w.dims[lv.dim].removed_anchors.iter();
        all.filter(|r| r.pos == pos && r.id != 0)
            .cloned()
            .collect::<Vec<_>>()
    });
    for r in removed.unwrap_or_default() {
        if let Some(record) = to_nbt(lv, &r) {
            RECORDS.with_borrow_mut(|m| m.insert(r.id, record));
        }
    }
}

fn to_nbt(names: &dyn Names, r: &RemovedAnchor) -> Option<Compound> {
    let one = |key: &str, saved| (key.into(), saved);
    let mut c = Compound::from([match &r.structure {
        Structure::Piston(m) => one(
            "pistons",
            bearings::pistons_to_nbt(names, &[(r.pos, m.clone())]),
        ),
        Structure::Bearing(_, w) => one(
            "windmills",
            bearings::windmills_to_nbt(names, &[(r.pos, w.clone())]),
        ),
        Structure::Lift(held) => one(
            LIFTS,
            Tag::Compound(lifts::lift_to_nbt(names, r.pos, held, None)),
        ),
        Structure::Unread => return None,
    }]);
    if let Structure::Bearing(Some(facing), _) = &r.structure {
        c.insert(FACING.into(), Tag::Int(facing.index()));
    }
    c.insert(ID.into(), Tag::Long(r.id));
    Some(c)
}

/// The structure saved in `c`, what it carries published under its anchor's position.
fn from_nbt(lv: &ServerLevel<'_>, c: &Compound) -> Option<([i32; 3], Structure)> {
    if let Some(Tag::Compound(lift)) = c.get(&LIFTS.into()) {
        let (pos, held, _) = lifts::read_saved(lv, lift)?;
        return Some((pos, Structure::Lift(held)));
    }
    if let Some((pos, w)) = bearings::windmills_from_nbt(lv, c).pop() {
        let facing = match c.get(&FACING.into()) {
            Some(Tag::Int(i)) => Dir::from_index(*i),
            _ => None,
        };
        return Some((pos, Structure::Bearing(facing, w)));
    }
    let (pos, m) = bearings::pistons_from_nbt(lv, c).pop()?;
    Some((pos, Structure::Piston(m)))
}

/// Column `chunk` came in with saved data `data`: what waits in it goes back at the level's next
/// turn.
pub(crate) fn chunk_load(lv: &mut ServerLevel<'_>, chunk: [i32; 2], data: &Compound) {
    let dim = lv.dim;
    if let Some(Tag::LongArray(ids)) = data.get(&LANDED.into()) {
        ids.iter().copied().for_each(known);
    }
    if let Some(Tag::LongArray(ids)) = data.get(&LANDED.into())
        && with_world(|w| w.dims[dim].on_disk.read_landed(chunk, ids.clone())) == Some(true)
    {
        mark_unsaved(dim, chunk);
    }
    let Some(Tag::List(list)) = data.get(&REMOVED.into()) else {
        return;
    };
    // Its data goes on without them; the game's own save puts them in as long as they wait.
    mark_unsaved(dim, chunk);
    for t in list {
        let Tag::Compound(c) = t else { continue };
        let Some(Tag::Long(id)) = c.get(&ID.into()) else {
            continue;
        };
        known(*id);
        if with_world(|w| w.dims[dim].on_disk.read(*id, chunk)) != Some(true) {
            continue;
        }
        let Some((pos, structure)) = from_nbt(lv, c) else {
            crate::create_log!("[create] skipped a damaged waiting structure in {chunk:?}");
            continue;
        };
        let written = match c.get(&WRITTEN.into()) {
            Some(Tag::IntArray(v)) => crate::glue::records::<3, _>(v).unwrap_or_default(),
            _ => &[],
        };
        let removed = RemovedAnchor {
            id: *id,
            pos,
            structure,
            written: written.iter().copied().collect(),
        };
        RECORDS.with_borrow_mut(|m| m.insert(*id, c.clone()));
        with_world(|w| w.dims[dim].removed_anchors.push(removed));
    }
}

fn listed(data: &mut Compound, change: impl FnOnce(&mut Vec<i64>)) {
    let mut ids = match data.remove(&LANDED.into()) {
        Some(Tag::LongArray(ids)) => ids,
        _ => Vec::new(),
    };
    change(&mut ids);
    if !ids.is_empty() {
        data.insert(LANDED.into(), Tag::LongArray(ids));
    }
}

/// The structures `ids` landed for good: a column's `data` neither has them waiting nor names
/// them. Whether it did.
pub(super) fn landed_since(data: &mut Compound, ids: &BTreeSet<i64>) -> bool {
    let before = data.clone();
    if let Some(Tag::List(mut list)) = data.remove(&REMOVED.into()) {
        list.retain(|t| match t {
            Tag::Compound(c) => {
                !matches!(c.get(&ID.into()), Some(Tag::Long(id)) if ids.contains(id))
            }
            _ => true,
        });
        let waiting = (!list.is_empty()).then_some(Tag::List(list));
        crate::glue::put_or_remove(data, REMOVED, waiting);
    }
    listed(data, |named| named.retain(|id| !ids.contains(id)));
    *data != before
}

/// What a column's `data` names as landed there.
pub(super) fn named(data: &Compound) -> &[i64] {
    match data.get(&LANDED.into()) {
        Some(Tag::LongArray(ids)) => ids,
        _ => &[],
    }
}

/// A column's `data` names the changes `ids` of trains.
pub(super) fn name_landed(data: &mut Compound, ids: impl Iterator<Item = i64>) {
    listed(data, |named| {
        named.extend(ids);
        named.sort_unstable();
        named.dedup();
    });
}

/// The structures column `chunk` came in naming as landed there stay named.
pub(super) fn chunk_data_save(dim: usize, chunk: [i32; 2], data: &mut Compound) {
    let ids = with_world(|w| w.dims[dim].on_disk.landed_in(chunk).to_vec()).unwrap_or_default();
    if !ids.is_empty() {
        data.insert(LANDED.into(), Tag::LongArray(ids));
    }
}

/// What column `chunk` of level `dim` is written with now, to change in its data; None when that
/// is nothing.
pub(crate) fn written(dim: usize, chunk: [i32; 2]) -> Option<impl FnOnce(&mut Compound)> {
    let now = with_world(|w| w.dims[dim].on_disk.write(chunk)).flatten()?;
    Some(move |data: &mut Compound| {
        let waiting: Vec<Tag> = now
            .waiting
            .iter()
            .filter_map(|id| record(dim, *id))
            .collect();
        let waiting = (!waiting.is_empty()).then_some(Tag::List(waiting));
        crate::glue::put_or_remove(data, REMOVED, waiting);
        if !now.unnamed.is_empty() {
            crate::glue::trains::railway_data::mark_unsaved();
        }
        if !now.landed.is_empty() || !now.unnamed.is_empty() {
            let mut ids = match data.get(&LANDED.into()) {
                Some(Tag::LongArray(ids)) => ids.clone(),
                _ => Vec::new(),
            };
            ids.extend(now.landed);
            ids.retain(|id| !now.unnamed.contains(id));
            ids.sort_unstable();
            ids.dedup();
            let ids = (!ids.is_empty()).then_some(Tag::LongArray(ids));
            crate::glue::put_or_remove(data, LANDED, ids);
        }
    })
}

/// Waiting structure `id` with the cells written since its anchor went.
fn record(dim: usize, id: i64) -> Option<Tag> {
    let mut c = RECORDS.with_borrow(|m| m.get(&id).cloned())?;
    let written = with_world(|w| {
        let removed = &w.dims[dim].removed_anchors;
        let r = removed.iter().find(|r| r.id == id);
        r.map(|r| r.written.iter().flatten().copied().collect::<Vec<_>>())
    });
    let written = written.flatten().filter(|v| !v.is_empty());
    crate::glue::put_or_remove(&mut c, WRITTEN, written.map(Tag::IntArray));
    Some(Tag::Compound(c))
}

/// Where the block at an offset of the structure of `r` lands.
fn place(r: &RemovedAnchor) -> Box<dyn Fn([i32; 3]) -> [i32; 3]> {
    let pos = r.pos;
    let origin = match &r.structure {
        Structure::Piston(m) => {
            let (anchor, grid) = (m.anchor, m.offset.round() as i32);
            let facing = m.facing.unwrap_or(Dir::Up);
            return Box::new(move |o| bearings::piston_world(anchor, o, facing, grid));
        }
        Structure::Bearing(facing, w)
            if matches!(w.kind, BearingKind::Mechanical | BearingKind::Hinge)
                && w.hinge.map(|h| h.facing).or(*facing).is_some() =>
        {
            // An addon hinge lands by the facing it kept.
            let facing = w.hinge.map(|h| h.facing).or(*facing).unwrap_or(Dir::Up);
            let (f, axis) = (facing.offset(), facing.axis());
            let quarter = contraption::quarter(w.turn.angle);
            return Box::new(move |o| {
                let turned = contraption::rotate(saturating_sub(o, f), quarter, axis);
                add(add(pos, f), turned)
            });
        }
        Structure::Bearing(..) | Structure::Lift(Held::Clock(_)) | Structure::Unread => pos,
        Structure::Lift(Held::Pulley(p)) => {
            p.placed_at(create_engine::pulley::grid_offset(p.offset, p.range))
        }
        Structure::Lift(Held::Elevator(e)) => e.placed_at(),
    };
    Box::new(move |o| add(origin, o))
}

/// `carried`, whose offsets land at `place`, keeps only what lands at the cells and the glue that
/// `lands` and `glues` take.
pub(crate) fn keep_only(
    carried: &mut Carried,
    place: impl Fn([i32; 3]) -> [i32; 3],
    lands: impl Fn([i32; 3]) -> bool,
    glues: impl Fn(&Glue) -> bool,
) {
    carried.rollers.retain(|(o, _)| lands(place(*o)));
    carried.controls.retain(|(o, _)| lands(place(*o)));
    let glue = &mut carried.glue;
    glue.retain(|g| glues(&Glue::span(place(g.min), place(g.max))));
}

/// Before `r` lands: the columns it lands in have their say. Where one was written with it
/// landed there already, the rest lands.
pub(super) fn landing(lv: &mut ServerLevel<'_>, r: &mut RemovedAnchor) {
    let (dim, id) = (lv.dim, r.id);
    super::log::touch_removed(dim, r.pos, id);
    RECORDS.with_borrow_mut(|m| m.remove(&id));
    if with_world(|w| w.dims[dim].on_disk.holds(id)) != Some(true) {
        with_world(|w| w.dims[dim].on_disk.landed(id, BTreeSet::new()));
        return;
    }
    let place = place(r);
    let lists = match &mut r.structure {
        Structure::Piston(m) => vec![&mut m.blocks],
        Structure::Bearing(_, w) => vec![&mut w.blocks],
        Structure::Lift(Held::Pulley(p)) => vec![&mut p.blocks],
        Structure::Lift(Held::Elevator(e)) => vec![&mut e.blocks],
        Structure::Lift(Held::Clock(c)) => std::iter::once(&mut c.hour)
            .chain(c.minute.as_mut().map(|(_, m)| m))
            .collect(),
        Structure::Unread => Vec::new(),
    };
    let cells = lists.iter().flat_map(|l| l.iter());
    let cells: Vec<_> = cells.map(|(o, s)| (place(*o), *s)).collect();
    super::load_columns(lv, &cells);
    let columns: BTreeSet<[i32; 2]> = cells.iter().map(|(p, _)| column(*p)).collect();
    let there: BTreeSet<[i32; 2]> = with_world(|w| {
        let on_disk = &w.dims[dim].on_disk;
        let named = |c: &&[i32; 2]| on_disk.landed_in(**c).contains(&id);
        columns.iter().filter(named).copied().collect()
    })
    .unwrap_or_default();
    if !there.is_empty() {
        let gone = |o: [i32; 3]| there.contains(&column(place(o)));
        for l in lists {
            l.retain(|(o, _)| !gone(*o));
        }
        actors::forget_carried(dim, r.pos, gone);
        let extras = |c: &mut Carried| {
            let glues = |g: &Glue| !there.contains(&<[i32; 2]>::from(g.column()));
            keep_only(c, &place, |p| !there.contains(&column(p)), glues);
        };
        match &mut r.structure {
            Structure::Piston(m) => extras(&mut m.carried),
            Structure::Bearing(_, w) => extras(&mut w.extras),
            Structure::Lift(_) => lifts::with_carried(dim, r.pos, extras),
            Structure::Unread => {}
        }
    }
    let again = with_world(|w| w.dims[dim].on_disk.landed(id, columns)).unwrap_or_default();
    for c in again {
        rewrite(lv, c);
    }
}
