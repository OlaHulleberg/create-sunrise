//! Item stacks as the engine's rules see them (a name, `logistics::items::key_of`, and a count),
//! and the reads and writes of block entity slots, item entities and players' hands they need.

use crate::glue::logistics::{items, names};
use crate::glue::names::Named as _;
use crate::glue::owned::LevelLists as _;
use crate::glue::owned::OwnedStack as _;
use crate::glue::server::ServerLevel;
use crate::platform::{
    BlockEntityItemError, BlockEntityRef, Compound, EntityRef, Hand, Host, HostTransaction,
    Identifier, ItemAfterVerticalCollisionEvent, ItemEntityRef, ItemKey, ItemStack, PlayerRef,
    ServerHost, Tag,
};
use create_engine::processing::Slot;

thread_local! {
    /// Every item's id by key and key by id, read once per data load, for the hooks that are
    /// given no `Host`.
    static ITEMS: std::cell::RefCell<(
        std::collections::HashMap<ItemKey, String>,
        std::collections::HashMap<String, ItemKey>,
    )> = std::cell::RefCell::default();
    /// Every item's default stack size and durability, read with [`ITEMS`].
    static LIMITS: std::cell::RefCell<std::collections::HashMap<ItemKey, (u32, u32)>> =
        std::cell::RefCell::default();
}

/// Reads every item's id for [`known_id`] and [`known_stack`], and its limits for
/// [`known_limits`].
pub fn publish_items(host: &dyn crate::platform::ReloadContext) {
    let keys = host.item_keys();
    LIMITS.with_borrow_mut(|limits| {
        limits.clear();
        limits.extend(keys.iter().map(|&key| {
            let stack = host.max_stack_size(key).unwrap_or(64);
            (key, (stack, host.max_damage(key).unwrap_or(0)))
        }));
    });
    ITEMS.with_borrow_mut(|(ids, keys_by_id)| {
        ids.clear();
        keys_by_id.clear();
        for key in keys {
            if let Some(id) = host.item_key_id(key) {
                ids.insert(key, id.to_owned());
                keys_by_id.insert(id.to_owned(), key);
            }
        }
    });
}

/// Item `key`'s default stack size and durability (`getMaxStackSize`, `getMaxDamage`), without
/// a `Host`.
pub fn known_limits(key: ItemKey) -> Option<(u32, u32)> {
    LIMITS.with_borrow(|l| l.get(&key).copied())
}

/// [`publish_items`] for a test host's items `ids`.
#[cfg(test)]
pub(crate) fn publish_test_items(host: &dyn Host, ids: &[&str]) {
    ITEMS.with_borrow_mut(|(by_key, by_id)| {
        for id in ids {
            if let Some(key) = key(host, id) {
                by_key.insert(key, (*id).to_owned());
                by_id.insert((*id).to_owned(), key);
                LIMITS.with_borrow_mut(|l| {
                    let stack = host.max_stack_size(key).unwrap_or(64);
                    l.insert(key, (stack, host.max_damage(key).unwrap_or(0)))
                });
            }
        }
    });
}

pub fn clear_items() {
    ITEMS.with_borrow_mut(|(ids, keys_by_id)| {
        ids.clear();
        keys_by_id.clear();
    });
    LIMITS.with_borrow_mut(std::collections::HashMap::clear);
}

/// The id of item `key`, without a `Host`.
pub fn known_id(key: ItemKey) -> Option<String> {
    ITEMS.with_borrow(|(ids, _)| ids.get(&key).cloned())
}

/// [`stack`] without a `Host`.
pub fn known_stack(name: &str, count: u32) -> Option<ItemStack> {
    let plain =
        |id: &str| ItemStack::new(ITEMS.with_borrow(|(_, keys)| keys.get(id).copied())?, count);
    if !name.contains(['#', '|']) {
        return plain(name);
    }
    let mut stack = plain(items::base(name))?;
    if let Some(Tag::Compound(patch)) = names::to_nbt(name).remove(&"components".into()) {
        stack.set_components(patch).ok()?;
    }
    Some(stack)
}

/// The key of item `id` (`minecraft:stone`).
pub fn key(host: &dyn Host, id: &str) -> Option<ItemKey> {
    host.item_key(&Identifier::parse(id).ok()?)
}

/// The id of a stack's item.
pub fn id(host: &dyn Host, stack: &ItemStack) -> String {
    stack.item().name(host)
}

/// `count` of the stack named `name`; None for an unknown item or none.
pub fn stack(host: &dyn Host, name: &str, count: u32) -> Option<ItemStack> {
    items::stack_of(host, name, count)
}

/// `getCraftingRemainingItem` of a stack (a bucket's for a water bucket), by its id.
pub fn remainder(host: &dyn Host, name: &str) -> Option<String> {
    let r = host.item_crafting_remainder(&stack(host, name, 1)?)?;
    Some(self::id(host, &r))
}

/// An item's stack limit, 1 to 64 (`getMaxStackSize`; 64 for an unknown one).
pub fn limit(host: &dyn Host, name: &str) -> u8 {
    items::stack_limit(host, name)
}

/// `Entity.setDeltaMovement` on an entity that may be a player, whose own client is told too
/// (`Entity.syncVelocity`): `set_delta_movement` alone leaves it out.
pub fn set_velocity(host: &mut dyn ServerHost, entity: EntityRef, velocity: [f64; 3]) {
    if entity.set_delta_movement(&mut *host, velocity).is_ok() {
        let _ = entity.sync_velocity(host);
    }
}

/// A slot as the processing rules see it.
pub fn slot_of(host: &dyn Host, s: &Option<ItemStack>) -> Slot {
    s.as_ref()
        .map(|s| (items::key_of(host, s), s.count().min(255) as u8))
}

/// The engine's slot as a stack.
pub fn from_slot(host: &dyn Host, s: &Slot) -> Option<ItemStack> {
    s.as_ref().and_then(|(i, n)| stack(host, i, u32::from(*n)))
}

/// `slots` as `stack` finds them when it is put in: those it stacks with
/// (`isSameItemSameComponents`) by its item's id, any other by none.
pub fn beside(host: &dyn Host, slots: &[Option<ItemStack>], stack: &ItemStack) -> Vec<Slot> {
    slots
        .iter()
        .map(|s| {
            let s = s.as_ref()?;
            let same = s.is_stackable_with(stack);
            let name = if same { id(host, s) } else { String::new() };
            Some((name, s.count().min(255) as u8))
        })
        .collect()
}

/// Whether item `id` is in the item tag `tag`.
pub fn item_tagged(host: &dyn Host, id: &str, tag: &str) -> bool {
    let (Some(item), Some(tag)) = (
        key(host, id),
        Identifier::parse(tag)
            .ok()
            .and_then(|t| host.tags().key(&t)),
    ) else {
        return false;
    };
    host.tags().is_in_tag(item, tag.typed()).unwrap_or(false)
}

/// `AllDataComponents.SEQUENCED_ASSEMBLY` of a stack (kept in `minecraft:custom_data`).
const SEQUENCED_KEY: &str = "create:sequenced_assembly";
const CUSTOM_DATA: &str = "minecraft:custom_data";

/// The sequenced assembly a stack is part way through: the recipe and the step it is at.
pub fn sequenced_progress(stack: &ItemStack) -> Option<create_engine::sequenced::Progress> {
    sequenced_of_components(stack.components()?.as_nbt())
}

/// The name of `stack` (`items::key_of`) and its sequenced assembly's progress, apart from it.
pub fn name_of(
    host: &dyn Host,
    stack: &ItemStack,
) -> (String, Option<create_engine::sequenced::Progress>) {
    let nbt = sequenced_progress(stack).and_then(|_| items::with_count(stack, 1)?.to_nbt(host));
    match nbt {
        Some(mut nbt) => {
            let progress = take_progress(&mut nbt);
            (names::from_nbt(&nbt), progress)
        }
        None => (items::key_of(host, stack), None),
    }
}

/// `stack` marked with `progress`, whose recipe may be gone (then at no fraction of it).
pub fn mark(stack: &mut ItemStack, progress: &create_engine::sequenced::Progress) {
    let fraction = super::transitional_of(progress).map_or(0.0, |t| t.2);
    set_sequenced_progress(stack, &progress.id, progress.step, fraction);
}

/// `s` as the game's stack, its progress on it; `make` makes one of a name and a count
/// ([`known_stack`] or [`stack`]).
pub fn whole(
    s: &create_engine::processing::Stack,
    make: impl Fn(&str, u32) -> Option<ItemStack>,
) -> Option<ItemStack> {
    let mut stack = make(&s.item, u32::from(s.count))?;
    if let Some(p) = &s.progress {
        mark(&mut stack, p);
    }
    Some(stack)
}

/// The name `name` and `progress` make together (`items::key_of` of the stack), for what keeps a
/// stack by its name alone; [`split_name`] takes them apart.
pub fn whole_name<'a>(
    host: &dyn Host,
    name: &'a str,
    progress: Option<&create_engine::sequenced::Progress>,
) -> std::borrow::Cow<'a, str> {
    let marked = progress.and_then(|p| {
        let mut one = stack(host, name, 1)?;
        mark(&mut one, p);
        Some(items::key_of(host, &one))
    });
    marked.map_or(name.into(), Into::into)
}

/// A name as belts, saws and brass tunnels keep it, and the sequenced assembly progress it held;
/// None when it held none.
pub fn split_name(name: &str) -> Option<(String, create_engine::sequenced::Progress)> {
    static MARK: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let mut hex = String::new();
        names::push_hex(&mut hex, SEQUENCED_KEY.as_bytes());
        hex
    });
    let (_, data) = name.split_once('#')?;
    if !data.contains(MARK.as_str()) {
        return None;
    }
    let mut nbt = names::to_nbt(name);
    let progress = take_progress(&mut nbt)?;
    Some((names::from_nbt(&nbt), progress))
}

/// Takes the sequenced assembly's mark off the item compound `item`.
pub fn take_progress(item: &mut Compound) -> Option<create_engine::sequenced::Progress> {
    let components: crate::platform::JavaString = "components".into();
    let Some(Tag::Compound(c)) = item.get_mut(&components) else {
        return None;
    };
    let progress = sequenced_of_components(c)?;
    if let Some(Tag::Compound(custom)) = c.get_mut(&CUSTOM_DATA.into()) {
        custom.remove(&SEQUENCED_KEY.into());
        if custom.is_empty() {
            c.remove(&CUSTOM_DATA.into());
        }
    }
    if c.is_empty() {
        item.remove(&components);
    }
    Some(progress)
}

/// [`sequenced_progress`] of a stack's components, as saved with it.
pub fn sequenced_of_components(nbt: &Compound) -> Option<create_engine::sequenced::Progress> {
    let Some(Tag::Compound(custom)) = nbt.get(&CUSTOM_DATA.into()) else {
        return None;
    };
    let Some(Tag::Compound(c)) = custom.get(&SEQUENCED_KEY.into()) else {
        return None;
    };
    let id = match c.get(&"id".into()) {
        Some(Tag::String(s)) => s.to_string_lossy(),
        _ => return None,
    };
    let step = match c.get(&"step".into()) {
        Some(Tag::Int(n)) => (*n).max(0) as u32,
        _ => return None,
    };
    Some(create_engine::sequenced::Progress { id, step })
}

/// The part of its assembly's steps a stack says is done (`SequencedAssembly.progress`), 0 without
/// one.
pub fn sequenced_fraction(stack: &ItemStack) -> f32 {
    let Some(Tag::Compound(custom)) = stack
        .components()
        .and_then(|c| c.as_nbt().get(&CUSTOM_DATA.into()))
    else {
        return 0.0;
    };
    crate::glue::items::sequenced::progress(custom)
}

/// The stack marked with assembly `id` at `step` (`progress` the fraction of all its steps).
pub fn set_sequenced_progress(stack: &mut ItemStack, id: &str, step: u32, progress: f32) {
    let c = sequenced_component(id, step, progress);
    let mut custom = stack
        .components()
        .and_then(|c| match c.as_nbt().get(&CUSTOM_DATA.into()) {
            Some(Tag::Compound(d)) => Some(d.clone()),
            _ => None,
        })
        .unwrap_or_default();
    custom.insert(SEQUENCED_KEY.into(), Tag::Compound(c));
    let patch = Compound::from([(CUSTOM_DATA.into(), Tag::Compound(custom))]);
    let _ = stack.apply_components(&patch);
}

/// `SequencedAssemblyRecipe`'s mark of assembly `id` at `step` (`progress` the fraction of all
/// its steps).
fn sequenced_component(id: &str, step: u32, progress: f32) -> Compound {
    Compound::from([
        ("id".into(), Tag::String(id.into())),
        ("step".into(), Tag::Int(step as i32)),
        ("progress".into(), Tag::Float(progress.to_bits())),
    ])
}

/// Marks the item compound `item` as [`set_sequenced_progress`] marks its stack.
pub fn mark_progress(item: &mut Compound, id: &str, step: u32, progress: f32) {
    let empty = || Tag::Compound(Compound::new());
    let Tag::Compound(c) = item.entry("components".into()).or_insert_with(empty) else {
        return;
    };
    if let Tag::Compound(custom) = c.entry(CUSTOM_DATA.into()).or_insert_with(empty) {
        let mark = sequenced_component(id, step, progress);
        custom.insert(SEQUENCED_KEY.into(), Tag::Compound(mark));
    }
}

/// Whether slot `slot` of `e` holds an item the game doesn't know (its mod is gone). The game keeps
/// it, but it can't be read, and a write would erase it.
pub fn holds_unknown(host: &dyn Host, e: BlockEntityRef, slot: u32) -> bool {
    matches!(
        e.item_slot(host, slot),
        Err(BlockEntityItemError::StackRejected(_))
    )
}

/// Whether slot `slot` of `e` can take a stack: it holds nothing, an unknown item
/// ([`holds_unknown`]) being something.
pub fn is_free(host: &dyn Host, e: BlockEntityRef, slot: u32) -> bool {
    match e.item_slot(host, slot) {
        Ok(held) => held.is_none(),
        Err(error) => !matches!(error, BlockEntityItemError::StackRejected(_)),
    }
}

/// Writes slot `slot` of `e` in `tx`, unless that would erase an unknown item
/// ([`holds_unknown`]).
pub fn write_slot(
    host: &mut dyn ServerHost,
    tx: &crate::platform::TransactionContext,
    e: BlockEntityRef,
    slot: u32,
    stack: Option<ItemStack>,
) -> Result<(), ()> {
    if holds_unknown(&*host, e, slot) {
        return Err(());
    }
    e.set_item_slot(host, tx, slot, stack)
        .map(|_| ())
        .map_err(|_| ())
}

impl ServerLevel<'_> {
    /// The first `n` item slots of the block entity at `pos`; None without a block entity with
    /// slots there.
    pub fn slots(&self, pos: [i32; 3], n: usize) -> Option<Vec<Option<ItemStack>>> {
        let entity = self.entity_at(pos)?;
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            out.push(entity.item_slot(&*self.host, i as u32).ok()?);
        }
        Some(out)
    }

    /// The first `n` slots of the block entity at `pos` when they may take some of the stack
    /// `name` names, before its components are read ([`create_engine::processing::may_take`]).
    pub fn slots_for(&self, pos: [i32; 3], n: usize, name: &str) -> Option<Vec<Option<ItemStack>>> {
        let slots = self.slots(pos, n)?;
        let item = key(&*self.host, items::base(name))?;
        let held = slots
            .iter()
            .map(|s| s.as_ref().map(|s| (s.item(), s.count())));
        let max = u32::from(limit(&*self.host, name));
        create_engine::processing::may_take(held, &item, max).then_some(slots)
    }

    /// Slot `slot` of the block entity at `pos`.
    pub fn slot(&self, pos: [i32; 3], slot: usize) -> Option<ItemStack> {
        self.entity_at(pos)?
            .item_slot(&*self.host, slot as u32)
            .ok()
            .flatten()
    }

    /// Whether slot `slot` of the block entity at `pos` can take a stack ([`is_free`]).
    pub fn slot_free(&self, pos: [i32; 3], slot: usize) -> bool {
        self.entity_at(pos)
            .is_none_or(|e| is_free(&*self.host, e, slot as u32))
    }

    /// Whether one of `slots` of the block entity at `pos` holds an unknown item
    /// ([`holds_unknown`]).
    pub fn unknown_in(&self, pos: [i32; 3], mut slots: std::ops::Range<usize>) -> bool {
        self.entity_at(pos)
            .is_some_and(|e| slots.any(|i| holds_unknown(&*self.host, e, i as u32)))
    }

    /// Slots `slots` of the block entity at `pos` as the engine's, to put stacks into: an unknown
    /// item ([`holds_unknown`]) is one nothing stacks with. None without a block entity with
    /// slots there.
    pub fn room_slots(&self, pos: [i32; 3], slots: std::ops::Range<usize>) -> Option<Vec<Slot>> {
        let entity = self.entity_at(pos)?;
        slots
            .map(|i| match entity.item_slot(&*self.host, i as u32) {
                Ok(held) => Some(slot_of(&*self.host, &held)),
                Err(BlockEntityItemError::StackRejected(_)) => Some(Some((String::new(), 64))),
                Err(_) => None,
            })
            .collect()
    }

    /// Writes `changes` (slot, stack) into the block entity at `pos` in one transaction: whether
    /// it committed. A refused write (or no block entity there) leaves every slot as it was, and
    /// one over an unknown item ([`holds_unknown`]) is refused; a write of the stack a slot
    /// already holds is no refusal.
    #[must_use]
    pub fn set_slots(&mut self, pos: [i32; 3], changes: &[(usize, Option<ItemStack>)]) -> bool {
        let changes: Vec<_> = changes.iter().map(|(i, s)| (pos, *i, s.clone())).collect();
        self.entity_at(pos).is_some() && self.set_slots_at(&changes)
    }

    /// [`Self::set_slots`] for slots of several block entities (position, slot, stack): all of
    /// them, or none.
    #[must_use]
    pub fn set_slots_at(&mut self, changes: &[([i32; 3], usize, Option<ItemStack>)]) -> bool {
        let level = self.level;
        self.host
            .transaction(|host, tx| {
                for (pos, slot, stack) in changes {
                    let entity = host.block_entity(level, *pos).ok_or(())?;
                    write_slot(host, tx, entity, *slot as u32, stack.clone())?;
                }
                Ok::<(), ()>(())
            })
            .is_ok()
    }

    /// `work` in one transaction: what it wrote to the game's blocks stays when it answers, and
    /// is undone when it answers None.
    #[must_use]
    pub fn atomically<T>(
        &mut self,
        work: impl FnOnce(&mut ServerLevel<'_>) -> Option<T>,
    ) -> Option<T> {
        let (level, dim, dimension) = (self.level, self.dim, self.dimension);
        self.host
            .transaction(|host, _| {
                work(&mut ServerLevel {
                    host,
                    level,
                    dim,
                    dimension,
                })
                .ok_or(())
            })
            .ok()
    }

    /// Puts `n` of `stack` onto what slot `slot` of the block entity at `pos` holds, `held`
    /// (none, or what it stacks with): whether it is in.
    #[must_use]
    pub fn put_beside(
        &mut self,
        pos: [i32; 3],
        slot: usize,
        held: Option<&ItemStack>,
        stack: &ItemStack,
        n: u8,
    ) -> bool {
        let count = held.map_or(0, ItemStack::count) + u32::from(n);
        items::with_count(stack, count).is_some_and(|s| self.set_slots(pos, &[(slot, Some(s))]))
    }

    /// Reads slots `from..from + n` of `pos` as the engine's slots.
    pub fn read_slots(&self, pos: [i32; 3], from: usize, n: usize) -> Option<Vec<Slot>> {
        let all = self.slots(pos, from + n)?;
        Some(
            all[from..]
                .iter()
                .map(|s| slot_of(&*self.host, s))
                .collect(),
        )
    }

    /// An item entity of `stack` at `at` moving at `motion` (`summon minecraft:item`).
    pub fn spawn_stack(&mut self, at: [f64; 3], stack: ItemStack, motion: [f64; 3]) {
        self.drop_stack(at, motion, stack, 0);
    }

    /// An item entity of `count` of `item` at `at`, still.
    pub fn spawn_items(&mut self, at: [f64; 3], item: &str, count: u32) {
        self.spawn_moving(at, item, count, [0.0; 3]);
    }

    /// An item entity of `count` of `item` at `at` moving at `motion`.
    pub fn spawn_moving(&mut self, at: [f64; 3], item: &str, count: u32, motion: [f64; 3]) {
        if let Some(s) = stack(&*self.host, item, count) {
            self.spawn_stack(at, s, motion);
        }
    }

    /// Gives `stack` to `player` (`Inventory.placeItemBackInInventory`: what doesn't fit drops).
    pub fn give(&mut self, player: PlayerRef, stack: ItemStack) {
        crate::glue::items::give_back(&mut *self.host, player, stack);
    }

    /// Gives `player` what `slots` of the block at `pos` hold, each slot emptied first; what they
    /// neither got nor threw goes back into it. Whether any of it left.
    pub fn give_slots(
        &mut self,
        pos: [i32; 3],
        player: PlayerRef,
        slots: impl IntoIterator<Item = (usize, ItemStack)>,
    ) -> bool {
        let mut any = false;
        for (slot, stack) in slots {
            let count = stack.count();
            if !self.set_slots(pos, &[(slot, None)]) {
                continue;
            }
            let rest = crate::glue::items::place_back(&mut *self.host, player, stack);
            any |= rest.as_ref().is_none_or(|r| r.count() < count);
            if let Some(rest) = rest
                && !self.set_slots(pos, &[(slot, Some(rest.clone()))])
            {
                self.drop_at(pos, rest);
            }
        }
        any
    }

    /// The stack in `player`'s main hand.
    pub fn held(&self, player: PlayerRef) -> Option<ItemStack> {
        crate::glue::items::held(&*self.host, player, Hand::Main)
    }

    /// Puts `stack` in `player`'s main hand. False when the hand did not take it: callers refuse
    /// the whole action then.
    #[must_use]
    pub fn set_held(&mut self, player: PlayerRef, stack: Option<ItemStack>) -> bool {
        crate::glue::items::set_held(&mut *self.host, player, Hand::Main, stack)
    }

    /// Whether `player` is in creative mode.
    pub fn creative(&self, player: PlayerRef) -> bool {
        player.is_creative(&*self.host).unwrap_or(false)
    }

    /// The item entities whose position is in `lo`..`hi` (`Level.getEntitiesOfClass(ItemEntity
    /// .class, box)`, tested by position).
    pub fn items_in(&self, lo: [f64; 3], hi: [f64; 3]) -> Vec<Dropped> {
        let host = &*self.host;
        let grown = (lo.map(|v| v - 0.25), hi.map(|v| v + 0.25));
        self.level
            .entities_in(host, grown.0, grown.1)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|entity| {
                let d = self.dropped(entity.id())?;
                create_engine::belt::item_touches(d.at, lo, hi).then_some(d)
            })
            .collect()
    }

    /// The item entity `id` as the machines see it.
    pub fn dropped(&self, id: u32) -> Option<Dropped> {
        let host = &*self.host;
        let entity = host.entity(id)?;
        let item = host.item_entity(entity)?;
        Some(Dropped {
            entity,
            item,
            stack: item.stack(host)?,
            at: entity.position(host)?,
            velocity: entity.delta_movement(host).unwrap_or_default(),
        })
    }

    /// Changes a dropped item: its stack (None: it is gone) and its motion
    /// (`ItemEntity.setItem`). What a taker left of the same stack stays in it, past its item's
    /// stack limit too: what was taken comes out of the live stack. Any other stack past the
    /// limit lies beside it ([`Remainder`]).
    pub fn set_dropped(&mut self, d: &Dropped, stack: Option<ItemStack>, motion: [f64; 3]) {
        // What it has, over the limit or not, is not written again.
        if stack.as_ref() != Some(&d.stack) && !self.take_from_dropped(d, stack.as_ref()) {
            let rest = Remainder::of(&*self.host, stack);
            for p in rest.past {
                self.spawn_stack(d.at, p, motion);
            }
            match rest.kept {
                None => {
                    d.entity.discard(&mut *self.host);
                    return;
                }
                Some(s) => {
                    let _ = d.item.set_stack(&mut *self.host, Some(s));
                }
            }
        }
        if motion != d.velocity {
            let _ = d.entity.set_delta_movement(&mut *self.host, motion);
        }
    }

    /// Takes what a taker took of a dropped item's stack out of the stack in place, when it
    /// left some of the same stack; false when it left another stack, more or none.
    fn take_from_dropped(&mut self, d: &Dropped, left: Option<&ItemStack>) -> bool {
        use crate::platform::HostTransaction as _;
        let Some(left) = left else {
            return false;
        };
        let (had, kept) = (d.stack.count(), left.count());
        let mut same = d.stack.clone();
        if kept == 0 || kept >= had || same.set_count(kept).is_err() || same != *left {
            return false;
        }
        let place = crate::platform::ItemPlace::ItemEntity { id: d.entity.id() };
        let taken = had - kept;
        let resource = crate::platform::ItemResource::of(&d.stack);
        self.host
            .transaction(|host, tx| match place.extract(host, tx, &resource, taken) {
                Ok(n) if n == taken => Ok(()),
                _ => Err(()),
            })
            .is_ok()
    }

    /// `updateEntityAfterFallOn` for an item landing on the block at `event.block_pos`: `take`
    /// takes from the stack the hook lends, and its remainder goes back through the hook
    /// ([`Self::set_lent`]). An item past its stack limit is left alone here: the hook's stack
    /// is validated against the limit and the item holds nothing while the hook runs, so the take
    /// waits for the end of the item's tick ([`take_landed`]) and comes out of the item in place.
    /// Create takes before the item moves on; this takes after its tick.
    pub fn land(&mut self, event: &mut ItemAfterVerticalCollisionEvent<'_>, take: LandingTake) {
        if let Some(s) = event.stack.as_ref()
            && s.count() > u32::from(limit(&*self.host, &id(&*self.host, s)))
        {
            let landed = (self.dim, event.block_pos, take);
            LANDED.with_borrow_mut(|l| l.insert(event.entity, landed));
            return;
        }
        let before = event.stack.clone();
        take(self, event.block_pos, event.item_pos, event.stack);
        self.set_lent(event.entity, event.item_pos, &before, event.stack);
    }

    /// The stack a landing hook lends the item entity `entity` at `at`
    /// (`ItemAfterVerticalCollisionEvent::stack`), which had `before`: a taker's remainder goes
    /// back through the hook, and what is past its item's stack limit lies beside the item
    /// ([`Remainder`]), moving as it does.
    pub fn set_lent(
        &mut self,
        entity: u32,
        at: [f64; 3],
        before: &Option<ItemStack>,
        stack: &mut Option<ItemStack>,
    ) {
        if stack == before {
            return;
        }
        let motion = self
            .host
            .entity(entity)
            .and_then(|e| e.delta_movement(&*self.host))
            .unwrap_or_default();
        let rest = Remainder::of(&*self.host, stack.take());
        for p in rest.past {
            self.spawn_stack(at, p, motion);
        }
        *stack = rest.kept;
    }
}

/// A machine's take from an item landing on it: the level, the block it landed on, where the
/// item is, and its stack, left as the machine leaves it.
pub type LandingTake = fn(&mut ServerLevel<'_>, [i32; 3], [f64; 3], &mut Option<ItemStack>);

/// A landed item's level index, the block it landed on and the machine's take.
type Landed = (usize, [i32; 3], LandingTake);

thread_local! {
    /// Items past their stack limit that landed on a machine this tick, by entity: the level's
    /// index, the block and the machine's take ([`ServerLevel::land`]).
    static LANDED: std::cell::RefCell<std::collections::HashMap<u32, Landed>> =
        std::cell::RefCell::default();
}

/// After the item entity `entity`'s tick in `dimension`: the take [`ServerLevel::land`] left
/// for it, out of the item in place ([`ServerLevel::set_dropped`]).
pub fn take_landed(host: &mut dyn ServerHost, dimension: &str, entity: u32) {
    let Some((dim, pos, take)) = LANDED.with_borrow_mut(|l| l.remove(&entity)) else {
        return;
    };
    let Some(mut lv) = ServerLevel::new(host, dimension) else {
        return;
    };
    let Some(d) = lv.dropped(entity).filter(|_| lv.dim == dim) else {
        return;
    };
    let mut stack = Some(d.stack.clone());
    take(&mut lv, pos, d.at, &mut stack);
    lv.set_dropped(&d, stack, d.velocity);
}

/// What an item entity keeps of a new stack (`ItemEntity.setItem`) that isn't a part of the
/// one it had, or that a landing hook lends. The game refuses a stack written past its item's
/// stack limit (`StackWriteError::CountExceeded`), and a hook-lent stack is validated, so the
/// item would keep all it had and what the taker took would be a copy. Only an item summoned
/// holding more than one stack leaves such a rest: it keeps one stack, and the rest lies beside
/// it as further items.
#[derive(Clone, Debug, PartialEq)]
pub struct Remainder {
    /// What the item keeps: None when nothing is left.
    pub kept: Option<ItemStack>,
    /// Stacks past the first, to lie beside the item.
    pub past: Vec<ItemStack>,
}

impl Remainder {
    pub fn of(host: &dyn crate::platform::Host, left: Option<ItemStack>) -> Remainder {
        let Some(s) = left else {
            return Remainder {
                kept: None,
                past: Vec::new(),
            };
        };
        let max = u32::from(limit(host, &id(host, &s)));
        let count = s.count();
        let mut kept = s.clone();
        let _ = kept.set_count(count.min(max));
        let mut past = Vec::new();
        let mut n = kept.count();
        while n < count {
            let mut p = s.clone();
            let _ = p.set_count((count - n).min(max));
            past.push(p);
            n += max;
        }
        Remainder {
            kept: Some(kept),
            past,
        }
    }
}

/// An item entity as the machines see it.
pub struct Dropped {
    pub entity: EntityRef,
    pub item: ItemEntityRef,
    pub stack: ItemStack,
    pub at: [f64; 3],
    pub velocity: [f64; 3],
}

impl Dropped {
    /// Its id (the network id progress is kept by).
    pub fn id(&self) -> u32 {
        self.entity.id()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::{Identifier, prelude::ItemsHost, testing::FakeHost};

    #[test]
    fn an_item_past_its_stack_limit_keeps_one_stack_and_the_rest_lies_beside_it() {
        let mut host = FakeHost::new();
        let snowball = Identifier::parse("minecraft:snowball").unwrap();
        let diamond = Identifier::parse("minecraft:diamond").unwrap();
        host.registries
            .resolve_items([snowball.clone(), diamond.clone()])
            .unwrap();
        host.registries.item_component(
            "minecraft:snowball",
            "minecraft:max_stack_size",
            Tag::Int(16),
        );
        let snowball = host.item_key(&snowball).unwrap();
        let diamond = host.item_key(&diamond).unwrap();
        let stack = |key, n| ItemStack::new(key, n).unwrap();
        let split = |left: Option<ItemStack>| {
            let rest = Remainder::of(&host, left);
            (
                rest.kept.as_ref().map(ItemStack::count),
                rest.past.iter().map(ItemStack::count).collect::<Vec<_>>(),
            )
        };
        // One stack left, or less, or nothing: it goes back as it is.
        assert_eq!(split(Some(stack(snowball, 16))), (Some(16), vec![]));
        assert_eq!(split(Some(stack(snowball, 7))), (Some(7), vec![]));
        assert_eq!(split(None), (None, vec![]));
        // 64 snowballs after a basin took 16: one stack stays in the item, the rest beside it.
        assert_eq!(split(Some(stack(snowball, 48))), (Some(16), vec![16, 16]));
        assert_eq!(
            split(Some(stack(snowball, 63))),
            (Some(16), vec![16, 16, 15])
        );
        assert_eq!(split(Some(stack(snowball, 17))), (Some(16), vec![1]));
        // An item without a limit given stacks to 64.
        assert_eq!(split(Some(stack(diamond, 100))), (Some(64), vec![36]));
    }
}
