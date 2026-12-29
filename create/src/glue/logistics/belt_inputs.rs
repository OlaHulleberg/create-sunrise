//! Other mods' blocks that take items straight from belts, funnels and machines
//! (`DirectBeltInputBehaviour`, `create::api::belt_input`).

use super::{belt, funnel, items};
use crate::api::belt_input::{BeltInput, BeltInputBlock, Funnels, Transported};
use crate::glue::addon_calls::Role;
use crate::glue::journal::StoreJournal;
use crate::glue::processing::basin::with_api_level;
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use crate::platform::{Direction, ItemStack, LevelRef, ServerHost};
use create_engine::journal::Store;
use create_engine::kinetics::Dir;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

static REGISTRY: RwLock<Vec<(String, BeltInput)>> = RwLock::new(Vec::new());
/// Whether anything is registered: without, belts look at no block state for it.
static ANY: AtomicBool = AtomicBool::new(false);

pub(crate) fn register(block: &str, input: BeltInput) {
    let mut list = REGISTRY.write().unwrap_or_else(|e| e.into_inner());
    list.retain(|(id, _)| id != block);
    list.push((block.to_owned(), input));
    ANY.store(true, Ordering::Release);
    Role::BeltInput.registered(block);
}

pub(crate) fn is_registered_id(block: &str) -> bool {
    let list = REGISTRY.read().unwrap_or_else(|e| e.into_inner());
    list.iter().any(|(id, _)| id == block)
}

/// A registered block in the world.
pub(super) struct Found {
    id: String,
    block: BeltInputBlock,
    input: BeltInput,
}

/// The registered block at `pos`; None when there is none, or it was dropped for a panic.
pub(super) fn at(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Found> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    let state = lv.block_state(pos)?;
    let id = state.block().id(&*lv.host)?;
    let input = {
        let list = REGISTRY.read().unwrap_or_else(|e| e.into_inner());
        list.iter().find(|(known, _)| known == id)?.1
    };
    if Role::BeltInput.dropped(id) {
        return None;
    }
    Some(Found {
        id: id.to_owned(),
        block: BeltInputBlock {
            level: lv.level,
            pos,
            state,
        },
        input,
    })
}

impl Found {
    /// `canInsertFromSide`: no after a panic, which leaves the block taking nothing.
    pub(super) fn can_insert(&self, lv: &ServerLevel<'_>, side: Dir) -> bool {
        self.input.can_insert.is_none_or(|f| {
            Role::BeltInput
                .call(&*self.id, "only_insert_when", || {
                    f(&*lv.host, &self.block, items::face(side))
                })
                .unwrap_or(false)
        })
    }

    /// `isOccupied`.
    pub(super) fn occupied(&self, lv: &ServerLevel<'_>, side: Dir) -> bool {
        self.input.occupied.is_some_and(|f| {
            Role::BeltInput
                .call(&*self.id, "considered_occupied_when", || {
                    f(&*lv.host, &self.block, items::face(side))
                })
                .unwrap_or(true)
        })
    }

    /// `canSupportBeltFunnels`.
    pub(super) fn carries_funnels(&self, lv: &ServerLevel<'_>) -> bool {
        match self.input.funnels {
            Funnels::No => false,
            Funnels::Always => true,
            Funnels::When(f) => Role::BeltInput
                .call(&*self.id, "allowing_belt_funnels_when", || {
                    f(&*lv.host, &self.block)
                })
                .unwrap_or(false),
        }
    }

    /// `handleInsertion`: what is left of `item`, moving toward `side`.
    pub(super) fn insert(
        &self,
        lv: &mut ServerLevel<'_>,
        side: Dir,
        item: &create_engine::belt::Item,
        simulate: bool,
    ) -> u8 {
        let Some(stack) = belt::belt_stack(lv, item) else {
            return item.count;
        };
        let toward = items::face(side);
        let left = match self.input.insert {
            Some(f) => {
                let transported = Transported {
                    stack: &stack,
                    angle: item.angle,
                    side_offset: item.side_offset,
                };
                let call = |host: &mut dyn ServerHost| {
                    f(host, &self.block, &transported, toward, simulate)
                };
                if simulate {
                    let host = &mut *lv.host;
                    Role::BeltInput.call(&*self.id, "with_insertion", || call(host))
                } else {
                    Role::BeltInput.commit(&mut *lv.host, &*self.id, "with_insertion", call)
                }
            }
            // `defaultInsertionCallback`: the handler of the side the items move toward, not of
            // the one they come in at. Java's sidedness, kept.
            None if simulate => items::insert_room(lv, self.block.pos, toward, &stack)
                .map(|room| stack.count().saturating_sub(room)),
            None => {
                Some(items::insert_item(lv, self.block.pos, toward, stack).map_or(0, |s| s.count()))
            }
        };
        left.map_or(item.count, |left| left.min(u32::from(item.count)) as u8)
    }
}

pub(super) fn dir(side: Direction) -> Dir {
    Dir::ALL
        .into_iter()
        .find(|d| items::face(*d) == side)
        .unwrap_or(Dir::Down)
}

/// `create::api::belt_input::accepts`.
pub(crate) fn api_accepts(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    side: Direction,
) -> Option<bool> {
    if !level.is_loaded(&*host, pos) {
        return None;
    }
    with_api_level(host, level, |lv| {
        belt::direct_input_at(lv, pos).then(|| belt::direct_input_accepts(lv, pos, dir(side)))
    })
}

/// `create::api::belt_input::insert`.
pub(crate) fn api_insert(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    side: Direction,
    stack: &ItemStack,
    simulate: bool,
) -> Option<u32> {
    if !level.is_loaded(&*host, pos) {
        return None;
    }
    with_api_level(host, level, |lv| {
        if !belt::direct_input_at(lv, pos) {
            return None;
        }
        // What carries items holds at most a byte of them; the rest stays with the caller.
        let count = stack.count().min(u32::from(u8::MAX)) as u8;
        if count == 0 {
            return Some(0);
        }
        let (id, progress) = belt::belt_name(&*lv.host, stack);
        let angle = items::random_angle(lv, pos);
        let upright = items::upright(&*lv.host, &id);
        let mut item = create_engine::belt::Item::new(&id, count, angle, upright);
        item.progress = progress;
        let left = if simulate {
            belt::handle_insertion(lv, pos, dir(side), &item, false, true)
        } else {
            insert_within(lv, pos, dir(side), &item)
        };
        Some(stack.count() - u32::from(count - left.unwrap_or(count).min(count)))
    })
}

/// `handleInsertion` so that a transaction open around it (the caller's own, or the one an insertion
/// callback runs in) puts back what the engine holds there when it aborts.
fn insert_within(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    side: Dir,
    item: &create_engine::belt::Item,
) -> Option<u8> {
    let (level, dim, dimension) = (lv.level, lv.dim, lv.dimension);
    let above = [pos[0], pos[1] + 1, pos[2]];
    let distributes = super::tunnel::has_distribution(lv, above);
    let store = with_world(|w| {
        let d = &w.dims[dim];
        Some(if let Some(c) = d.belt_of.get(&pos) {
            // A distributing tunnel takes what its belt is handed.
            if distributes {
                (Store::Tunnel, above)
            } else {
                (Store::Belt, *c)
            }
        } else if d.drains.contains_key(&pos) {
            (Store::Drain, pos)
        } else if d.depots.contains_key(&pos) {
            (Store::Depot, pos)
        } else if d.crushers.contains_key(&pos) {
            (Store::Crusher, pos)
        } else if w.block_at(dim, pos) == Some(create_engine::Block::MechanicalSaw) {
            (Store::Saw, pos)
        } else {
            return None;
        })
    })
    .flatten();
    let Some((store, at)) = store else {
        return belt::handle_insertion(lv, pos, side, item, false, false);
    };
    StoreJournal::within(&mut *lv.host, dim, store, at, |host| {
        let lv = &mut ServerLevel {
            host,
            level,
            dim,
            dimension,
        };
        belt::handle_insertion(lv, pos, side, item, false, false)
    })
    .flatten()
}

/// `create::api::belt_input::export_to_belt_funnel`.
pub(crate) fn api_export(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    side: Option<Direction>,
    stack: &ItemStack,
    simulate: bool,
) -> Option<u32> {
    let above = [pos[0], pos[1] + 1, pos[2]];
    if !level.is_loaded(&*host, above) {
        return None;
    }
    with_api_level(host, level, |lv| {
        let f = funnel::funnel_at(lv, above)?;
        if side.is_some_and(|side| dir(side) != f.facing) {
            return None;
        }
        super::arms::export_to_belt_funnel(lv, above, f, stack, simulate)
    })
}

#[cfg(test)]
mod tests;
