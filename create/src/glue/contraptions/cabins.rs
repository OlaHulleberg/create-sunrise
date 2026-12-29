//! What a mechanical bearing on a moving structure holds upright ([`create_engine::cabin`]): it
//! leaves the world as a structure of its own, follows the one its bearing is on, is saved with
//! that one and lands with it. By its key it carries, collides, draws and is clicked as an anchor's
//! structure does.

use super::super::server::ServerLevel;
use super::super::world::with_world;
use super::colliders::{self, Owner};
use super::draw::{self, Anchor};
use super::{Names, actors, add, bearings, found, put_back_over, take_blocks, turned_state};
use crate::glue::{config, trains};
use crate::platform::{Compound, Tag};
use create_engine::Block;
use create_engine::actors::{Carried, SPARE_TICKS, one_turn};
use create_engine::cabin::{self, Cabin, Mount};
use create_engine::collider::Pose;
use create_engine::contraption::{self, Steadies};
use create_engine::glue::Glue;
use create_engine::kinetics::{Axis, Dir};
use create_engine::world::Dimension;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};

/// The key of a structure's cabins in what it is saved as.
const SAVED: &str = "cabins";

/// A cabin coming down in level `dim`, turned `quarter`° about up.
struct Landing {
    dim: usize,
    cabin: Cabin,
    at: [i32; 3],
    quarter: i32,
}

thread_local! {
    /// Those whose structure isn't saved with what they are now yet.
    static UNSAVED: RefCell<BTreeSet<(usize, [i32; 3])>> = const { RefCell::new(BTreeSet::new()) };
    /// Those of carts, whose structures can land in the middle of an entity's tick.
    static LANDING: RefCell<Vec<Landing>> = const { RefCell::new(Vec::new()) };
}

/// The cabins of every level go with the world.
#[cfg(test)]
pub(crate) fn forget_all() {
    forget();
    with_world(|w| w.dims.iter_mut().for_each(|d| d.cabins.clear()));
}

pub(super) fn forget() {
    UNSAVED.with_borrow_mut(BTreeSet::clear);
    LANDING.with_borrow_mut(Vec::clear);
}

/// [`ride_on`] of the anchor's structure `on`, just assembled with its offsets from `origin`.
pub(super) fn ride(lv: &mut ServerLevel<'_>, on: Owner, origin: [i32; 3], steadies: Steadies) {
    let (key, hand) = match on {
        Owner::Anchor(key, hand) => (key, hand),
        Owner::Gantry(key) => (key, 0),
        Owner::Cart(_) | Owner::Carriage(..) => return,
    };
    let blocks = colliders::anchored_blocks(lv.dim, on);
    ride_on(lv, (key, hand), origin, steadies, &blocks);
}

/// `Contraption.moveBearing`'s stabilised sub-contraptions, assembled once the blocks of the
/// structure they ride on have left the world: what each of the mechanical bearings among `blocks`
/// that `steadies` names holds upright. One that can't move stays where it is.
pub(crate) fn ride_on(
    lv: &mut ServerLevel<'_>,
    (parent, hand): ([i32; 3], u8),
    origin: [i32; 3],
    steadies: Steadies,
    blocks: &[([i32; 3], u32)],
) {
    let holding: Vec<Mount> = blocks
        .iter()
        .filter_map(|(o, state)| {
            let (block, info) = super::create_info(*state)?;
            let facing = info.facing.filter(|_| block == Block::MechanicalBearing)?;
            let holds = steadies.holds(add(origin, *o), facing);
            holds.then_some(Mount {
                parent,
                hand,
                front: add(*o, facing.offset()),
                facing,
            })
        })
        .collect();
    for mount in holding {
        assemble(lv, mount, add(origin, mount.front));
    }
}

fn assemble(lv: &mut ServerLevel<'_>, on: Mount, front: [i32; 3]) {
    let dim = lv.dim;
    let gather = |lv: &ServerLevel<'_>| {
        contraption::gather_from_loaded(
            &config::rules(),
            front,
            front,
            Steadies::Nothing,
            |_| false,
            |p| super::reach(lv, p),
            |p| found(lv, p),
        )
    };
    let cells = |(blocks, _): &contraption::Gathered| bearings::cells_of(front, blocks);
    let Ok((mut blocks, _)) = super::gather_with_windmills(lv, gather, cells) else {
        return;
    };
    if blocks.is_empty() {
        return;
    }
    let Some(air) = super::preflight_cells(lv, blocks.iter().map(|(o, _)| add(front, *o))) else {
        return;
    };
    let now = lv.game_time();
    let key = with_world(|w| cabin::fresh_key(on, now, |k| at(&w.dims[dim], k).is_some()));
    let Some(key) = key else {
        return;
    };
    let (mut carried, undo) = actors::carry(lv, key, front, &blocks, |_| false);
    carried.spare_ticks = SPARE_TICKS;
    let refused = take_blocks(lv, front, &blocks, air, &undo.failed_storage);
    super::drop_refused_for(
        lv,
        key,
        front,
        &refused,
        &undo.taken_parts,
        &mut blocks,
        &mut carried,
    );
    if blocks.is_empty() {
        actors::release_storage(lv, key, |o| add(front, o), |_| false);
        actors::return_original_glue(lv, &mut carried, undo.original_glue);
        return;
    }
    let cabin = Cabin {
        key,
        on,
        blocks,
        carried,
    };
    with_world(|w| w.dims[dim].cabins.push(cabin));
    unsaved(dim, key);
}

fn at(d: &Dimension, key: [i32; 3]) -> Option<&Cabin> {
    d.cabins.iter().find(|c| c.key == key)
}

/// The cabin keyed at `key` in level `dim`.
pub(super) fn of(dim: usize, key: [i32; 3]) -> Option<Cabin> {
    if !cabin::is_key(key) {
        return None;
    }
    with_world(|w| at(&w.dims[dim], key).cloned()).flatten()
}

/// Where the anchor stands that structure `key` is saved with, a cabin's its structure's; None on a
/// cart or a train.
pub(super) fn anchor(dim: usize, key: [i32; 3]) -> Option<[i32; 3]> {
    let on = match cabin::is_key(key) {
        true => of(dim, key)?.on.parent,
        false => key,
    };
    let rides = trains::is_cart_key(on) || trains::carriage_of(on).is_some();
    (!rides).then(|| create_engine::gantry::started(on).0)
}

fn mounts(dim: usize) -> Vec<([i32; 3], Mount)> {
    let all = with_world(|w| w.dims[dim].cabins.iter().map(|c| (c.key, c.on)).collect());
    all.unwrap_or_default()
}

/// Whether what an actor on a cabin of structure `parent` does holds that one still too
/// (`StabilizedBearingMovementBehaviour`'s `context.stall`, `isStalled`).
pub(super) fn stall(dim: usize, parent: [i32; 3]) -> bool {
    let stalled = with_world(|w| {
        let mut all = w.dims[dim].cabins.iter();
        all.any(|c| c.on.parent == parent && c.carried.stalled)
    });
    stalled == Some(true)
}

/// Whether a storage interface is connected to a cabin of structure `parent`.
pub(crate) fn at_interface(dim: usize, parent: [i32; 3]) -> bool {
    let mut on_it = mounts(dim).into_iter().filter(|c| c.1.parent == parent);
    on_it.any(|(key, _)| actors::interface_holds(dim, key))
}

/// Where the structure `on` is mounted on stands this tick, and the cart carrying that.
fn parent_pose(lv: &ServerLevel<'_>, on: Mount) -> Option<(Pose, Option<u32>)> {
    let (dim, now) = (lv.dim, lv.game_time());
    if trains::is_cart_key(on.parent) {
        let rider = trains::cart_rider(dim, on.parent)?;
        let (_, owner) = colliders::owner_of(rider.id())?;
        let Owner::Cart(cart) = owner else {
            return None;
        };
        return Some((colliders::pose_at(dim, owner, now)?, Some(cart)));
    }
    [Owner::Anchor(on.parent, on.hand), Owner::Gantry(on.parent)]
        .into_iter()
        .find_map(|owner| Some((colliders::pose_at(dim, owner, now)?, None)))
}

/// `OrientedContraptionEntity.tickContraption` of the cabins, once every structure of the level
/// stands where it does this tick: each follows its own, and its actors work where they are.
pub(super) fn tick(lv: &mut ServerLevel<'_>) {
    land_waiting(lv);
    let (dim, now) = (lv.dim, lv.game_time());
    for (key, on) in mounts(dim) {
        let Some((parent, cart)) = parent_pose(lv, on) else {
            left(lv, key, on);
            continue;
        };
        let pose = on.pose(&parent, cart.is_some());
        let taken = with_world(|w| {
            let c = w.dims[dim].cabins.iter_mut().find(|c| c.key == key)?;
            let hash = colliders::blocks_hash(&c.blocks);
            Some((hash, std::mem::take(&mut c.carried)))
        });
        let Some((hash, mut carried)) = taken.flatten() else {
            continue;
        };
        colliders::place(
            lv,
            Owner::Anchor(key, 0),
            colliders::Carrier::Own(colliders::STATIONARY),
            pose,
            hash,
            || of(dim, key).map(|c| c.blocks).unwrap_or_default(),
            super::unnum,
        );
        if !carried.actors.is_empty() {
            let was = carried.stalled;
            carried.stalled = actors::sparing(cart, || {
                actors::tick_posed_actors(lv, key, &mut carried, pose.centre, &pose.turns)
            });
            // An anchor's structure is saved as it moves; a cart's rider is told.
            if carried.stalled != was || cart.is_some() && now % 10 == 0 {
                unsaved(dim, key);
            }
        }
        if !super::stand_in::knows(dim, key) {
            show(lv, key, on);
        }
        super::actor_draw::show_actors(lv, key, &carried);
        put(dim, key, carried);
    }
}

fn put(dim: usize, key: [i32; 3], carried: Carried) {
    with_world(|w| {
        let mut all = w.dims[dim].cabins.iter_mut();
        if let Some(c) = all.find(|c| c.key == key) {
            c.carried = carried;
        }
    });
}

/// What the cabin at `key` carries, for a click on its controls, and where each of its blocks is.
pub(super) fn take_carried(dim: usize, key: [i32; 3]) -> Option<(Carried, actors::Place)> {
    let c = of(dim, key)?;
    let pose = colliders::pose(dim, Owner::Anchor(key, 0))?;
    let place = move |o: [i32; 3]| {
        let centre = pose.to_world(o.map(|v| f64::from(v) + 0.5));
        centre.map(|v| v.floor() as i32)
    };
    Some((c.carried, Box::new(place)))
}

pub(super) fn put_carried(dim: usize, key: [i32; 3], carried: Carried) {
    put(dim, key, carried);
    unsaved(dim, key);
}

/// The structure the cabin `key` is on stands nowhere this tick. While its column or its cart is
/// gone it is saved with it, and comes back with it; where it is no more, the cabin comes down where
/// it is (`OrientedContraptionEntity.stopRiding`).
fn left(lv: &mut ServerLevel<'_>, key: [i32; 3], on: Mount) {
    let dim = lv.dim;
    let lost = if trains::is_cart_key(on.parent) {
        if trains::cart_rider(dim, on.parent).is_some() {
            return;
        }
        trains::lost_its_structure(lv, on.parent)
    } else {
        let there = with_world(|w| {
            let removed = &w.dims[dim].removed_anchors;
            removed.iter().any(|r| r.pos == on.parent)
        });
        if there == Some(true) || actors::structure_blocks(dim, on.parent).is_some() {
            return;
        }
        lv.is_loaded(create_engine::gantry::started(on.parent).0)
    };
    let Some(cabin) = take(dim, |c| c.key == key).pop() else {
        return;
    };
    // One that never stood anywhere comes down where its bearing was assembled.
    let pose = colliders::pose(dim, Owner::Anchor(key, 0)).or_else(|| {
        let start = create_engine::gantry::started(on.parent).0;
        let front = add(start, on.front).map(|v| f64::from(v) + 0.5);
        (!trains::is_cart_key(on.parent)).then_some(Pose {
            centre: front,
            turns: one_turn(Axis::Y, 0.0),
        })
    });
    match pose {
        Some(pose) if lost => come_down(lv, cabin, pose),
        _ => gone(dim, key),
    }
}

/// `cabin` comes down where it stands, at `pose`.
fn come_down(lv: &mut ServerLevel<'_>, cabin: Cabin, pose: Pose) {
    let yaw: f64 = pose.turns.iter().map(|(_, degrees)| degrees).sum();
    let quarter = contraption::quarter(yaw as f32);
    put_down(lv, cabin, pose.centre.map(|v| v.floor() as i32), quarter);
}

/// The cart of structure `parent` was picked up: its item holds none of the cabins on it, which
/// come down where they are, the structure standing at `pose`.
pub(crate) fn picked_up(lv: &mut ServerLevel<'_>, parent: [i32; 3], pose: Pose) {
    for cabin in take(lv.dim, |c| c.on.parent == parent) {
        let at = cabin.on.pose(&pose, true);
        come_down(lv, cabin, at);
    }
}

fn take(dim: usize, which: impl Fn(&Cabin) -> bool) -> Vec<Cabin> {
    let taken = with_world(|w| {
        let all = &mut w.dims[dim].cabins;
        all.extract_if(.., |c| which(c)).collect()
    });
    taken.unwrap_or_default()
}

/// The blocks of the structure `parent` are back in the world, each offset at `place`: its cabins
/// follow (`ControlledContraptionEntity.disassemble` ejecting its passengers).
pub(super) fn land(
    lv: &mut ServerLevel<'_>,
    parent: [i32; 3],
    place: impl Fn([i32; 3]) -> [i32; 3],
) {
    for cabin in take(lv.dim, |c| c.on.parent == parent) {
        let at = place(cabin.on.front);
        put_down(lv, cabin, at, 0);
    }
}

/// [`land`] of a cart's, turned `quarter`° about up, at the end of this level tick.
pub(crate) fn land_later(
    dim: usize,
    parent: [i32; 3],
    quarter: i32,
    place: impl Fn([i32; 3]) -> [i32; 3],
) {
    let landing = take(dim, |c| c.on.parent == parent)
        .into_iter()
        .map(|cabin| {
            let turns = cabin.on.facing.axis() != Axis::Y;
            Landing {
                dim,
                at: place(cabin.on.front),
                quarter: if turns { quarter } else { 0 },
                cabin,
            }
        });
    LANDING.with_borrow_mut(|l| l.extend(landing));
}

/// Those waiting to land in `lv` do.
pub(crate) fn land_waiting(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mine: Vec<Landing> =
        LANDING.with_borrow_mut(|l| l.extract_if(.., |l| l.dim == dim).collect());
    for l in mine {
        put_down(lv, l.cabin, l.at, l.quarter);
    }
}

/// `AbstractContraptionEntity.disassemble` of a cabin whose first block goes to `at`, turned
/// `quarter`° about up.
fn put_down(lv: &mut ServerLevel<'_>, mut c: Cabin, at: [i32; 3], quarter: i32) {
    let (dim, key) = (lv.dim, c.key);
    super::contraption_sound(lv, at, false);
    // Its actors that read or change blocks of it do so where they were.
    actors::stop_with(lv, key, &mut c.blocks, &mut c.carried);
    let place = move |o: [i32; 3]| add(at, contraption::rotate(o, quarter, Axis::Y));
    let turned: Vec<([i32; 3], u32)> = c
        .blocks
        .iter()
        .map(|(o, state)| (place(*o), turned_state(&*lv.host, *state, quarter, Axis::Y)))
        .collect();
    let planned: HashSet<[i32; 3]> = turned.iter().map(|(p, _)| *p).collect();
    actors::expect_back(lv, key, place, |p| planned.contains(&p));
    let landed = put_back_over(lv, &turned, &HashSet::new());
    let placed = Pose {
        centre: at.map(|v| f64::from(v) + 0.5),
        turns: one_turn(Axis::Y, f64::from(quarter)),
    };
    colliders::lift_riders(lv, Owner::Anchor(key, 0), placed);
    actors::release_storage(lv, key, place, |p| landed.contains(&p));
    actors::release_extras(lv, &mut c.carried, place, |p| landed.contains(&p));
    gone(dim, key);
    // The game's file for entities has the cart without it: the columns are to have it by then.
    if trains::is_cart_key(c.on.parent) {
        super::log::cart_change(lv);
    }
}

/// Nothing is kept of cabin `key` any more.
fn gone(dim: usize, key: [i32; 3]) {
    actors::retain_storage(dim, |k| k != key);
    draw::cabin_gone(dim, key);
    UNSAVED.with_borrow_mut(|u| u.remove(&(dim, key)));
}

/// Of the cabins of structure `parent`, which lands at `place`, the blocks landed already where
/// `there` says so go, and what they held.
pub(super) fn landed_before(
    dim: usize,
    parent: [i32; 3],
    place: impl Fn([i32; 3]) -> [i32; 3],
    there: impl Fn([i32; 3]) -> bool,
) {
    for mut c in take(dim, |c| c.on.parent == parent) {
        let at = place(c.on.front);
        let gone = |o: [i32; 3]| there(add(at, o));
        c.blocks.retain(|(o, _)| !gone(*o));
        actors::forget_carried(dim, c.key, gone);
        let to = |o| add(at, o);
        let glues = |g: &Glue| {
            let (x, z) = g.column();
            !there([x << 4, g.min[1], z << 4])
        };
        super::kept::keep_only(&mut c.carried, to, |p| !there(p), glues);
        with_world(|w| w.dims[dim].cabins.push(c));
    }
}

/// The cells the cabins of structure `parent`, which lands at `place`, land at.
pub(super) fn cells(
    dim: usize,
    parent: [i32; 3],
    place: impl Fn([i32; 3]) -> [i32; 3],
) -> Vec<([i32; 3], u32)> {
    let all = with_world(|w| {
        let mine = w.dims[dim].cabins.iter().filter(|c| c.on.parent == parent);
        mine.flat_map(|c| {
            let at = place(c.on.front);
            c.blocks.iter().map(move |(o, s)| (add(at, *o), *s))
        })
        .collect()
    });
    all.unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// Saving

/// The structure the cabin `key` is on is saved again with it.
pub(crate) fn unsaved(dim: usize, key: [i32; 3]) {
    UNSAVED.with_borrow_mut(|u| u.insert((dim, key)));
}

/// Before the columns of `lv` are written: those with a structure whose cabins changed are too, and
/// carts keep theirs.
pub(crate) fn publish(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mine: BTreeSet<(usize, [i32; 3])> =
        UNSAVED.with_borrow_mut(|u| u.extract_if(.., |c| c.0 == dim).collect());
    if mine.is_empty() {
        return;
    }
    let parents: BTreeSet<[i32; 3]> = mounts(dim)
        .into_iter()
        .filter(|(key, _)| mine.contains(&(dim, *key)))
        .map(|(_, on)| on.parent)
        .collect();
    for parent in parents {
        if trains::is_cart_key(parent) {
            trains::keep_cabins(lv, parent);
        } else {
            let (start, _) = create_engine::gantry::started(parent);
            crate::glue::persist::mark_pos_unsaved(dim, start);
        }
    }
}

/// The cabins of structure `parent` as its save keeps them.
pub(crate) fn to_nbt(lv: &dyn Names, parent: [i32; 3]) -> Option<Tag> {
    let mine: Vec<Cabin> = with_world(|w| {
        let all = w.dims[lv.dim()].cabins.iter();
        all.filter(|c| c.on.parent == parent).cloned().collect()
    })?;
    let rows = mine.iter().map(|c| {
        let mut row = Compound::from([
            ("key".into(), Tag::IntArray(c.key.to_vec())),
            ("hand".into(), Tag::Int(i32::from(c.on.hand))),
            ("front".into(), Tag::IntArray(c.on.front.to_vec())),
            ("facing".into(), Tag::Int(c.on.facing.index())),
        ]);
        bearings::structure_to_nbt(lv, &mut row, &c.blocks);
        actors::extras_to_nbt(&mut row, &c.carried);
        if let Some(storage) = actors::storage_to_nbt(lv, c.key) {
            row.insert("storage".into(), storage);
        }
        if c.carried.stalled {
            row.insert("Stalled".into(), Tag::Byte(1));
        }
        Tag::Compound(row)
    });
    (!mine.is_empty()).then(|| Tag::List(rows.collect()))
}

/// [`to_nbt`] into the saved compound `c` of the structure.
pub(super) fn save(lv: &dyn Names, parent: [i32; 3], c: &mut Compound) {
    if let Some(cabins) = to_nbt(lv, parent) {
        c.insert(SAVED.into(), cabins);
    }
}

/// What [`save`] wrote into `c` rides on `parent` again.
pub(super) fn load(lv: &ServerLevel<'_>, parent: [i32; 3], c: &Compound) {
    from_nbt(lv, parent, c.get(&SAVED.into()));
}

/// What [`to_nbt`] wrote rides on `parent` again, unless its cabins do already.
pub(crate) fn from_nbt(lv: &ServerLevel<'_>, parent: [i32; 3], tag: Option<&Tag>) {
    let Some(Tag::List(rows)) = tag else {
        return;
    };
    let dim = lv.dim;
    let rides = with_world(|w| w.dims[dim].cabins.iter().any(|c| c.on.parent == parent));
    if rides != Some(false) {
        return;
    }
    for row in rows {
        let Tag::Compound(row) = row else { continue };
        let Some((key, on, blocks)) = read_row(lv, parent, row) else {
            crate::create_log!("[create] skipped a damaged saved cabin of {parent:?}");
            continue;
        };
        let now = lv.game_time();
        let key = with_world(|w| match at(&w.dims[dim], key) {
            None => key,
            Some(_) => cabin::fresh_key(on, now, |k| at(&w.dims[dim], k).is_some()),
        });
        let Some(key) = key else { return };
        actors::storage_from_nbt(lv, key, row.get(&"storage".into()));
        let mut carried = actors::with_extras(
            actors::bearing_actors(&*lv.host, &blocks),
            &actors::extras_from_nbt(&*lv.host, row),
        );
        carried.spare_ticks = SPARE_TICKS;
        carried.stalled = matches!(row.get(&"Stalled".into()), Some(Tag::Byte(1)));
        let cabin = Cabin {
            key,
            on,
            blocks,
            carried,
        };
        with_world(|w| w.dims[dim].cabins.push(cabin));
    }
}

type Row = ([i32; 3], Mount, Vec<([i32; 3], u32)>);

fn read_row(lv: &ServerLevel<'_>, parent: [i32; 3], row: &Compound) -> Option<Row> {
    let at = |name: &str| match row.get(&name.into()) {
        Some(Tag::IntArray(v)) => <[i32; 3]>::try_from(v.as_slice()).ok(),
        _ => None,
    };
    let int = |name: &str| match row.get(&name.into()) {
        Some(Tag::Int(v)) => usize::try_from(*v).ok(),
        _ => None,
    };
    let key = at("key").filter(|k| cabin::is_key(*k))?;
    let on = Mount {
        parent,
        hand: int("hand")?.min(1) as u8,
        front: at("front").filter(|o| create_engine::sane::offset(*o))?,
        facing: *Dir::ALL.get(int("facing")?)?,
    };
    Some((key, on, bearings::structure_from_nbt(lv, row)?))
}

// ---------------------------------------------------------------------------------------------
// Clients

/// The cabins' stand-ins tell of them to who sees one: no block does.
pub(super) fn tell(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    for (key, on) in mounts(dim) {
        if let Some(entity) = colliders::carrier(dim, Owner::Anchor(key, 0)) {
            super::stand_in::sync(lv, Anchor::from(key), entity, |lv| show(lv, key, on));
        }
    }
}

fn show(lv: &mut ServerLevel<'_>, key: [i32; 3], on: Mount) {
    let rider = trains::is_cart_key(on.parent)
        .then(|| trains::cart_rider(lv.dim, on.parent))
        .flatten();
    if let Some(c) = of(lv.dim, key) {
        draw::show_cabin(lv, &c, rider.map(|r| r.id()));
    }
}
