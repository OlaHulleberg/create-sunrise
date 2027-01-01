//! Packagers, ports and chain conveyors taken by moving structures and put back
//! (`Contraption.removeBlocksFromWorld`, `addBlocksToWorld`): their block entities leave without
//! `destroy`, so nothing drops, and land with what they saved. A port's target and station are
//! offsets in Create that nothing turns (`PackagePortBlockEntity` is no
//! `TransformableBlockEntity`); a conveyor's chains turn with it
//! (`ChainConveyorBlockEntity.transform`).

use super::*;
use crate::glue::entity_data;
use create_engine::contraption::Transform;
use std::collections::HashSet;

/// Where the block stood when it was taken.
const FROM: &str = "PackagesFrom";

thread_local! {
    /// The conveyors the structure being taken holds, by level.
    static RIDING: RefCell<HashSet<(usize, [i32; 3])>> = RefCell::new(HashSet::new());
    /// Conveyors loaded or put back whose chains are still to be checked (`checkInvalid`).
    static UNCHECKED: RefCell<Vec<(usize, [i32; 3])>> = const { RefCell::new(Vec::new()) };
    /// Blocks put back and when: the notices of what stood there before, and of their own
    /// placing, may still be to come.
    static LANDED: RefCell<Vec<(usize, [i32; 3], i64)>> = const { RefCell::new(Vec::new()) };
    /// Blocks placed and gone again before their data was read ([`settle_placed`]).
    static GONE_UNREAD: RefCell<Vec<Change>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn reset() {
    RIDING.with_borrow_mut(HashSet::clear);
    UNCHECKED.with_borrow_mut(Vec::clear);
    LANDED.with_borrow_mut(Vec::clear);
    GONE_UNREAD.with_borrow_mut(Vec::clear);
}

pub(super) fn begin(dim: usize, positions: &HashSet<[i32; 3]>) {
    RIDING.with_borrow_mut(|r| {
        r.clear();
        if present() {
            with(dim, |pk| {
                let all = pk.chains.conveyors.keys();
                r.extend(all.filter(|p| positions.contains(*p)).map(|p| (dim, *p)));
            });
        }
    });
}

/// Whether a block of level `dim` is gone that [`settle`] is yet to take.
pub(super) fn any_gone(dim: usize) -> bool {
    let any = |c: &Vec<Change>| c.iter().any(|x| x.0 == dim && x.2.is_some());
    GONE_UNREAD.with_borrow(any) || CHANGES.with_borrow(any)
}

/// The blocks placed and removed since, those at `at` or all the level's.
pub(super) fn settle(lv: &mut ServerLevel<'_>, at: Option<[i32; 3]>) {
    let dim = lv.dim;
    let mut changes: Vec<Change> = Vec::new();
    for list in [&GONE_UNREAD, &CHANGES] {
        list.with_borrow_mut(|c| {
            changes.extend(c.extract_if(.., |x| x.0 == dim && at.is_none_or(|p| p == x.1)));
        });
    }
    replay(lv, &changes);
    if at.is_none() {
        CHAINS_KEPT.with_borrow_mut(|k| k.retain(|x| x.0 != dim));
        let now = lv.game_time();
        LANDED.with_borrow_mut(|l| l.retain(|x| x.0 != dim || x.2 >= now));
    }
}

/// The level's blocks placed and removed since, before the data of one of them is read. One gone
/// with none placed after it goes later ([`settle`]), with what its data gives it.
pub(super) fn settle_placed(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let changes: Vec<Change> =
        CHANGES.with_borrow_mut(|c| c.extract_if(.., |x| x.0 == dim).collect());
    let placed: HashMap<[i32; 3], usize> = (changes.iter().enumerate())
        .filter(|(_, x)| x.3.is_some())
        .map(|(i, x)| (x.1, i))
        .collect();
    let waits = |i: usize, x: &Change| placed.get(&x.1).is_none_or(|p| i > *p);
    let (later, now): (Vec<_>, Vec<_>) =
        (changes.into_iter().enumerate()).partition(|(i, x)| waits(*i, x));
    GONE_UNREAD.with_borrow_mut(|g| g.extend(later.into_iter().map(|(_, x)| x)));
    let now: Vec<Change> = now.into_iter().map(|(_, x)| x).collect();
    replay(lv, &now);
}

/// `changes` in turn. What stood where a block was put back went as it landed, so its notice takes
/// nothing from the landed block.
fn replay(lv: &mut ServerLevel<'_>, changes: &[Change]) {
    let dim = lv.dim;
    // Conveyors replaced together were all emptied before any lets go of another.
    for (_, pos, ..) in changes.iter().filter(|c| c.4 == super::Spill::Nothing) {
        with(dim, |pk| pk.chains.clear_packages(*pos));
    }
    for (i, &(_, pos, was, is, spill)) in changes.iter().enumerate() {
        let landing = LANDED.with_borrow(|l| l.iter().any(|x| (x.0, x.1) == (dim, pos)))
            && changes[i..].iter().any(|c| c.1 == pos && c.3.is_some());
        if landing && is.is_some() {
            LANDED.with_borrow_mut(|l| l.retain(|x| (x.0, x.1) != (dim, pos)));
        }
        block_moved(lv, dim, pos, was.filter(|_| !landing), is, spill);
    }
}

pub(super) fn take(lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, out: &mut Compound) {
    if !ours(block) || !present() {
        return;
    }
    let dim = lv.dim;
    settle(lv, Some(pos));
    if is_port(block) {
        automation::port_contents_changed(lv, pos);
    }
    let Some(own) = own_data(lv, &|p| *p == pos) else {
        return;
    };
    let mut fields = entity_data::Entities::new();
    entity_data::split(&own, "Pos", &SAVED, &mut fields);
    out.extend(fields.remove(&pos).unwrap_or_default());
    out.insert(FROM.into(), Tag::IntArray(pos.to_vec()));
    if is_port(block) {
        station_ports::detach(dim, pos);
        with(dim, |pk| pk.remove_port(pos));
        automation::port_taken(lv, pos);
    } else if is_packager(block) {
        with(dim, |pk| pk.remove_packager(pos));
    } else {
        take_conveyor(lv, pos);
    }
    frog_draw::forget(dim, pos);
    box_draw::forget(dim, pos);
}

/// [`take`] of a block with the saved fields `own`, whose places are from where it stood.
pub(super) fn carry_saved(block: Block, own: &Compound, out: &mut Compound) {
    if !ours(block) {
        return;
    }
    let mut at = Tag::IntArray(vec![0; 3]);
    for (_, key) in SAVED {
        let Some(mut saved) = own.get(&(*key).into()).cloned() else {
            continue;
        };
        if let Tag::List(l) = &mut saved
            && let Some(Tag::Compound(port)) = l.first_mut()
        {
            at = port.remove(&PLACE.into()).unwrap_or(at);
        }
        out.insert((*key).into(), saved);
    }
    out.insert(FROM.into(), at);
}

/// Where the block these `data` were taken from stood.
pub(super) fn taken_from(data: &Compound) -> Option<[i32; 3]> {
    match data.get(&FROM.into()) {
        Some(Tag::IntArray(v)) => v.as_slice().try_into().ok(),
        _ => None,
    }
}

/// `ChainConveyorBlockEntity.notifyConnectedToValidate`: the conveyors staying behind let go of
/// the one taken. One taken alone, only to be looked at, keeps them.
fn take_conveyor(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let mut ev = Vec::new();
    let left = RIDING.with_borrow(|r| {
        let rides = |p| !r.contains(&(dim, pos)) || r.contains(&(dim, p));
        with(dim, |pk| pk.chains.leave(pos, rides, &mut ev))
    });
    with_world(|w| w.dims[dim].kinetics.set_far(pos, Vec::new()));
    for j in left {
        let_go(dim, j);
    }
    GONE.with_borrow_mut(|g| g.push((dim, pos)));
    CHAINS_SENT.with_borrow_mut(|s| s.remove(&(dim, pos)));
    fall_all(lv, ev);
}

fn let_go(dim: usize, pos: [i32; 3]) {
    sync_far(dim, pos);
    with(dim, |pk| {
        pk.conveyor_changed(pos);
        pk.touch(pos);
    });
}

fn fall_all(lv: &mut ServerLevel<'_>, events: Vec<chain::Event<ItemStack>>) {
    for e in events {
        if let chain::Event::Drop(at, p) = e {
            fall(lv, at, p.stack);
        }
    }
}

/// What stood at `pos` was broken for a block that lands there, though the notice of it may still
/// be to come: its packages and chains drop.
pub(super) fn broken(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    settle(lv, Some(pos));
    let stood = with(dim, |pk| {
        [
            (pk.packagers.contains_key(&pos), Block::Packager),
            (pk.ports.contains_key(&pos), Block::PackageFrogport),
            (pk.chains.conveyors.contains_key(&pos), Block::ChainConveyor),
        ]
    });
    for (_, was) in stood.into_iter().filter(|(here, _)| *here) {
        block_moved(lv, dim, pos, Some(was), None, Spill::All);
    }
}

/// The block is back at `pos` as it was taken. What stood there was broken for it, though that
/// notice may still be to come.
pub(super) fn land(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    block: Block,
    data: &Compound,
    turn: Transform,
) {
    if !ours(block) || !data.contains_key(&FROM.into()) {
        return;
    }
    let dim = lv.dim;
    broken(lv, pos);
    frog_draw::forget(dim, pos);
    box_draw::forget(dim, pos);
    CHAINS_SENT.with_borrow_mut(|s| s.remove(&(dim, pos)));
    let mut own = entity_data::join(data, pos, "Pos", &SAVED);
    let from = ints(data.get(&FROM.into()));
    if let Ok(from) = <[i32; 3]>::try_from(from.as_slice()) {
        moved(&mut own, from, pos, turn);
    }
    chunk_load(lv, &own);
    let now = lv.game_time();
    LANDED.with_borrow_mut(|l| l.push((dim, pos, now)));
}

/// Where a port's block entity was saved: `PackagePortTarget.relativePos` goes from there.
const PLACE: &str = "At";

/// Notes in each port of `own` where it is, for [`from_places`].
pub(super) fn note_places(own: &mut Compound) {
    each(own, "ports", |c| {
        if let Some(pos) = c.get(&"Pos".into()).cloned() {
            c.insert(PLACE.into(), pos);
        }
    });
}

/// The ports of `own`, read at `pos`, aim as far from there as they did where they were saved.
pub(super) fn from_places(own: &mut Compound, pos: [i32; 3]) {
    each(own, "ports", |c| {
        let at = ints(c.remove(&PLACE.into()).as_ref());
        if let Ok(at) = <[i32; 3]>::try_from(at.as_slice()) {
            shift_port(c, at, pos);
        }
    });
}

fn shift_port(c: &mut Compound, from: [i32; 3], to: [i32; 3]) {
    for key in ["Target", "Station"] {
        if let Some(Tag::IntArray(v)) = c.get_mut(&key.into()) {
            for (v, (a, b)) in v.iter_mut().zip(from.into_iter().zip(to)) {
                *v = v.wrapping_sub(a).wrapping_add(b);
            }
        }
    }
}

/// What points somewhere in `own`, read at `from` and back at `to`.
fn moved(own: &mut Compound, from: [i32; 3], to: [i32; 3], turn: Transform) {
    let turned = |v: &mut [i32]| {
        for k in v.as_chunks_mut::<3>().0 {
            *k = turn.checked_vec(*k).unwrap_or(*k);
        }
    };
    each(own, "ports", |c| shift_port(c, from, to));
    each(own, "conveyors", |c| {
        if let Some(Tag::IntArray(v)) = c.get_mut(&"Connections".into()) {
            turned(v);
        }
        each(c, "TravellingPackages", |c| {
            if let Some(Tag::IntArray(v)) = c.get_mut(&"Target".into()) {
                turned(v);
            }
        });
    });
}

pub(super) fn each(data: &mut Compound, key: &str, mut f: impl FnMut(&mut Compound)) {
    if let Some(Tag::List(l)) = data.get_mut(&key.into()) {
        for t in l {
            if let Tag::Compound(c) = t {
                f(c);
            }
        }
    }
}

pub(super) fn unchecked(dim: usize, pos: [i32; 3]) {
    UNCHECKED.with_borrow_mut(|u| u.push((dim, pos)));
}

/// `ChainConveyorBlockEntity.removeInvalidConnections` of the conveyors loaded or put back: a
/// chain whose other end is loaded without one back goes, and what hung on it drops. A conveyor
/// there whose own data is not read yet may still have it.
pub(super) fn check_chains(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let landed: Vec<[i32; 3]> =
        UNCHECKED.with_borrow_mut(|u| u.extract_if(.., |x| x.0 == dim).map(|x| x.1).collect());
    for pos in landed {
        let mut ev = Vec::new();
        let gone = |p| lv.is_loaded(p) && block_of(lv.block(p)) != Some(Block::ChainConveyor);
        let cut = with(dim, |pk| pk.chains.check(pos, gone, &mut ev));
        if cut {
            let_go(dim, pos);
            fall_all(lv, ev);
        }
    }
}

/// Every package in `data` of a block that could not be put back.
pub(super) fn packages(host: &dyn crate::platform::Host, data: &Compound) -> Vec<ItemStack> {
    let mut out = Vec::new();
    if data.contains_key(&FROM.into()) {
        for (_, key) in SAVED {
            collect(host, data.get(&key.into()), &mut out);
        }
    }
    out
}

fn collect(host: &dyn crate::platform::Host, tag: Option<&Tag>, out: &mut Vec<ItemStack>) {
    match tag {
        Some(Tag::List(l)) => l.iter().for_each(|t| collect(host, Some(t), out)),
        Some(Tag::Compound(c)) => match parcel_from(host, tag) {
            Some(p) => {
                let n = ints(c.get(&"Count".into())).first().copied().unwrap_or(1);
                out.extend((0..n.max(1)).map(|_| p.stack.clone()));
            }
            None => c.iter().for_each(|(_, t)| collect(host, Some(t), out)),
        },
        _ => {}
    }
}
