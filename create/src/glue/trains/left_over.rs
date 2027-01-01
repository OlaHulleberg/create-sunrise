//! Items a train of Create for Java had no place for, dropped beside it as it comes. The railway's
//! file tells at once that the train came, and the game writes the chunk they fall into later: that
//! file holds them too, until a save wrote them wherever they are by then.

use super::super::server::ServerLevel;
use super::super::world::level_id;
use super::{railway_data, riding, saved};
use crate::glue::logistics::items::full_stacks;
use crate::glue::owned::OwnedInventory as _;
use crate::platform::{Compound, EntityRef, EntityUuid, ItemStack, ServerHost, Tag};
use create_engine::kept::column;
use std::cell::RefCell;

/// The file's key for them.
const LEFT_OVER: &str = "left_over";
const ENTITY: &str = "entity";
const LEVEL: &str = "level";
const AT: &str = "at";
const STACK: &str = "stack";

/// Ticks an item is looked for before it is dropped again: the game adds a chunk's entities a
/// little after the chunk.
const GRACE: u8 = 40;
/// Ticks from when a chunk's entities left the level until they are taken to be on disk.
const WRITTEN: u16 = 600;

enum Where {
    /// Only the file is known to have it, and its chunk ticked for so long.
    Filed(u8),
    /// It is an item entity, or was: it left the world some other way than with its chunk then.
    Out {
        seen: bool,
    },
    /// Its chunk unloaded with it so many ticks ago.
    Unloaded(u16),
    With(u128),
    /// Held by this player, whom the game writes now.
    Saving(u128),
}

struct Left {
    entity: u128,
    level: String,
    at: [f64; 3],
    stack: Compound,
    is: Where,
}

impl Left {
    fn cell(&self) -> [i32; 3] {
        self.at.map(|v| v.floor() as i32)
    }
}

thread_local! {
    static LEFT: RefCell<Vec<Left>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn forget() {
    LEFT.with_borrow_mut(Vec::clear);
}

/// Drops `stack` at `at`, for the next write of the file to hold.
pub(super) fn drop(lv: &mut ServerLevel<'_>, at: [f64; 3], stack: &ItemStack) {
    let level = lv.dimension.to_owned();
    for stack in full_stacks(&*lv.host, stack) {
        let Some(saved) = stack.to_nbt(&*lv.host) else {
            continue;
        };
        let (entity, is) = match spawn(lv, at, stack) {
            Ok(Some(entity)) => (entity, Where::Out { seen: true }),
            Ok(None) => continue,
            Err(()) => (0, Where::Filed(0)),
        };
        let left = Left {
            entity,
            level: level.clone(),
            at,
            stack: saved,
            is,
        };
        LEFT.with_borrow_mut(|l| l.push(left));
    }
}

/// The new item's UUID; `None` if the game has no item of it, an error if it can't take it now.
fn spawn(
    lv: &mut ServerLevel<'_>,
    [x, y, z]: [f64; 3],
    stack: ItemStack,
) -> Result<Option<u128>, ()> {
    let still = [0.0; 3];
    let item = (lv.level).spawn_item_with_motion(&mut *lv.host, x, y, z, stack, still, 10);
    let item = item.map_err(|_| ())?;
    Ok(item.and_then(|item| item.uuid(&mut *lv.host)))
}

/// A tick of level `lv`, whether or not the game ticks it.
pub(super) fn tick(lv: &mut ServerLevel<'_>) {
    if LEFT.with_borrow(Vec::is_empty) {
        return;
    }
    let mut all = LEFT.take();
    let before = all.len();
    let mut again = false;
    let level = lv.dimension;
    for left in all.iter_mut().filter(|l| l.level == level) {
        let ticks = lv.level.entity_ticking(&*lv.host, left.cell()) == Some(true);
        match &mut left.is {
            Where::Filed(ticked) if ticks => {
                *ticked += 1;
                if *ticked < GRACE {
                    continue;
                }
                *ticked = 0;
                if riding::loaded_anywhere(&*lv.host, left.entity) {
                    left.is = Where::Out { seen: true };
                } else if let Some(stack) = ItemStack::from_nbt(&*lv.host, &left.stack)
                    && let Ok(Some(entity)) = spawn(lv, left.at, stack)
                {
                    left.entity = entity;
                    left.is = Where::Out { seen: true };
                    again = true;
                }
            }
            Where::Out { seen } => {
                let entity = lv
                    .level
                    .entity_by_uuid(&*lv.host, EntityUuid(left.entity))
                    .filter(|e| e.level(&*lv.host) == Some(lv.level));
                if let Some(at) = entity.and_then(|e| e.position(&*lv.host)) {
                    left.at = at;
                    *seen = true;
                } else if ticks {
                    *seen = false;
                }
            }
            Where::Unloaded(_) if riding::loaded_anywhere(&*lv.host, left.entity) => {
                left.is = Where::Out { seen: true };
            }
            Where::Unloaded(ticks) => *ticks += 1,
            _ => {}
        }
    }
    all.retain(|l| !matches!(l.is, Where::Unloaded(WRITTEN..)));
    let fewer = all.len() < before;
    LEFT.set(all);
    if again || fewer {
        write(lv.host);
    }
}

fn write(host: &mut dyn ServerHost) {
    railway_data::mark_unsaved();
    if let Some(mut lv) = ServerLevel::new(host, "minecraft:overworld") {
        railway_data::flush_change(&mut lv);
    }
}

/// Forgets those on disk elsewhere.
fn let_go(host: &mut dyn ServerHost, on_disk: impl Fn(&Where) -> bool) {
    let any = LEFT.with_borrow_mut(|all| {
        let before = all.len();
        all.retain(|l| !on_disk(&l.is));
        all.len() < before
    });
    if any {
        write(host);
    }
}

/// A world save ended: it wrote the level's entities, its containers and the players.
pub(super) fn world_saved(host: &mut dyn ServerHost) {
    let_go(host, |is| !matches!(is, Where::Filed(_)));
}

/// The entities of `chunk` in level `dim` left the world, to be written with it.
pub(super) fn entities_unloaded(dim: usize, chunk: [i32; 2]) {
    let level = level_id(dim);
    LEFT.with_borrow_mut(|all| {
        for l in all.iter_mut() {
            let here = Some(&l.level) == level.as_ref() && column(l.cell()) == chunk;
            if here && matches!(l.is, Where::Out { seen: true }) {
                l.is = Where::Unloaded(0);
            }
        }
    });
}

pub(super) fn picked_up(host: &mut dyn ServerHost, player: u128, item: EntityRef) {
    if LEFT.with_borrow(Vec::is_empty) {
        return;
    }
    let Some(uuid) = item.uuid(host) else { return };
    LEFT.with_borrow_mut(|all| {
        for l in all.iter_mut().filter(|l| l.entity == uuid) {
            l.is = Where::With(player);
        }
    });
}

/// `player` leaves and is written: what they picked up goes with them if they still hold it, else
/// it is in the world by now.
pub(super) fn player_leaves(host: &dyn ServerHost, player: u128) {
    let of = |l: &Left| matches!(l.is, Where::With(p) if p == player);
    if !LEFT.with_borrow(|all| all.iter().any(of)) {
        return;
    }
    let slots = host.player(player).and_then(|p| p.inventory_slots(host));
    let mut held: Vec<Compound> = slots
        .unwrap_or_default()
        .iter()
        .filter_map(|(_, stack)| stack.to_nbt(host))
        .collect();
    let count = |c: &Compound| match c.get(&"count".into()) {
        Some(Tag::Int(n)) => *n,
        _ => 1,
    };
    LEFT.with_borrow_mut(|all| {
        for l in all.iter_mut().filter(|l| of(l)) {
            let mut wanted = count(&l.stack);
            for slot in held.iter_mut().filter(|slot| same(slot, &l.stack)) {
                let took = count(slot).min(wanted);
                wanted -= took;
                let rest = count(slot) - took;
                slot.insert("count".into(), Tag::Int(rest));
            }
            l.is = match wanted {
                0 => Where::Saving(player),
                _ => Where::Out { seen: false },
            };
        }
    });
}

/// The same item with the same components.
fn same(a: &Compound, b: &Compound) -> bool {
    ["id", "components"].map(|k| a.get(&k.into())) == ["id", "components"].map(|k| b.get(&k.into()))
}

pub(super) fn player_saved(host: &mut dyn ServerHost, player: u128) {
    let_go(host, |is| matches!(is, Where::Saving(p) if *p == player));
}

pub(super) fn to_nbt(data: &mut Compound) {
    let one = |l: &Left| {
        Tag::compound([
            (ENTITY, Tag::IntArray(saved::key_to_ints(l.entity).to_vec())),
            (LEVEL, Tag::String(l.level.as_str().into())),
            (
                AT,
                Tag::List(l.at.map(|v| Tag::Double(v.to_bits())).to_vec()),
            ),
            (STACK, Tag::Compound(l.stack.clone())),
        ])
    };
    let all: Vec<Tag> = LEFT.with_borrow(|all| all.iter().map(one).collect());
    if !all.is_empty() {
        data.insert(LEFT_OVER.into(), Tag::List(all));
    }
}

pub(super) fn from_nbt(data: &Compound) {
    let Some(Tag::List(all)) = data.get(&LEFT_OVER.into()) else {
        return;
    };
    LEFT.set(all.iter().filter_map(read).collect());
}

fn read(tag: &Tag) -> Option<Left> {
    let Tag::Compound(c) = tag else { return None };
    let (
        Some(Tag::IntArray(entity)),
        Some(Tag::String(level)),
        Some(Tag::List(at)),
        Some(Tag::Compound(stack)),
    ) = (
        c.get(&ENTITY.into()),
        c.get(&LEVEL.into()),
        c.get(&AT.into()),
        c.get(&STACK.into()),
    )
    else {
        return None;
    };
    let at: Vec<f64> = (at.iter())
        .filter_map(|v| match v {
            Tag::Double(bits) => Some(f64::from_bits(*bits)),
            _ => None,
        })
        .collect();
    Some(Left {
        entity: saved::ints_to_key(entity).unwrap_or_default(),
        level: level.to_string_lossy(),
        at: at.try_into().ok()?,
        stack: stack.clone(),
        is: Where::Filed(0),
    })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::glue::trains::test_server::TestServer;

    /// How many stacks the file as it is now holds.
    pub(in crate::glue::trains) fn filed(s: &TestServer) -> usize {
        match railway_data::peek(s).unwrap().get(&LEFT_OVER.into()) {
            Some(Tag::List(all)) => all.len(),
            _ => 0,
        }
    }
}
