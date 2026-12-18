//! The millstone (`MillstoneBlockEntity`): its slots are input 0 and outputs 1 to 9.

use super::{recipes, stacks};
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use crate::platform::{Compound, ItemStack, PlayerRef, Tag};
use create_engine::processing;

/// `MillstoneBlockEntity.tick` on its slots at the millstone's turn in the level's block-entity
/// order: nothing without speed.
pub(crate) fn millstone_turn(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let speed = lv.speed(pos);
    if speed == 0.0 || !recipes::ready() {
        return;
    }
    let Some(mut state) = with_world(|w| w.dims[dim].millstones.get(&pos).copied()).flatten()
    else {
        return;
    };
    let Some(slots) = lv.slots(pos, 10) else {
        return;
    };
    let input = {
        let host = &*lv.host;
        slots[0].as_ref().map(|s| stacks::id(host, s))
    };
    tell_heard(lv, pos, input.is_some());
    let host = &*lv.host;
    let outputs: Vec<processing::Slot> = slots[1..10]
        .iter()
        .map(|s| stacks::slot_of(host, s))
        .collect();
    let outputs_full = outputs
        .iter()
        .flatten()
        .any(|(i, n)| *n >= stacks::limit(host, i));
    tell_milling(lv, pos, input.as_deref().filter(|_| !outputs_full));
    let seed = lv.seed_at(pos);
    let done = recipes::with(|r| {
        let done = processing::tick_millstone(
            &mut state,
            speed,
            input.as_deref(),
            outputs_full,
            &r.milling,
        )?;
        Some(r.milling.get(done).clone())
    })
    .flatten();
    with_world(|w| {
        if let Some(m) = w.dims[dim].millstones.get_mut(&pos) {
            *m = state;
        }
    });
    let Some(recipe) = done else {
        return;
    };
    // process(): one input, the rolled results stacked into the outputs.
    let input_left = slots[0].clone().and_then(|s| s.shrink(1));
    let mut outputs = outputs;
    let mut rng = processing::Rng::new(seed);
    for (item, n) in processing::roll(&recipe, &mut rng) {
        let limit = stacks::limit(&*lv.host, &item);
        processing::insert_stacked(&mut outputs, &item, n, limit);
    }
    // The input's crafting remainder goes into the outputs too.
    if let Some(left) = input
        .as_deref()
        .and_then(|i| stacks::remainder(&*lv.host, i))
    {
        let limit = stacks::limit(&*lv.host, &left);
        processing::insert_stacked(&mut outputs, &left, 1, limit);
    }
    let mut changes: Vec<(usize, Option<ItemStack>)> = vec![(0, input_left)];
    for (i, s) in outputs.iter().enumerate() {
        if stacks::slot_of(&*lv.host, &slots[i + 1]) != *s {
            changes.push((i + 1, stacks::from_slot(&*lv.host, s)));
        }
    }
    if !lv.set_slots(pos, &changes) {
        return;
    }
    crate::glue::advancements::award_placer(lv, pos, "millstone");
}

/// A millstone's block entity key its clients hear its grinding from: `M`, whether its input
/// holds an item (`MillstoneBlockEntity.tickAudio`).
pub const HEARD_KEY: &str = "Mill";

/// A millstone's block entity key its clients throw its crumbs from: the input it mills, while
/// its outputs have room (`MillstoneBlockEntity.spawnParticles`).
pub const MILL_KEY: &str = "Milling";

/// What each millstone's clients were last told it mills, by dimension and millstone.
type Told = std::collections::HashMap<(usize, [i32; 3]), Option<String>>;

thread_local! {
    /// What each millstone's clients were last told, by dimension and millstone.
    static HEARD: std::cell::RefCell<std::collections::HashMap<(usize, [i32; 3]), bool>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
    /// The input each millstone's clients were last told it mills.
    static MILLING: std::cell::RefCell<Told> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// Forgets the millstones' told state (the world closed).
pub fn clear_heard() {
    HEARD.with_borrow_mut(std::collections::HashMap::clear);
    MILLING.with_borrow_mut(std::collections::HashMap::clear);
}

/// Tells the millstone at `pos`'s clients what it mills, when that changed.
fn tell_milling(lv: &mut ServerLevel<'_>, pos: [i32; 3], item: Option<&str>) {
    let key = (lv.dim, pos);
    if MILLING.with_borrow(|m| m.get(&key).is_some_and(|told| told.as_deref() == item)) {
        return;
    }
    let value = item.map(|i| Tag::String(i.into()));
    super::basin::set_shown(lv, pos, &[(MILL_KEY, value)]);
    MILLING.with_borrow_mut(|m| m.insert(key, item.map(str::to_owned)));
}

/// Tells the millstone at `pos`'s clients whether its input holds an item, when that changed.
fn tell_heard(lv: &mut ServerLevel<'_>, pos: [i32; 3], has_input: bool) {
    let dim = lv.dim;
    if HEARD.with_borrow(|h| h.get(&(dim, pos)).copied()) == Some(has_input) {
        return;
    }
    let Some(entity) = lv.host.block_entity(lv.level, pos) else {
        return;
    };
    let data = Compound::from([(HEARD_KEY.into(), Tag::Byte(i8::from(has_input)))]);
    if entity.merge_data(&mut *lv.host, data).is_ok() {
        HEARD.with_borrow_mut(|h| h.insert((dim, pos), has_input));
    }
}

/// A removed millstone's clients stop hearing it.
pub fn heard_gone(dim: usize, pos: [i32; 3]) {
    HEARD.with_borrow_mut(|h| h.remove(&(dim, pos)));
    MILLING.with_borrow_mut(|m| m.remove(&(dim, pos)));
}

/// `MillstoneBlockEntity.canProcess`: a milling recipe takes `item`.
fn can_process(item: &str) -> bool {
    recipes::with(|r| r.milling.find_single(item).is_some()).unwrap_or(false)
}

/// `MillstoneInventoryHandler.isItemValid`: the input takes what `canProcess` mills, the outputs
/// nothing.
pub(crate) fn admits(slot: usize, stack: &ItemStack) -> bool {
    slot == 0 && stacks::known_id(stack.item()).is_some_and(|item| can_process(&item))
}

/// `MillstoneBlock.updateEntityAfterFallOn`: an item landing on a millstone goes into its input
/// as far as it fits, when it has a milling recipe (`MillstoneInventoryHandler.insertItem`:
/// `canProcess`). `stack` keeps what is left.
pub fn millstone_take(lv: &mut ServerLevel<'_>, pos: [i32; 3], stack: &mut Option<ItemStack>) {
    let Some(s) = stack.as_ref() else {
        return;
    };
    let host = &*lv.host;
    let item = stacks::id(host, s);
    if !can_process(&item) {
        return;
    }
    let max = stacks::limit(host, &item);
    let Some(before) = lv.read_slots(pos, 0, 1) else {
        return;
    };
    let mut input = before.clone();
    let count = s.count().min(255) as u8;
    let left = processing::insert_stacked(&mut input, &item, count, max);
    if left == count {
        return;
    }
    let Some(put) = stacks::from_slot(&*lv.host, &input[0]) else {
        return;
    };
    if lv.set_slots(pos, &[(0, Some(put))]) {
        *stack = stack.take().and_then(|s| s.shrink(u32::from(count - left)));
    }
}

/// `MillstoneBlock.useItemOn` with an empty hand: the outputs go to the player (the input when
/// there are none); an item passes to its own use (a block placed against it). True when the
/// click was the millstone's.
pub fn use_millstone(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    player: PlayerRef,
    stack: Option<&ItemStack>,
) -> bool {
    if stack.is_some() {
        return false;
    }
    let Some(slots) = lv.slots(pos, 10) else {
        return true;
    };
    let outputs: Vec<(usize, ItemStack)> = slots
        .iter()
        .enumerate()
        .skip(1)
        .filter_map(|(i, s)| Some((i, s.clone()?)))
        .collect();
    let taken = if outputs.is_empty() {
        slots[0].clone().map(|s| (0, s)).into_iter().collect()
    } else {
        outputs
    };
    // Each stack is given first, a slot cleared only once its stack was given.
    let cleared: Vec<(usize, Option<ItemStack>)> = taken
        .into_iter()
        .filter_map(|(i, s)| lv.give(player, s).then_some((i, None)))
        .collect();
    if !cleared.is_empty() && !lv.set_slots(pos, &cleared) {
        crate::create_log!("[create] a millstone's stacks were given but not cleared");
    }
    true
}
