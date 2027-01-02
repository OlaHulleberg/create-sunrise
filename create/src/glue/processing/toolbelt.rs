//! Toolboxes worn as a tool belt (`ToolboxHandler`, `ToolboxHandlerClient`, `RadialToolboxMenu`,
//! `ToolboxEquipPacket`, `ToolboxDisposeAllPacket`, `ToolboxBlockEntity.tickPlayers`), and a
//! toolbox keeping its contents as an item (`ToolboxBlock.attack`, `getCloneItemStack`, its loot's
//! `copy_components` of `TOOLBOX_INVENTORY`, `setPlacedBy`).
//!
//! Holding the tool belt key (left Alt) opens the radial menu over the nearest eight toolboxes in
//! reach (10 blocks): with one, its eight compartments in a ring; with more, the toolboxes first
//! (right-click goes back to them). Choosing a compartment equips it in the selected hotbar slot:
//! what was there goes back to a toolbox or the inventory, and the slot is kept at half a stack
//! from the compartment while the toolbox is in reach (`tickPlayers`). The centre unequips the
//! slot (its items back to the toolbox), or out of reach stops tracking it; the right-hand button
//! returns the inventory to the toolbox (or every toolbox near). The hotbar shows which slots are
//! equipped, lit while their toolbox is in reach. The equipped slots are kept on the player
//! (`CreateToolboxData` in their persistent data) and sent to their client when they change.
//!
//! A compartment's item kind (`ToolboxInventory.filters`) is the first stack put into it, kept
//! in the toolbox's saved data (and on its item) once set, and what shares it is Create's
//! (`canItemsShareCompartment`: the same item and components, tools however worn, any belt
//! connectors). Each toolbox has its `UniqueId`, kept with it and on its item, by which the menu
//! orders the nearest eight. A left click picks a toolbox up with its contents into the
//! inventory; broken by a player, an explosion or a machine of the port's, its drop keeps them.
//! While a toolbox's menu is open, a slot it would refill or take from is let go instead
//! (`isOpenInContainer`), and out of creative the pick-block key equips an item a toolbox in reach
//! holds (`onPickItem`, from a block or an entity).
//!
//! The loot table copies the saved container slots, compartment kinds and id to the item.
//! `pre_remove_side_effects` suppresses the container's separate spill: breaking keeps the
//! contents only in the toolbox item, and replacement without drops loses them as in Create.

use super::super::net;
use super::super::packages::body::with_count;
use super::super::server::ServerLevel;
use crate::glue::clients::PerClient;
use crate::glue::config;
use crate::glue::items::filters as item_filters;
use crate::glue::logistics::items::{max_stack, max_stack_or};
use crate::glue::logistics::names;
use crate::glue::names::Named as _;
use crate::glue::owned::LevelLists as _;
use crate::glue::owned::OwnedEquipment as _;
use crate::glue::owned::OwnedInventory as _;
use crate::platform::{
    BlockEntityRef, BlockSide, ClientHost, Compound, DrawContext, Flow, Host, HostTransaction,
    ItemKey, ItemResource, ItemStack, Overanswered, PlayerRef, ResourceHandler, RootCommitJournal,
    ServerHost, SnapshotJournal as _, Tag, Text, TransactionContext, TransactionError,
};
use create_engine::toolbox::{self as tb, STACKS_PER_COMPARTMENT};
use create_engine::{Block, dye};
use std::cell::RefCell;
use std::collections::HashMap;

pub(crate) const CHANNEL: &str = "create:toolbelt";
/// The player's persistent data key (`CreateToolboxData`).
const DATA: &str = "CreateToolboxData";
/// The toolbox item's custom data key for its contents (`TOOLBOX_INVENTORY`).
const ITEM_KEY: &str = "create:toolbox_inventory";
/// The toolbox's id on its item (`TOOLBOX_UUID`); the block entity saves it as `UniqueId`.
pub(crate) const UUID_KEY: &str = "create:toolbox_uuid";
const COMPARTMENTS: usize = 8;
const MOD: &str = "create";
pub(crate) const KEY: &str = "toolbelt";

/// Each compartment's kind (`ToolboxInventory.filters`): the first stack put into it, one of it,
/// as its item NBT.
type Filters = [Option<Compound>; COMPARTMENTS];

fn is_toolbox(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    lv.info(pos).is_some_and(|(b, _)| dye::is_toolbox(b))
}

fn stored(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Vec<Option<ItemStack>> {
    crate::glue::logistics::items::slots(lv, pos, tb::STORED as u32)
        .unwrap_or_else(|| vec![None; tb::STORED])
}

/// Whether a compartment, its first slot `first`, holds an item the game doesn't know: packing it
/// would erase that one.
fn holds_unknown(host: &dyn Host, entity: BlockEntityRef, first: usize) -> bool {
    (first..first + STACKS_PER_COMPARTMENT)
        .any(|i| super::stacks::holds_unknown(host, entity, i as u32))
}

/// What the compartment rule reads: an item's id, a stack's size and its item's durability.
trait ItemFacts {
    fn id(&self, item: ItemKey) -> Option<String>;
    fn limits(&self, stack: &ItemStack) -> (u32, u32);
}

impl ItemFacts for &dyn Host {
    fn id(&self, item: ItemKey) -> Option<String> {
        Some(item.name(*self))
    }
    fn limits(&self, stack: &ItemStack) -> (u32, u32) {
        (
            max_stack(*self, stack),
            self.max_damage(stack.item()).unwrap_or(0),
        )
    }
}

/// What the item table read at the last data load knows, for the hook given no `Host`.
struct Known;

impl ItemFacts for Known {
    fn id(&self, item: ItemKey) -> Option<String> {
        super::stacks::known_id(item)
    }
    fn limits(&self, stack: &ItemStack) -> (u32, u32) {
        let (max, damage) = super::stacks::known_limits(stack.item()).unwrap_or((64, 0));
        (max_stack_or(stack, || Some(max)), damage)
    }
}

/// `ToolboxInventory.canItemsShareCompartment`: two unstackable damageable items of one kind
/// (tools worn differently), any two belt connectors, else the same item with the same
/// components.
fn same_kind(host: &dyn crate::platform::Host, a: &ItemStack, b: &ItemStack) -> bool {
    share(&host, a, b)
}

fn share(facts: &impl ItemFacts, a: &ItemStack, b: &ItemStack) -> bool {
    let unstackable_tool = |s: &ItemStack| {
        let (stack, damage) = facts.limits(s);
        stack <= 1 && damage > 0
    };
    if unstackable_tool(a) && unstackable_tool(b) {
        return a.item() == b.item();
    }
    let connector = |s: &ItemStack| facts.id(s.item()).as_deref() == Some("create:belt_connector");
    if connector(a) && connector(b) {
        return true;
    }
    a.is_stackable_with(b)
}

/// `ToolboxInventory.isItemValid` for slot `slot`: no stack that can't go inside an item (a
/// shulker box, `canFitInsideContainerItems`), and in a compartment with a kind only what
/// shares it. The kind is the kept one, else what the compartment holds.
fn admits(
    facts: &impl ItemFacts,
    kind: Option<ItemStack>,
    held: impl FnMut(usize) -> Option<ItemStack>,
    slot: usize,
    stack: &ItemStack,
) -> bool {
    if slot >= tb::STORED
        || !facts
            .id(stack.item())
            .is_some_and(|id| tb::fits_inside_container_items(&id, &config::told()))
    {
        return false;
    }
    let c = slot / STACKS_PER_COMPARTMENT;
    let first = c * STACKS_PER_COMPARTMENT;
    kind.or_else(|| (first..first + STACKS_PER_COMPARTMENT).find_map(held))
        .is_none_or(|kind| share(facts, &kind, stack))
}

/// A kept kind as a stack, from its item NBT, without a `Host`.
fn known_kind(kind: &Compound) -> Option<ItemStack> {
    let Some(Tag::String(id)) = kind.get(&"id".into()) else {
        return None;
    };
    let mut stack = super::stacks::known_stack(&id.to_string().ok()?, 1)?;
    if let Some(Tag::Compound(components)) = kind.get(&"components".into()) {
        stack.set_components(components.clone()).ok()?;
    }
    Some(stack)
}

/// `Container.canPlaceItem` of a toolbox's slots (`ToolboxInventory.isItemValid`), for hoppers,
/// droppers and the game's own inserts.
pub(crate) fn can_place_item(
    entity: &crate::platform::ModBlockEntity,
    slot: usize,
    stack: &ItemStack,
) -> bool {
    let kinds = read_kinds(entity.nbt.get(&"Compartments".into()));
    let kind = kinds
        .get(slot / STACKS_PER_COMPARTMENT)
        .and_then(|k| known_kind(k.as_ref()?));
    admits(
        &Known,
        kind,
        |i| entity.items.get(i).cloned().flatten(),
        slot,
        stack,
    )
}

/// A kind from a stack: one of it, as NBT.
fn kind_of(host: &dyn crate::platform::Host, s: &ItemStack) -> Option<Compound> {
    super::super::packages::body::with_count(s, 1)?.to_nbt(host)
}

fn write_kinds(f: &Filters) -> Tag {
    Tag::List(
        f.iter()
            .map(|k| Tag::Compound(k.clone().unwrap_or_default()))
            .collect(),
    )
}

fn read_kinds(t: Option<&Tag>) -> Filters {
    let mut f: Filters = Default::default();
    if let Some(Tag::List(l)) = t {
        for (i, t) in l.iter().take(COMPARTMENTS).enumerate() {
            if let Tag::Compound(kind) = t
                && !kind.is_empty()
            {
                f[i] = Some(kind.clone());
            }
        }
    }
    f
}

/// A `UUID` as Java's codec writes it: four ints, most significant first.
fn uuid_tag(u: u128) -> Tag {
    Tag::IntArray((0..4).map(|i| (u >> (96 - 32 * i)) as u32 as i32).collect())
}

fn read_uuid(t: Option<&Tag>) -> Option<u128> {
    let Some(Tag::IntArray(v)) = t else {
        return None;
    };
    (v.len() == 4).then(|| v.iter().fold(0u128, |a, w| a << 32 | u128::from(*w as u32)))
}

/// `UUID.compareTo`: the most significant half, then the least, each as a signed long.
fn uuid_order(u: u128) -> (i64, i64) {
    ((u >> 64) as u64 as i64, u as u64 as i64)
}

/// The toolbox's id, made (`UUID.randomUUID`, from the level's random) for one that has none.
fn uuid(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> u128 {
    let entity = lv.host.block_entity(lv.level, pos);
    if let Some(u) = entity
        .and_then(|entity| entity.data(&*lv.host))
        .and_then(|data| read_uuid(data.get(&"UniqueId".into())))
    {
        return u;
    }

    let words = lv
        .level
        .with_random(&mut *lv.host, |r| {
            [r.next_int(), r.next_int(), r.next_int(), r.next_int()]
        })
        .unwrap_or([pos[0], pos[1], pos[2], lv.game_time() as i32]);
    // Version 4, variant 2, as `randomUUID`.
    let mut u = words
        .iter()
        .fold(0u128, |a, w| a << 32 | u128::from(*w as u32));
    u = (u & !(0xF << 76)) | (0x4 << 76);
    u = (u & !(0x3 << 62)) | (0x2 << 62);
    if let Some(entity) = entity {
        let _ = entity.merge_data(
            &mut *lv.host,
            Compound::from([("UniqueId".into(), uuid_tag(u))]),
        );
    }
    u
}

fn saved_kinds(host: &dyn Host, entity: BlockEntityRef) -> Filters {
    read_kinds(
        entity
            .data(host)
            .as_ref()
            .and_then(|data| data.get(&"Compartments".into())),
    )
}

/// Fill only unset kinds. Emptying a compartment does not clear its kind.
fn seed_kinds(host: &dyn Host, kinds: &mut Filters, slots: &[Option<ItemStack>]) -> bool {
    let mut changed = false;
    for (filter, stacks) in kinds.iter_mut().zip(slots.chunks(STACKS_PER_COMPARTMENT)) {
        if filter.is_none()
            && let Some(first) = stacks.iter().flatten().next()
        {
            *filter = kind_of(host, first);
            changed |= filter.is_some();
        }
    }
    changed
}

/// Use occupied slots as a read-only fallback for writes the pin does not notify us about.
fn filters(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Filters {
    let Some(entity) = lv.host.block_entity(lv.level, pos) else {
        return Filters::default();
    };
    let mut kinds = saved_kinds(&*lv.host, entity);
    seed_kinds(&*lv.host, &mut kinds, &stored(lv, pos));
    kinds
}

/// A backing-container notification tells us the slots are already written (e.g. a menu click).
/// Raw storage writes do not all send this notice; toolbox-owned writes seed their kind directly.
pub(crate) fn contents_changed(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let Some(entity) = lv.host.block_entity(lv.level, pos) else {
        return;
    };
    let mut kinds = saved_kinds(&*lv.host, entity);
    // `merge_data` can notify again; the saved kinds are already present by then.
    if seed_kinds(&*lv.host, &mut kinds, &stored(lv, pos)) {
        let _ = entity.merge_data(
            &mut *lv.host,
            Compound::from([("Compartments".into(), write_kinds(&kinds))]),
        );
    }
}

/// The kept kind of the compartment slot `slot` of the toolbox at `pos` is in.
fn saved_kind(lv: &ServerLevel<'_>, pos: [i32; 3], slot: usize) -> Option<ItemStack> {
    let entity = lv.host.block_entity(lv.level, pos)?;
    let kinds = saved_kinds(&*lv.host, entity);
    filter_stack(lv, kinds.get(slot / STACKS_PER_COMPARTMENT)?)
}

fn filter_stack(lv: &ServerLevel<'_>, f: &Option<Compound>) -> Option<ItemStack> {
    ItemStack::from_nbt(&*lv.host, f.as_ref()?)
}

/// `settle`'s packing: a compartment's stacks (`max` to one) to the front, full ones first.
pub(crate) fn pack(stacks: &mut [Option<ItemStack>], max: u32) {
    let Some(sample) = stacks.iter().flatten().next().cloned() else {
        return;
    };
    if max == 1 {
        stacks.sort_by_key(Option::is_none);
    } else {
        let mut total: u32 = stacks.iter().flatten().map(ItemStack::count).sum();
        for s in stacks {
            let n = total.min(max);
            total -= n;
            *s = with_count(&sample, n);
        }
    }
}

fn packed(lv: &ServerLevel<'_>, mut stacks: Vec<Option<ItemStack>>) -> Vec<Option<ItemStack>> {
    if let Some(max) = stacks
        .iter()
        .flatten()
        .next()
        .map(|s| max_stack(&*lv.host, s))
    {
        pack(&mut stacks, max);
    }
    stacks
}

/// `settle`: a compartment's stacks packed to the front, full ones first; false when the
/// toolbox didn't take them.
#[must_use]
fn settle(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    c: usize,
    stacks: Vec<Option<ItemStack>>,
) -> bool {
    let Some(entity) = lv.host.block_entity(lv.level, pos) else {
        return false;
    };
    let stacks = packed(lv, stacks);
    let sample = stacks.iter().flatten().next().cloned();
    let first = c * STACKS_PER_COMPARTMENT;
    if holds_unknown(&*lv.host, entity, first) {
        return false;
    }
    let mut kinds = saved_kinds(&*lv.host, entity);
    let seed = kinds[c].is_none()
        && sample
            // When a transfer empties previously unnotified slots, retain their kind.
            .or_else(|| (first..first + STACKS_PER_COMPARTMENT).find_map(|i| lv.slot(pos, i)))
            .and_then(|stack| kind_of(&*lv.host, &stack))
            .is_some_and(|kind| {
                kinds[c] = Some(kind);
                true
            });
    lv.host
        .transaction(|host, tx| {
            for (i, stack) in stacks.into_iter().enumerate() {
                entity
                    .set_item_slot(host, tx, (first + i) as u32, stack)
                    .map_err(|_| ())?;
            }
            if seed {
                entity
                    .merge_data(
                        host,
                        Compound::from([("Compartments".into(), write_kinds(&kinds))]),
                    )
                    .map_err(|_| ())?;
            }
            Ok::<(), ()>(())
        })
        .is_ok()
}

/// `ToolboxBlockEntity.registerCapabilities`: the toolbox's `ToolboxInventory`, for hoppers,
/// pipes and other mods, ahead of the game's plain slots.
pub(crate) fn provide_items(
    _level: &dyn crate::platform::LevelHost,
    side: BlockSide,
    state: crate::platform::BlockState,
    _entity: crate::platform::BlockEntityRef,
    offer: &mut crate::platform::BlockCapabilityOffer<'_, dyn ResourceHandler<ItemResource>>,
) {
    let toolbox = super::super::states::id(state)
        .and_then(|id| {
            super::super::world::with_world(|w| w.table.get(id).map(|(b, _)| b)).flatten()
        })
        .is_some_and(dye::is_toolbox);
    let dimension =
        super::super::world::level_of(side.level).and_then(super::super::world::level_id);
    if let (true, Some(dimension)) = (toolbox, dimension) {
        offer.offer(|| {
            Box::new(ToolboxItems {
                dimension,
                pos: side.pos,
            })
        });
    }
}

struct ToolboxItems {
    dimension: String,
    pos: [i32; 3],
}

impl ToolboxItems {
    fn level<'a>(&'a self, host: &'a mut dyn ServerHost) -> Option<ServerLevel<'a>> {
        ServerLevel::new(host, &self.dimension)
    }

    /// `ToolboxInventory.isItemValid`.
    fn accepts(&self, lv: &ServerLevel<'_>, index: usize, stack: &ItemStack) -> bool {
        let host: &dyn Host = &*lv.host;
        let kind = saved_kind(lv, self.pos, index);
        admits(&host, kind, |i| lv.slot(self.pos, i), index, stack)
    }

    /// Compartment `c` written as `stacks`, packed (`onContentsChanged` → `settle`); a
    /// compartment with no kind yet takes `moved`'s (`insertItem`, `setStackInSlot`). These
    /// writes fire no `contents_changed`, so the kind is kept here. They are the block entity's,
    /// in a transaction nested in the caller's, so its abort puts them back; clients are sent
    /// the toolbox when the outermost transaction commits.
    fn write(
        &self,
        lv: &mut ServerLevel<'_>,
        c: usize,
        stacks: Vec<Option<ItemStack>>,
        moved: &ItemStack,
    ) -> bool {
        let Some(entity) = lv.host.block_entity(lv.level, self.pos) else {
            return false;
        };
        let stacks = packed(lv, stacks);
        let first = c * STACKS_PER_COMPARTMENT;
        if holds_unknown(&*lv.host, entity, first) {
            return false;
        }
        let mut kinds = saved_kinds(&*lv.host, entity);
        let seed = kinds[c].is_none()
            && kind_of(&*lv.host, moved).is_some_and(|kind| {
                kinds[c] = Some(kind);
                true
            });
        lv.host
            .transaction(|host, tx| {
                for (i, stack) in stacks.into_iter().enumerate() {
                    entity
                        .set_item_slot(host, tx, (first + i) as u32, stack)
                        .map_err(|_| ())?;
                }
                if seed {
                    entity
                        .merge_data_quiet(
                            host,
                            Compound::from([("Compartments".into(), write_kinds(&kinds))]),
                        )
                        .map_err(|_| ())?;
                }
                // `notifyUpdate` (`ToolboxInventory.onContentsChanged`), once the outermost
                // transaction commits.
                RootCommitJournal::new(move |host: &mut dyn ServerHost| {
                    let _ = entity.sync(host);
                })
                .update_snapshots(host, tx)
                .map_err(|_| ())?;
                Ok::<(), ()>(())
            })
            .is_ok()
    }
}

impl ResourceHandler<ItemResource> for ToolboxItems {
    fn size(&self, _host: &mut dyn ServerHost) -> usize {
        tb::STORED
    }
    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemResource> {
        let lv = self.level(host)?;
        lv.slot(self.pos, index).map(|s| ItemResource::of(&s))
    }
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        self.level(host)
            .and_then(|lv| lv.slot(self.pos, index))
            .map_or(0, |s| s.count())
    }
    /// `ItemStackHandler.getStackLimit`: the slot's 64, or the item's own stack size if less.
    fn capacity(
        &self,
        host: &mut dyn ServerHost,
        index: usize,
        resource: Option<&ItemResource>,
    ) -> u32 {
        match (self.level(host), resource) {
            (Some(lv), Some(r)) if index < tb::STORED => max_stack(&*lv.host, r.as_stack()).min(64),
            (Some(_), None) if index < tb::STORED => 64,
            _ => 0,
        }
    }
    fn is_valid(&self, host: &mut dyn ServerHost, index: usize, resource: &ItemResource) -> bool {
        self.level(host)
            .is_some_and(|lv| self.accepts(&lv, index, resource.as_stack()))
    }
    /// `ToolboxInventory.insertItem` (`ItemStackHandler.insertItem`).
    fn insert_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        if !host.transaction_matches(Some(tx)) {
            return Err(TransactionError::InvalidContext);
        }
        let Some(mut lv) = self.level(host) else {
            return Ok(0);
        };
        if amount == 0 || !self.accepts(&lv, index, resource.as_stack()) {
            return Ok(0);
        }
        let c = index / STACKS_PER_COMPARTMENT;
        let mut stacks = compartment(&lv, self.pos, c);
        let held = &mut stacks[index % STACKS_PER_COMPARTMENT];
        if held.as_ref().is_some_and(|h| !resource.matches(h)) {
            return Ok(0);
        }
        let have = held.as_ref().map_or(0, ItemStack::count);
        let limit = max_stack(&*lv.host, resource.as_stack()).min(64);
        let n = amount.min(limit.saturating_sub(have));
        if n == 0 {
            return Ok(0);
        }
        *held = resource.to_stack(have + n);
        Ok(if self.write(&mut lv, c, stacks, resource.as_stack()) {
            n
        } else {
            0
        })
    }
    /// `ItemStackHandler.extractItem`.
    fn extract_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        if !host.transaction_matches(Some(tx)) {
            return Err(TransactionError::InvalidContext);
        }
        let Some(mut lv) = self.level(host) else {
            return Ok(0);
        };
        if index >= tb::STORED {
            return Ok(0);
        }
        let c = index / STACKS_PER_COMPARTMENT;
        let mut stacks = compartment(&lv, self.pos, c);
        let slot = &mut stacks[index % STACKS_PER_COMPARTMENT];
        let Some(held) = slot.take() else {
            return Ok(0);
        };
        if !resource.matches(&held) {
            return Ok(0);
        }
        let n = amount.min(held.count());
        if n == 0 {
            return Ok(0);
        }
        *slot = held.clone().shrink(n);
        Ok(if self.write(&mut lv, c, stacks, &held) {
            n
        } else {
            0
        })
    }
}

fn compartment(lv: &ServerLevel<'_>, pos: [i32; 3], c: usize) -> Vec<Option<ItemStack>> {
    let all = stored(lv, pos);
    all[c * STACKS_PER_COMPARTMENT..(c + 1) * STACKS_PER_COMPARTMENT].to_vec()
}

/// `takeFromCompartment`: up to `amount` from the back of compartment `c`.
fn take(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    c: usize,
    amount: u32,
    simulate: bool,
) -> Option<ItemStack> {
    if amount == 0 {
        return None;
    }
    let mut stacks = compartment(lv, pos, c);
    let mut remaining = amount;
    let mut last = None;
    for s in stacks.iter_mut().rev() {
        let Some(st) = s.as_mut() else { continue };
        let n = st.count().min(remaining);
        remaining -= n;
        last = Some(st.clone());
        if n == st.count() {
            *s = None;
        } else {
            let _ = st.set_count(st.count() - n);
        }
        if remaining == 0 {
            break;
        }
    }
    let got = amount - remaining;
    if got == 0 {
        return None;
    }
    if !simulate && !settle(lv, pos, c, stacks) {
        return None;
    }
    let mut out = last?;
    let _ = out.set_count(got);
    Some(out)
}

/// `distributeToCompartment`: `stack` into compartment `c` (of its kind); what is left.
fn distribute(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    c: usize,
    stack: ItemStack,
    simulate: bool,
) -> Option<ItemStack> {
    let f = filters(lv, pos);
    let Some(kind) = filter_stack(lv, &f[c]) else {
        return Some(stack);
    };
    if !same_kind(&*lv.host, &kind, &stack) {
        return Some(stack);
    }
    let max = max_stack(&*lv.host, &stack);
    let mut stacks = compartment(lv, pos, c);
    let mut left = stack.count();
    for s in stacks.iter_mut() {
        if left == 0 {
            break;
        }
        match s {
            None => {
                let n = left.min(max);
                let mut x = stack.clone();
                let _ = x.set_count(n);
                *s = Some(x);
                left -= n;
            }
            Some(st) if st.is_stackable_with(&stack) && st.count() < max => {
                let n = left.min(max - st.count());
                let _ = st.set_count(st.count() + n);
                left -= n;
            }
            _ => {}
        }
    }
    if !simulate && left != stack.count() && !settle(lv, pos, c, stacks) {
        return Some(stack);
    }
    (left > 0).then(|| {
        let mut r = stack;
        let _ = r.set_count(left);
        r
    })
}

/// `inLimitedMode` + `insertItemStacked`: `stack` into the compartments of its kind (those with
/// one); what is left.
fn insert_limited(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    stack: ItemStack,
    simulate: bool,
) -> Option<ItemStack> {
    let f = filters(lv, pos);
    let mut left = Some(stack);
    for (c, kind) in f.iter().enumerate() {
        let Some(s) = left.take() else { break };
        if filter_stack(lv, kind).is_none_or(|k| !same_kind(&*lv.host, &k, &s)) {
            left = Some(s);
            continue;
        }
        left = distribute(lv, pos, c, s, simulate);
    }
    left
}

/// `f` in one transaction: what it wrote to toolboxes and inventories stays only if it says so.
fn together(lv: &mut ServerLevel<'_>, f: impl FnOnce(&mut ServerLevel<'_>) -> bool) -> bool {
    let (level, dim, dimension) = (lv.level, lv.dim, lv.dimension);
    lv.host
        .transaction(|host, _| {
            let mut lv = ServerLevel {
                host,
                level,
                dim,
                dimension,
            };
            if f(&mut lv) { Ok(()) } else { Err(()) }
        })
        .is_ok()
}

/// Moves `amount` of `stack`, which is in inventory `slot`, into a compartment store: `put` puts
/// them in and returns what is left. Both change or neither does.
fn deposit(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    slot: usize,
    stack: &ItemStack,
    amount: u32,
    put: impl FnOnce(&mut ServerLevel<'_>, ItemStack) -> Option<ItemStack>,
) {
    let Some(moved) = with_count(stack, amount) else {
        return;
    };
    together(lv, |lv| {
        let left = put(lv, moved).map_or(0, |l| l.count());
        left < amount
            && player
                .set_inventory_slot(
                    lv.host,
                    slot as u32,
                    with_count(stack, stack.count() - amount + left),
                )
                .is_ok()
    });
}

/// Takes up to `amount` out of compartment `c` onto `held`, what inventory `slot` holds. Both
/// change or neither does.
fn refill(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    slot: usize,
    held: Option<&ItemStack>,
    (pos, c): ([i32; 3], usize),
    amount: u32,
) {
    together(lv, |lv| {
        let Some(got) = take(lv, pos, c, amount, false) else {
            return false;
        };
        let count = held.map_or(0, ItemStack::count) + got.count();
        player
            .set_inventory_slot(
                lv.host,
                slot as u32,
                with_count(held.unwrap_or(&got), count),
            )
            .is_ok()
    });
}

// ---------------------------------------------------------------------------------------------
// The equipped slots

/// `CreateToolboxData`: hotbar slot -> (toolbox, compartment).
fn equipped(host: &dyn ServerHost, player: PlayerRef) -> Vec<(usize, [i32; 3], usize)> {
    let Some(data) = player.persistent_data(host) else {
        return Vec::new();
    };
    let Some(Tag::Compound(c)) = data.get(&DATA.into()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for hotbar in 0..9usize {
        let Some(Tag::Compound(e)) = c.get(&hotbar.to_string().as_str().into()) else {
            continue;
        };
        let (Some(Tag::IntArray(p)), Some(Tag::Int(slot))) =
            (e.get(&"Pos".into()), e.get(&"Slot".into()))
        else {
            continue;
        };
        if p.len() == 3 {
            out.push((hotbar, [p[0], p[1], p[2]], (*slot).max(0) as usize));
        }
    }
    out
}

fn set_equipped(host: &mut dyn ServerHost, player: PlayerRef, list: &[(usize, [i32; 3], usize)]) {
    let mut c = Compound::new();
    for (hotbar, pos, slot) in list {
        let mut e = Compound::new();
        e.insert("Slot".into(), Tag::Int(*slot as i32));
        e.insert("Pos".into(), Tag::IntArray(pos.to_vec()));
        c.insert(hotbar.to_string().as_str().into(), Tag::Compound(e));
    }
    let value = (!c.is_empty()).then_some(Tag::Compound(c));
    let _ = player.set_persistent_data_key(host, &DATA.into(), value.as_ref());
}

/// `syncData`: the equipped slots to the player's client.
fn sync(host: &mut dyn ServerHost, player: PlayerRef) {
    let list = equipped(&*host, player);
    let mut out = vec![0u8, list.len() as u8];
    for (hotbar, pos, slot) in list {
        out.push(hotbar as u8);
        for v in pos {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.push(slot as u8);
    }
    net::send_to_player(host, player, CHANNEL, &out);
}

fn hotbar_stack(host: &dyn ServerHost, player: PlayerRef, slot: usize) -> Option<ItemStack> {
    player
        .inventory_slots(host)
        .unwrap_or_default()
        .into_iter()
        .find(|(s, _)| *s as usize == slot)
        .map(|(_, st)| st)
}

fn position(host: &dyn ServerHost, player: PlayerRef) -> [f64; 3] {
    player.entity().position(host).unwrap_or([0.0; 3])
}

fn level_of<'a>(
    host: &'a mut dyn ServerHost,
    player: PlayerRef,
    dimension: &'a mut String,
) -> Option<ServerLevel<'a>> {
    *dimension = player.dimension(&*host)?.to_string();
    ServerLevel::new(host, dimension)
}

/// `ToolboxHandler.unequip`: the hotbar slot stops being equipped; unless `keep` (or out of
/// reach), what it holds goes back into its compartment.
fn unequip(lv: &mut ServerLevel<'_>, player: PlayerRef, hotbar: usize, keep: bool) {
    let mut list = equipped(&*lv.host, player);
    let Some(i) = list.iter().position(|e| e.0 == hotbar) else {
        return;
    };
    let (_, pos, slot) = list.remove(i);
    let in_range = tb::in_range(
        position(&*lv.host, player),
        pos,
        config::rules().toolbox_range,
    );
    if !keep
        && in_range
        && is_toolbox(lv, pos)
        && let Some(stack) = hotbar_stack(&*lv.host, player, hotbar)
    {
        deposit(lv, player, hotbar, &stack, stack.count(), |lv, s| {
            distribute(lv, pos, slot, s, false)
        });
    }
    set_equipped(lv.host, player, &list);
}

/// `ToolboxEquipPacket.handle`: equip compartment `slot` of the toolbox at `pos` in `hotbar`
/// (no toolbox: stop tracking; a slot out of 0..8: unequip only).
fn equip(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    pos: Option<[i32; 3]>,
    slot: i32,
    hotbar: usize,
) {
    let mut dimension = String::new();
    let Some(mut lv) = level_of(host, player, &mut dimension) else {
        return;
    };
    let Some(pos) = pos else {
        unequip(&mut lv, player, hotbar, false);
        sync(lv.host, player);
        return;
    };
    if !tb::in_range(
        position(&*lv.host, player),
        pos,
        config::rules().toolbox_range,
    ) || !is_toolbox(&lv, pos)
    {
        return;
    }
    unequip(&mut lv, player, hotbar, false);
    if !(0..COMPARTMENTS as i32).contains(&slot) {
        sync(lv.host, player);
        return;
    }
    let slot = slot as usize;
    let f = filters(&lv, pos);
    if let Some(stack) = hotbar_stack(&*lv.host, player, hotbar)
        && filter_stack(&lv, &f[slot]).is_none_or(|k| !same_kind(&*lv.host, &k, &stack))
    {
        // Back into the toolbox, else the main inventory (`ItemReturnInvWrapper`: not the
        // hotbar).
        let count = |s: &Option<ItemStack>| s.as_ref().map_or(0, ItemStack::count);
        let mut left = insert_limited(&mut lv, pos, stack.clone(), true);
        let mut moved = Vec::new();
        if let Some(rest) = left.take() {
            (moved, left) = inventory_plan(&lv, player, rest);
        }
        if count(&left) != stack.count() {
            // All of it or nothing: when one refuses, nothing moves and nothing is equipped.
            let rest = moved.iter().map(|m| m.2).sum::<u32>() + count(&left);
            let done = together(&mut lv, |lv| {
                count(&insert_limited(lv, pos, stack, false)) == rest
                    && moved
                        .into_iter()
                        .map(|(slot, written, _)| (slot, Some(written)))
                        .chain([(hotbar as u32, left)])
                        .all(|(slot, stack)| {
                            player.set_inventory_slot(lv.host, slot, stack).is_ok()
                        })
            });
            if !done {
                sync(lv.host, player);
                return;
            }
        }
    }
    let mut list = equipped(&*lv.host, player);
    list.retain(|e| e.0 != hotbar);
    list.push((hotbar, pos, slot));
    list.sort();
    set_equipped(lv.host, player, &list);
    sync(lv.host, player);
}

/// `insertItemStacked` into the main inventory (slots 9..35): stacks of it first, then empty
/// slots. The writes it takes (slot, the stack to write, how many items it adds) and what is
/// left; nothing is written.
fn inventory_plan(
    lv: &ServerLevel<'_>,
    player: PlayerRef,
    stack: ItemStack,
) -> (Vec<(u32, ItemStack, u32)>, Option<ItemStack>) {
    let inv = player.inventory_slots(&*lv.host).unwrap_or_default();
    let max = max_stack(&*lv.host, &stack);
    let mut left = stack.count();
    let mut writes: Vec<(u32, ItemStack, u32)> = Vec::new();
    for (slot, st) in &inv {
        if left == 0
            || !(9..36).contains(slot)
            || !st.is_stackable_with(&stack)
            || st.count() >= max
        {
            continue;
        }
        let n = left.min(max - st.count());
        let mut x = st.clone();
        let _ = x.set_count(st.count() + n);
        writes.push((*slot, x, n));
        left -= n;
    }
    for slot in 9..36u32 {
        if left == 0 {
            break;
        }
        if inv.iter().any(|(s, _)| *s == slot) {
            continue;
        }
        let n = left.min(max);
        let mut x = stack.clone();
        let _ = x.set_count(n);
        writes.push((slot, x, n));
        left -= n;
    }
    let rest = (left > 0).then(|| {
        let mut r = stack;
        let _ = r.set_count(left);
        r
    });
    (writes, rest)
}

/// `ToolboxDisposeAllPacket.handle`: the inventory goes into the toolbox at `pos`, its slots
/// equipped from it let go (their items kept).
fn dispose_all(host: &mut dyn ServerHost, player: PlayerRef, pos: [i32; 3]) {
    let mut dimension = String::new();
    let Some(mut lv) = level_of(host, player, &mut dimension) else {
        return;
    };
    if !tb::in_range(
        position(&*lv.host, player),
        pos,
        config::rules().toolbox_range,
    ) || !is_toolbox(&lv, pos)
    {
        return;
    }
    let mut changed = false;
    for i in 0..36usize {
        if equipped(&*lv.host, player)
            .iter()
            .any(|e| e.0 == i && e.1 == pos)
        {
            unequip(&mut lv, player, i, true);
            changed = true;
        }
        let Some(stack) = hotbar_stack(&*lv.host, player, i) else {
            continue;
        };
        deposit(&mut lv, player, i, &stack, stack.count(), |lv, s| {
            insert_limited(lv, pos, s, false)
        });
    }
    if changed {
        sync(lv.host, player);
    }
}

thread_local! {
    /// How many items each player was last sent in their equipped hotbar slots.
    static TOLD: RefCell<HashMap<(u128, usize), u32>> = RefCell::default();
}

/// The players have just been sent their inventories.
pub(crate) fn inventories_sent(host: &dyn ServerHost) {
    OPENED.with_borrow_mut(std::collections::HashSet::clear);
    let mut told = HashMap::new();
    for player in host.players().server_players() {
        for (hotbar, ..) in equipped(host, player) {
            let count = hotbar_stack(host, player, hotbar).map_or(0, |s| s.count());
            told.insert((player.uuid(), hotbar), count);
        }
    }
    TOLD.set(told);
}

/// `player`'s equipped slots whose toolbox is gone stop (`entityTick`'s check), and the others are
/// kept at half a stack from their compartment while in reach (`tickPlayers`).
pub(crate) fn player_tick(host: &mut dyn ServerHost, player: PlayerRef) {
    if !super::super::world::running() {
        return;
    }
    let list = equipped(&*host, player);
    if list.is_empty() {
        return;
    }
    let mut dimension = String::new();
    let Some(mut lv) = level_of(host, player, &mut dimension) else {
        return;
    };
    let at = position(&*lv.host, player);
    let mut drop = Vec::new();
    let mut unequipped = Vec::new();
    for (hotbar, pos, slot) in list {
        if !lv.is_loaded(pos) {
            continue;
        }
        if !is_toolbox(&lv, pos) {
            drop.push(hotbar);
            continue;
        }
        let f = filters(&lv, pos);
        let kind = filter_stack(&lv, &f[slot]);
        let Some(kind) = kind else {
            drop.push(hotbar);
            continue;
        };
        if !tb::in_range(at, pos, config::rules().toolbox_range) {
            continue;
        }
        let stack = hotbar_stack(&*lv.host, player, hotbar);
        if stack
            .as_ref()
            .is_some_and(|s| !same_kind(&*lv.host, &kind, s))
        {
            drop.push(hotbar);
            continue;
        }
        let count = stack.as_ref().map_or(0, ItemStack::count);
        let target = tb::target_amount(max_stack(&*lv.host, &kind));
        // `isOpenInContainer`: with this toolbox's menu open, a slot that would change is let go
        // instead (its items back in the toolbox when it would refill, kept when it would give).
        let open = count != target && is_open(&lv, player, pos);
        if count < target && open && take(&mut lv, pos, slot, target - count, true).is_some() {
            unequipped.push((hotbar, false));
            continue;
        }
        if count > target && open {
            let mut extra = stack.clone().unwrap_or(kind.clone());
            let _ = extra.set_count(count - target);
            let left = distribute(&mut lv, pos, slot, extra, true);
            if left.map_or(0, |l| l.count()) < count - target {
                unequipped.push((hotbar, true));
                continue;
            }
        }
        if count == target {
            continue;
        }
        // A client takes an item off on its own when it places or drops one, and is sent the slot
        // only when it no longer holds what was sent last. So a write that would put that back
        // waits a tick, until the change itself was sent, as Create's comes after
        // `ServerPlayer.tick` sent it.
        let told = TOLD.with_borrow(|t| t.get(&(player.uuid(), hotbar)).copied());
        together(&mut lv, |lv| {
            if count < target {
                refill(
                    lv,
                    player,
                    hotbar,
                    stack.as_ref(),
                    (pos, slot),
                    target - count,
                );
            } else if let Some(stack) = &stack {
                deposit(lv, player, hotbar, stack, count - target, |lv, s| {
                    distribute(lv, pos, slot, s, false)
                });
            }
            let now = hotbar_stack(&*lv.host, player, hotbar).map_or(0, |s| s.count());
            told.is_some_and(|told| told != now)
        });
    }
    for (hotbar, keep) in &unequipped {
        unequip(&mut lv, player, *hotbar, *keep);
    }
    if !unequipped.is_empty() && drop.is_empty() {
        sync(lv.host, player);
    }
    if !drop.is_empty() {
        let list: Vec<_> = equipped(&*lv.host, player)
            .into_iter()
            .filter(|e| !drop.contains(&e.0))
            .collect();
        set_equipped(lv.host, player, &list);
        sync(lv.host, player);
    }
}

/// `ToolboxHandlerClient.onPickItem`, out of creative: what the block is picked as, or an entity's
/// picked item (`EntityRef::pick_result`; a package's box comes through `packages`).
pub(crate) fn pick_item(
    host: &mut dyn ServerHost,
    event: &mut crate::platform::PlayerPickItemEvent<'_>,
) -> Flow {
    let Some(player) = host.player(event.player) else {
        return Flow::Continue;
    };
    let result = if event.from_entity {
        let Ok(id) = u32::try_from(event.entity_id) else {
            return Flow::Continue;
        };
        let Some(level) = player.level(&*host) else {
            return Flow::Continue;
        };
        crate::platform::EntityRef::new(level.epoch(), id).pick_result(&*host)
    } else {
        let mut dimension = String::new();
        let Some(lv) = level_of(host, player, &mut dimension) else {
            return Flow::Continue;
        };
        player.clone_item_stack(&*lv.host, lv.level, event.pos, false)
    };
    let Some(result) = result else {
        return Flow::Continue;
    };
    if pick_from_toolboxes(host, player, &result) {
        Flow::Cancel
    } else {
        Flow::Continue
    }
}

/// `ToolboxHandlerClient.onPickItem`, out of creative: `result`, what the pick would give, found
/// as one of a compartment's (`ItemStack.matches`) in the nearest toolboxes, is equipped in the
/// selected slot instead of the game's pick. True when it was.
pub(crate) fn pick_from_toolboxes(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    result: &ItemStack,
) -> bool {
    if player.game_mode(&*host) == Some(crate::platform::GameMode::Creative) {
        return false;
    }
    let hotbar = player.selected_slot(&*host).unwrap_or(0);
    let mut dimension = String::new();
    let Some(mut lv) = level_of(host, player, &mut dimension) else {
        return false;
    };
    let at = position(&*lv.host, player);
    for pos in nearest(&lv, at) {
        for comp in 0..COMPARTMENTS {
            let Some(one) = take(&mut lv, pos, comp, 1, true) else {
                continue;
            };
            if one.is_stackable_with(result) {
                equip(lv.host, player, Some(pos), comp as i32, hotbar);
                return true;
            }
        }
    }
    false
}

/// `ToolboxBlockEntity.isOpenInContainer`: the player's open menu holds the toolbox's at `pos`.
fn is_open(lv: &ServerLevel<'_>, player: PlayerRef, pos: [i32; 3]) -> bool {
    let host: &dyn crate::platform::Host = &*lv.host;
    host.block_entity(lv.level, pos)
        .and_then(|e| e.viewers(host))
        .is_some_and(|v| v.contains(&player))
}

thread_local! {
    /// The players whose clients have their equipped slots, kept current by [`sync`].
    static SENT: PerClient<()> = PerClient::default();
}

/// Sends the equipped slots to a player who joined or came into another level.
pub(crate) fn player_entered_level(host: &mut dyn ServerHost, player: PlayerRef) {
    if SENT.with(|s| s.tell(player, &())) && !equipped(&*host, player).is_empty() {
        sync(host, player);
    }
}

/// The toolboxes within reach of the player, nearest first, at most eight
/// (`ToolboxHandler.getNearest`).
fn nearest(lv: &ServerLevel<'_>, at: [f64; 3]) -> Vec<[i32; 3]> {
    let range = config::rules().toolbox_range;
    // Nothing farther off than a client's farthest chunk.
    let r = range.min(32 * 16) + 1;
    let c = at.map(|v| v.floor() as i32);
    let (min, max) = (c.map(|v| v - r), c.map(|v| v + r + 1));
    let all = lv.level.block_entities(&*lv.host, min, max);
    let near = |p: &[i32; 3]| tb::in_range(at, *p, range) && is_toolbox(lv, *p);
    let all = all.unwrap_or_default().into_iter().map(|b| b.pos);
    let mut out: Vec<_> = all.filter(near).collect();
    out.sort_by(|a, b| tb::distance(at, *a).total_cmp(&tb::distance(at, *b)));
    out.truncate(8);
    out
}

/// What the menu shows of a toolbox: where, its item, and each compartment's kind and whether
/// it is empty.
fn put_box(lv: &mut ServerLevel<'_>, out: &mut Vec<u8>, pos: [i32; 3]) {
    for v in pos {
        out.extend_from_slice(&v.to_le_bytes());
    }
    put_str(out, &lv.block_name(pos).unwrap_or_default());
    let f = filters(lv, pos);
    let slots = stored(lv, pos);
    for (c, kind) in f.iter().enumerate() {
        let bytes = kind
            .clone()
            .and_then(|mut k| {
                names::cut(&mut k, names::SHOWN_BYTES);
                Tag::Compound(k).to_network_bytes().ok()
            })
            .unwrap_or_default();
        out.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&bytes);
        out.push(u8::from(slots[c * STACKS_PER_COMPARTMENT].is_none()));
    }
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    let b = s.as_bytes();
    out.push(b.len().min(255) as u8);
    out.extend_from_slice(&b[..b.len().min(255)]);
}

thread_local! {
    /// The players whose menu was looked up in this tick.
    static OPENED: RefCell<std::collections::HashSet<u128>> = RefCell::default();
}

/// The tool belt key (`ToolboxHandlerClient.onKeyInput`, decided here where the toolboxes are):
/// the menu for the selected hotbar slot, if any.
fn open_menu(host: &mut dyn ServerHost, player: PlayerRef) {
    let selected = player.selected_slot(&*host).unwrap_or(0);
    let mut dimension = String::new();
    let Some(mut lv) = level_of(host, player, &mut dimension) else {
        return;
    };
    let at = position(&*lv.host, player);
    // `onKeyInput`: the nearest eight, ordered by their `UniqueId`.
    let mut boxes = nearest(&lv, at);
    boxes.sort_by_cached_key(|p| uuid_order(uuid(&mut lv, *p)));
    let current = equipped(&*lv.host, player)
        .into_iter()
        .find(|e| e.0 == selected);
    // State: 0 select box, 1 select item, 2 select item or unequip, 3 detach.
    let (state, chosen, prev) = match current {
        Some((_, pos, slot)) => {
            if tb::in_range(at, pos, config::rules().toolbox_range) && is_toolbox(&lv, pos) {
                (2u8, Some(pos), slot as u8)
            } else {
                (3, None, 0)
            }
        }
        None if boxes.is_empty() => return,
        None if boxes.len() == 1 => (1, Some(boxes[0]), 0),
        None => (0, None, 0),
    };
    let mut out = vec![1u8, state, prev, boxes.len() as u8];
    for p in &boxes {
        put_box(&mut lv, &mut out, *p);
    }
    out.push(u8::from(chosen.is_some()));
    if let Some(p) = chosen {
        put_box(&mut lv, &mut out, p);
    }
    net::send_to_player(lv.host, player, CHANNEL, &out);
}

fn read_pos(d: &[u8]) -> Option<[i32; 3]> {
    let v = |i: usize| {
        Some(i32::from_le_bytes(
            d.get(i * 4..i * 4 + 4)?.try_into().ok()?,
        ))
    };
    Some([v(0)?, v(1)?, v(2)?])
}

/// A client's message: 0 open the menu; 1 equip (has toolbox, x, y, z, compartment, hotbar);
/// 2 return the inventory to the toolbox at x, y, z.
pub(crate) fn client_message(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) {
    match data.first() {
        // One a tick: a real client asks once a key press, and the answer looks around.
        Some(0) if OPENED.with_borrow_mut(|o| o.insert(player.uuid())) => open_menu(host, player),
        Some(1) if data.len() >= 16 => {
            let pos = (data[1] != 0).then(|| read_pos(&data[2..14])).flatten();
            equip(
                host,
                player,
                pos,
                i32::from(data[14] as i8),
                usize::from(data[15]),
            );
        }
        Some(2) if data.len() >= 13 => {
            if let Some(pos) = read_pos(&data[1..13]) {
                dispose_all(host, player, pos);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------------------------
// The toolbox as an item

/// `ToolboxBlock.getCloneItemStack`: the toolbox `entity` as an item, with what it holds, its id
/// and its name.
pub(crate) fn picked(host: &dyn Host, entity: BlockEntityRef, block: Block) -> Option<ItemStack> {
    let mut stack = super::stacks::stack(host, &format!("create:{}", block.name()), 1)?;
    let data = entity.data(host).unwrap_or_default();
    let get = |key: &str| data.get(&key.into()).cloned();
    let mut contents = Compound::new();
    contents.insert(
        "Items".into(),
        get("Items").unwrap_or_else(|| Tag::List(Vec::new())),
    );
    for (key, saved) in [("Compartments", "Compartments"), (UUID_KEY, "UniqueId")] {
        if let Some(tag) = get(saved) {
            contents.insert(key.into(), tag);
        }
    }
    with_contents(&mut stack, &contents);
    if let Some(Tag::Compound(kept)) = get("components")
        && let Some(name) = kept.get(&"minecraft:custom_name".into()).cloned()
    {
        let _ = stack.apply_components(&Compound::from([("minecraft:custom_name".into(), name)]));
    }
    Some(stack)
}

/// The toolbox item with `contents` (`TOOLBOX_INVENTORY`, none kept for an empty toolbox) and
/// its id (`TOOLBOX_UUID`, always: `getCloneItemStack` and the loot's `copy_components`).
fn with_contents(stack: &mut ItemStack, contents: &Compound) {
    let mut contents = contents.clone();
    let id = contents.remove(&UUID_KEY.into());
    let empty = matches!(contents.get(&"Items".into()), Some(Tag::List(l)) if l.is_empty())
        && read_kinds(contents.get(&"Compartments".into()))
            .iter()
            .all(Option::is_none);
    let mut custom = match stack
        .components()
        .and_then(|c| c.as_nbt().get(&"minecraft:custom_data".into()))
    {
        Some(Tag::Compound(c)) => c.clone(),
        _ => Compound::new(),
    };
    if !empty {
        custom.insert(ITEM_KEY.into(), Tag::Compound(contents));
    }
    if let Some(id) = id {
        custom.insert(UUID_KEY.into(), id);
    }
    if custom.is_empty() {
        return;
    }
    let patch = Compound::from([("minecraft:custom_data".into(), Tag::Compound(custom))]);
    let _ = stack.apply_components(&patch);
}

/// `ToolboxBlock.setPlacedBy`: a toolbox placed from an item with contents takes them, and the item's own name.
pub(super) fn placed(lv: &mut ServerLevel<'_>, pos: [i32; 3], stack: &ItemStack) {
    let name = item_filters::component(&*lv.host, stack, "minecraft:custom_name");
    if let Some(name) = item_filters::plain_name(name)
        && let Some(entity) = lv.host.block_entity(lv.level, pos)
    {
        let _ = entity.set_name(&mut *lv.host, Some(&name));
    }
    let Some(Tag::Compound(custom)) = stack
        .components()
        .and_then(|c| c.as_nbt().get(&"minecraft:custom_data".into()))
    else {
        return;
    };
    let mut payload = Compound::new();
    if let Some(u) = read_uuid(custom.get(&UUID_KEY.into())) {
        payload.insert("UniqueId".into(), uuid_tag(u));
    }
    if let Some(Tag::Compound(c)) = custom.get(&ITEM_KEY.into()) {
        let mut changes = Vec::new();
        if let Some(Tag::List(items)) = c.get(&"Items".into()) {
            for t in items {
                let Tag::Compound(nbt) = t else { continue };
                let Some(Tag::Byte(slot)) = nbt.get(&"Slot".into()) else {
                    continue;
                };
                let slot = *slot as usize;
                if slot < tb::STORED
                    && let Some(s) = ItemStack::from_nbt(&*lv.host, nbt)
                {
                    changes.push((slot, Some(s)));
                }
            }
        }
        if !lv.set_slots(pos, &changes) {
            for (_, s) in changes {
                if let Some(s) = s {
                    lv.spawn_stack(pos.map(|v| f64::from(v) + 0.5), s, [0.0; 3]);
                }
            }
        }
        let filters = read_kinds(c.get(&"Compartments".into()));
        payload.insert("Compartments".into(), write_kinds(&filters));
    }
    if !payload.is_empty()
        && let Some(entity) = lv.host.block_entity(lv.level, pos)
    {
        let _ = entity.merge_data(&mut *lv.host, payload);
    }
}

/// `ToolboxBlock.attack`: a player's left click picks the toolbox up into their inventory with
/// what it holds; the slots equipped from it let go, their items back in it.
pub(crate) fn left_click(host: &mut dyn ServerHost, pos: [i32; 3]) -> Flow {
    let Some(player) = host.players().acting_player() else {
        return Flow::Continue;
    };
    let mut dimension = String::new();
    let Some(mut lv) = level_of(host, player, &mut dimension) else {
        return Flow::Continue;
    };
    let Some((block, _)) = lv.info(pos) else {
        return Flow::Continue;
    };
    if !dye::is_toolbox(block) || !crate::glue::items::attacks(&*lv.host, player) {
        return Flow::Continue;
    }
    // `unequipTracked`, for the players of this level.
    for p in lv.level.online_players(&*lv.host).unwrap_or_default() {
        let slots: Vec<usize> = equipped(&*lv.host, p)
            .into_iter()
            .filter(|e| e.1 == pos)
            .map(|e| e.0)
            .collect();
        if slots.is_empty() {
            continue;
        }
        for s in slots {
            unequip(&mut lv, p, s, false);
        }
        sync(lv.host, p);
    }
    uuid(&mut lv, pos);
    let Some(item) = lv
        .host
        .block_entity(lv.level, pos)
        .and_then(|e| picked(&*lv.host, e, block))
    else {
        return Flow::Continue;
    };
    // What it holds goes with the item and doesn't spill (`containers`' removal effects).
    if lv.destroy_block(pos, false)
        && let Some(rest) = crate::glue::items::place_back(&mut *lv.host, player, item)
    {
        lv.drop_at(pos, rest);
    }
    Flow::Cancel
}

// ---------------------------------------------------------------------------------------------
// Assign the identity of a fresh toolbox; loaded and copied payloads already have one.

pub(super) fn loaded(host: &mut dyn ServerHost, entity: crate::platform::BlockEntityRef) {
    let (Some(level), Some(pos)) = (entity.level(&*host), entity.position(&*host)) else {
        return;
    };
    let Some(dimension) = level.dimension().id(&*host).map(str::to_owned) else {
        return;
    };
    if let Some(mut lv) = ServerLevel::new(host, &dimension) {
        uuid(&mut lv, pos);
    }
}

// ---------------------------------------------------------------------------------------------
// The client

#[derive(Clone)]
struct BoxView {
    pos: [i32; 3],
    item: Option<ItemStack>,
    name: String,
    /// Each compartment's kind (as a stack) and whether it is empty.
    compartments: Vec<(Option<ItemStack>, bool)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    SelectBox,
    SelectItem,
    SelectItemUnequip,
    Detach,
}

struct Menu {
    state: State,
    boxes: Vec<BoxView>,
    selected: Option<BoxView>,
    ticks_open: u32,
    hovered: Option<i32>,
    scroll_mode: bool,
    scroll_slot: i32,
}

thread_local! {
    /// The local player's equipped slots: hotbar slot, toolbox.
    static EQUIPPED: RefCell<Vec<(u8, [i32; 3])>> = const { RefCell::new(Vec::new()) };
    static MENU: RefCell<Option<Menu>> = const { RefCell::new(None) };
    /// `ToolboxHandlerClient.COOLDOWN`.
    static COOLDOWN: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    /// Messages for the server, sent at the next tick.
    static OUT: RefCell<Vec<Vec<u8>>> = const { RefCell::new(Vec::new()) };
    static CLOSE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(crate) fn client_reset() {
    EQUIPPED.with_borrow_mut(Vec::clear);
    MENU.with_borrow_mut(|m| *m = None);
    OUT.with_borrow_mut(Vec::clear);
}

fn read_str(d: &mut &[u8]) -> Option<String> {
    let n = usize::from(*d.first()?);
    let s = String::from_utf8(d.get(1..1 + n)?.to_vec()).ok()?;
    *d = &d[1 + n..];
    Some(s)
}

fn read_box(host: &dyn ClientHost, d: &mut &[u8]) -> Option<BoxView> {
    let pos = read_pos(d)?;
    *d = d.get(12..)?;
    let block = read_str(d)?;
    let stack = |id: &str| super::stacks::stack(host, id, 1);
    let mut compartments = Vec::new();
    for _ in 0..COMPARTMENTS {
        let n = usize::from(u16::from_le_bytes([*d.first()?, *d.get(1)?]));
        let bytes = d.get(2..2 + n)?;
        let kind = match Tag::from_network_bytes(bytes, None) {
            Ok((Tag::Compound(c), _)) if n > 0 => ItemStack::from_nbt(host, &c),
            _ => None,
        };
        *d = d.get(2 + n..)?;
        let empty = *d.first()? != 0;
        *d = &d[1..];
        compartments.push((kind, empty));
    }
    let item = stack(&block);
    let name = item
        .as_ref()
        .map(|s| crate::glue::item_name(host, s))
        .unwrap_or_default();
    Some(BoxView {
        pos,
        item,
        name,
        compartments,
    })
}

pub(crate) fn server_message(host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
    if channel != CHANNEL {
        return false;
    }
    match data.first() {
        Some(0) => {
            let n = usize::from(*data.get(1).unwrap_or(&0));
            let mut list = Vec::new();
            for i in 0..n {
                let at = 2 + i * 14;
                let Some(e) = data.get(at..at + 14) else {
                    break;
                };
                if let Some(p) = read_pos(&e[1..13]) {
                    list.push((e[0], p));
                }
            }
            EQUIPPED.with_borrow_mut(|e| *e = list);
        }
        Some(1) => {
            let decoded = (|| {
                let mut d = &data[1..];
                let state = match *d.first()? {
                    0 => State::SelectBox,
                    1 => State::SelectItem,
                    2 => State::SelectItemUnequip,
                    _ => State::Detach,
                };
                let prev = i32::from(*d.get(1)?);
                let n = usize::from(*d.get(2)?);
                d = &d[3..];
                let mut boxes = Vec::new();
                for _ in 0..n {
                    boxes.push(read_box(&*host, &mut d)?);
                }
                let has = *d.first()? != 0;
                d = &d[1..];
                let selected = if has {
                    Some(read_box(&*host, &mut d)?)
                } else {
                    None
                };
                Some(Menu {
                    state,
                    boxes,
                    selected,
                    ticks_open: 0,
                    hovered: None,
                    scroll_mode: false,
                    scroll_slot: prev,
                })
            })();
            if let Some(menu) = decoded {
                MENU.with_borrow_mut(|m| *m = Some(menu));
                if !host.mod_screen_open(MOD) {
                    MENU.with_borrow_mut(|m| *m = None);
                }
            }
        }
        _ => {}
    }
    true
}

fn selected_hotbar(host: &dyn ClientHost) -> u8 {
    host.local_player()
        .and_then(|p| p.selected_slot(host))
        .unwrap_or(0) as u8
}

/// `ToolboxHandlerClient.clientTick` and `onKeyInput`: the key asks the server for the menu.
pub(crate) fn client_tick(host: &mut dyn ClientHost) {
    if COOLDOWN.get() > 0 && !crate::glue::keys::mod_down(&*host, MOD, KEY) {
        COOLDOWN.set(COOLDOWN.get() - 1);
    }
    if MENU.with_borrow(Option::is_some) {
        MENU.with_borrow_mut(|m| {
            if let Some(m) = m.as_mut() {
                m.ticks_open += 1;
            }
        });
        // The screen gone some other way.
        if host.mod_screen() != Some(MOD) {
            MENU.with_borrow_mut(|m| *m = None);
        }
        // `keyReleased` of the tool belt key on Alt (a modifier, which the window reports while
        // held): let go, the menu closes. Another key closes it on its release
        // (`screen_key_released`).
        let bound = crate::glue::keys::mod_binding(&*host, MOD, KEY)
            .unwrap_or_else(|| "key.keyboard.left.alt".to_owned());
        if bound.ends_with(".alt") && !host.modifiers().alt() && MENU.with_borrow(Option::is_some) {
            HOTBAR.set(selected_hotbar(&*host));
            close_menu();
        }
    } else if crate::glue::keys::mod_consume_click(host, MOD, KEY)
        && COOLDOWN.get() == 0
        && host.playing()
        && host
            .local_player()
            .and_then(|p| p.game_mode(&*host))
            .is_none_or(|m| m != crate::platform::GameMode::Spectator)
    {
        OUT.with_borrow_mut(|o| o.push(vec![0]));
    }
    if CLOSE.replace(false) && host.mod_screen() == Some(MOD) {
        host.mod_screen_close(MOD);
    }
    for m in OUT.with_borrow_mut(std::mem::take) {
        net::send_to_server(host, CHANNEL, &m);
    }
}

fn equip_message(pos: Option<[i32; 3]>, slot: i32, hotbar: u8) -> Vec<u8> {
    let mut out = vec![1u8, u8::from(pos.is_some())];
    for v in pos.unwrap_or_default() {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.push(slot as i8 as u8);
    out.push(hotbar);
    out
}

fn dispose_message(pos: [i32; 3]) -> Vec<u8> {
    let mut out = vec![2u8];
    for v in pos {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

fn chosen(m: &Menu) -> Option<i32> {
    if m.scroll_mode {
        Some(m.scroll_slot)
    } else {
        m.hovered
    }
}

/// `RadialToolboxMenu.removed`: what was chosen goes to the server.
fn close_menu() {
    let Some(m) = MENU.with_borrow_mut(Option::take) else {
        return;
    };
    CLOSE.set(true);
    let hotbar = HOTBAR.get();
    let selected = chosen(&m);
    let mut out = Vec::new();
    if selected == Some(tb::DEPOSIT) {
        match m.state {
            State::Detach => {}
            State::SelectBox => out.extend(m.boxes.iter().map(|b| dispose_message(b.pos))),
            _ => {
                if let Some(b) = &m.selected {
                    out.push(dispose_message(b.pos));
                }
            }
        }
    } else if m.state == State::Detach {
        if selected == Some(tb::UNEQUIP) {
            out.push(equip_message(None, tb::UNEQUIP, hotbar));
        }
    } else if m.state != State::SelectBox
        && let Some(b) = &m.selected
    {
        if selected == Some(tb::UNEQUIP) {
            out.push(equip_message(Some(b.pos), tb::UNEQUIP, hotbar));
        }
        if let Some(s) = selected.filter(|s| *s >= 0)
            && let Some((Some(_), false)) = b.compartments.get(s as usize)
        {
            out.push(equip_message(Some(b.pos), s, hotbar));
        }
    }
    OUT.with_borrow_mut(|o| o.extend(out));
}

thread_local! {
    /// The selected hotbar slot when the menu was last drawn.
    static HOTBAR: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    /// The screen's size when the menu was last drawn.
    static SIZE: std::cell::Cell<[f32; 2]> = const { std::cell::Cell::new([0.0; 2]) };
}

// The widgets (`AllGuiTextures` in `widgets.png`) and icons (`AllIcons`).
const SLOT: [f32; 4] = [0.0, 68.0, 22.0, 22.0];
const SLOT_HIGHLIGHT: [f32; 4] = [27.0, 67.0, 24.0, 24.0];
const EMPTY_SLOT: [f32; 4] = [27.0, 98.0, 22.0, 22.0];
const INACTIVE_SLOT: [f32; 4] = [52.0, 98.0, 22.0, 22.0];
const HOTBAR_OFF: [f32; 4] = [0.0, 130.0, 20.0, 24.0];
const HOTBAR_ON: [f32; 4] = [20.0, 130.0, 20.0, 24.0];
const SELECTED_OFF: [f32; 4] = [0.0, 155.0, 22.0, 22.0];
const SELECTED_ON: [f32; 4] = [22.0, 155.0, 22.0, 22.0];
const I_TOOLBOX: [f32; 2] = [11.0 * 16.0, 3.0 * 16.0];
const I_DISABLE: [f32; 2] = [8.0 * 16.0, 10.0 * 16.0];
const I_FLIP: [f32; 2] = [8.0 * 16.0, 4.0 * 16.0];
const I_REFRESH: [f32; 2] = [3.0 * 16.0, 16.0];

fn widget(draw: &mut dyn DrawContext, src: [f32; 4], at: [f32; 2]) {
    draw.sprite(
        "create:gui/widgets",
        src,
        [at[0], at[1], src[2], src[3]],
        None,
    );
}

fn icon(draw: &mut dyn DrawContext, i: [f32; 2], at: [f32; 2]) {
    draw.sprite(
        "create:gui/icons",
        [i[0], i[1], 16.0, 16.0],
        [at[0], at[1], 16.0, 16.0],
        None,
    );
}

fn tr(host: &dyn ClientHost, key: &str) -> String {
    host.translate(key).unwrap_or_else(|| key.to_owned())
}

/// `RadialToolboxMenu.renderWindow` (and its background), drawn over the mod's screen.
pub(crate) fn screen_render_post(
    host: &dyn ClientHost,
    event: &mut crate::platform::ScreenRenderPostEvent<'_>,
) {
    if host.mod_screen() != Some(MOD) {
        return;
    }
    HOTBAR.set(selected_hotbar(host));
    let mouse = event.screen.mouse;
    let partial = event.screen.partial_tick;
    MENU.with_borrow_mut(|m| {
        if let Some(m) = m.as_mut() {
            draw_menu(host, event.draw, m, mouse, partial);
        }
    });
}

/// `renderWindow`'s hovered choice for the mouse `d` from the middle: a ring slot, the centre
/// (unequip) near the middle, the detach button above it, or the deposit button right of it.
fn hover(m: &mut Menu, d: [f32; 2]) {
    let distance = d[0] * d[0] + d[1] * d[1];
    m.hovered = tb::hovered(d).map(|s| s as i32);
    if m.scroll_mode && distance > 150.0 {
        m.scroll_mode = false;
    }
    if m.state == State::SelectItemUnequip && distance <= 150.0 {
        m.hovered = Some(tb::UNEQUIP);
    }
    if m.state == State::Detach {
        if d[0] > -20.0 && d[0] < 20.0 && d[1] > -80.0 && d[1] < -20.0 {
            m.hovered = Some(tb::UNEQUIP);
        }
    } else if d[0] > 60.0 && d[0] < 100.0 && d[1] > -20.0 && d[1] < 20.0 {
        m.hovered = Some(tb::DEPOSIT);
    }
}

fn draw_menu(
    host: &dyn ClientHost,
    draw: &mut dyn DrawContext,
    m: &mut Menu,
    mouse: [f32; 2],
    partial: f32,
) {
    let size = draw.size();
    SIZE.set(size);
    let t = m.ticks_open as f32 + partial;
    // `renderBackground`: `BACKGROUND_COLOR` (0x50101010 over 0x50101010), fading in over a second.
    let alpha = (0x50 as f32 * (t / 20.0).min(1.0)) as u32;
    draw.fill([0.0, 0.0, size[0], size[1]], (alpha << 24) | 0x10_1010);
    let fade = (t / 10.0).clamp(1.0 / 512.0, 1.0);
    let ease = 10.0 * (1.0 - fade) * (1.0 - fade);
    let c = [(size[0] / 2.0).floor(), (size[1] / 2.0).floor()];
    let d = [mouse[0] - c[0], mouse[1] - c[1]];
    hover(m, d);
    let centre = m.state == State::SelectItemUnequip;
    let mut tip: Option<Text> = None;
    let gold = |t: Text| {
        let mut style = crate::platform::text::TextStyle::default();
        style.color = Some("gold".to_owned());
        t.with_style(style)
    };
    if m.state == State::Detach {
        tip = Some(Text::literal(tr(host, "create.toolbox.outOfRange")));
        widget(draw, INACTIVE_SLOT, [c[0] - 12.0, c[1] - 12.0]);
        if let Some(s) = super::stacks::stack(host, "create:brown_toolbox", 1) {
            draw.item_stack(&s, [c[0] - 9.0, c[1] - 9.0], 16.0);
        }
        let y = c[1] - 40.0 + ease;
        widget(draw, SLOT, [c[0] - 12.0, y - 12.0]);
        icon(draw, I_DISABLE, [c[0] - 9.5, y - 8.5]);
        if !m.scroll_mode && m.hovered == Some(tb::UNEQUIP) {
            widget(draw, SLOT_HIGHLIGHT, [c[0] - 13.0, y - 13.0]);
            tip = Some(gold(Text::literal(tr(host, "create.toolbox.detach"))));
        }
    } else {
        let x = c[0] + 80.0 - 5.0 * (1.0 - fade) * (1.0 - fade);
        widget(draw, SLOT, [x - 12.0, c[1] - 12.0]);
        icon(draw, I_TOOLBOX, [x - 9.5, c[1] - 8.5]);
        if !m.scroll_mode && m.hovered == Some(tb::DEPOSIT) {
            widget(draw, SLOT_HIGHLIGHT, [x - 13.0, c[1] - 13.0]);
            let key = if m.state == State::SelectBox {
                "create.toolbox.depositAll"
            } else {
                "create.toolbox.depositBox"
            };
            tip = Some(gold(Text::literal(tr(host, key))));
        }
        let pick = chosen(m);
        for slot in 0..COMPARTMENTS {
            let o = tb::ring_offset(slot, 40.0 - ease);
            let at = [c[0] + o[0] - 12.0, c[1] + o[1] - 12.0];
            match m.state {
                State::SelectItem | State::SelectItemUnequip => {
                    let Some(b) = &m.selected else { continue };
                    match &b.compartments[slot] {
                        (Some(kind), empty) => {
                            widget(draw, if *empty { INACTIVE_SLOT } else { SLOT }, at);
                            draw.item_stack(kind, [at[0] + 3.0, at[1] + 3.0], 16.0);
                            if pick == Some(slot as i32) && !*empty {
                                widget(draw, SLOT_HIGHLIGHT, [at[0] - 1.0, at[1] - 1.0]);
                                tip = Some(host.hover_name(kind).unwrap_or_default());
                            }
                        }
                        (None, _) => widget(draw, EMPTY_SLOT, at),
                    }
                }
                State::SelectBox => {
                    if let Some(b) = m.boxes.get(slot) {
                        widget(draw, SLOT, at);
                        if let Some(s) = &b.item {
                            draw.item_stack(s, [at[0] + 3.0, at[1] + 3.0], 16.0);
                        }
                        if pick == Some(slot as i32) {
                            widget(draw, SLOT_HIGHLIGHT, [at[0] - 1.0, at[1] - 1.0]);
                            tip = Some(Text::literal(b.name.clone()));
                        }
                    } else {
                        widget(draw, EMPTY_SLOT, at);
                    }
                }
                State::Detach => {}
            }
        }
        if centre {
            widget(draw, SLOT, [c[0] - 12.0, c[1] - 12.0]);
            icon(
                draw,
                if m.scroll_mode { I_REFRESH } else { I_FLIP },
                [c[0] - 9.0, c[1] - 9.0],
            );
            if !m.scroll_mode && m.hovered == Some(tb::UNEQUIP) {
                widget(draw, SLOT_HIGHLIGHT, [c[0] - 13.0, c[1] - 13.0]);
                let held = host
                    .local_player()
                    .and_then(|p| host.living(p.entity()))
                    .and_then(|l| l.hand_item(host, crate::platform::Hand::Main))
                    .and_then(|s| host.hover_name(&s).ok())
                    .unwrap_or_default();
                tip = Some(gold(crate::glue::item_name_message(
                    "create.toolbox.unequip",
                    None,
                    held,
                    None,
                )));
            }
        }
    }
    if let Some(tip) = tip {
        let a = (fade * 255.0) as u32;
        if a > 8 {
            let w = host.text_width(&tip) as f32;
            let at = [
                (c[0] - (w / 2.0).round()) as i32 as f32,
                (size[1] - 68.0 - 4.0) as i32 as f32,
            ];
            let color = (a.min(255) << 24) | 0xFF_FFFF;
            let _ = draw.draw_gui(&mut |canvas| {
                canvas.text(&tip, at, color, false)?;
                Ok(())
            });
        }
    }
}

/// `RadialToolboxMenu.mouseClicked`.
pub(crate) fn screen_mouse_pressed(
    host: &dyn ClientHost,
    event: &mut crate::platform::ScreenMouseButtonPressedPreEvent<'_>,
) -> Flow {
    pressed(host, event.screen, event.button)
}

fn pressed(host: &dyn ClientHost, screen: &crate::platform::ScreenView<'_>, button: i32) -> Flow {
    if host.mod_screen() != Some(MOD) || MENU.with_borrow(Option::is_none) {
        return Flow::Continue;
    }
    let size = SIZE.get();
    let mouse = screen.mouse;
    let d = [
        mouse[0] - (size[0] / 2.0).floor(),
        mouse[1] - (size[1] / 2.0).floor(),
    ];
    let mut close = false;
    MENU.with_borrow_mut(|m| {
        let Some(m) = m.as_mut() else { return };
        // Where the mouse is now (a click may come before the frame that moved it).
        if !m.scroll_mode {
            hover(m, d);
        }
        let selected = chosen(m);
        if button == 0 {
            if selected == Some(tb::DEPOSIT) {
                close = true;
            } else if m.state == State::SelectBox
                && let Some(s) = selected.filter(|s| *s >= 0 && (*s as usize) < m.boxes.len())
            {
                m.state = State::SelectItem;
                m.selected = Some(m.boxes[s as usize].clone());
            } else if m.state != State::SelectBox
                && (selected == Some(tb::UNEQUIP) || selected.is_some_and(|s| s >= 0))
            {
                close = true;
            }
        } else if button == 1 {
            if m.state == State::SelectItem && m.boxes.len() > 1 {
                m.state = State::SelectBox;
            } else if m.state == State::SelectItemUnequip && selected == Some(tb::UNEQUIP) {
                if m.boxes.len() > 1 {
                    if let Some(b) = &m.selected {
                        let msg = equip_message(Some(b.pos), tb::UNEQUIP, selected_hotbar(host));
                        OUT.with_borrow_mut(|o| o.push(msg));
                    }
                    m.state = State::SelectBox;
                } else {
                    close = true;
                }
            }
        }
    });
    if close {
        HOTBAR.set(selected_hotbar(host));
        close_menu();
        COOLDOWN.set(2);
    }
    Flow::Cancel
}

/// `RadialToolboxMenu.mouseScrolled`: near the middle the wheel steps round the ring, skipping
/// empty compartments (and missing toolboxes).
pub(crate) fn screen_mouse_scrolled(
    host: &dyn ClientHost,
    event: &mut crate::platform::ScreenMouseScrolledPreEvent<'_>,
) -> Flow {
    if host.mod_screen() != Some(MOD) || MENU.with_borrow(Option::is_none) {
        return Flow::Continue;
    }
    let size = SIZE.get();
    let mouse = event.screen.mouse;
    let d = [mouse[0] - size[0] / 2.0, mouse[1] - size[1] / 2.0];
    if d[0] * d[0] + d[1] * d[1] > 150.0 {
        return Flow::Continue;
    }
    let dy = event.scroll[1];
    MENU.with_borrow_mut(|m| {
        let Some(m) = m.as_mut() else { return };
        m.scroll_mode = true;
        m.scroll_slot = ((m.scroll_slot - dy as i32) + 8).rem_euclid(8);
        for _ in 0..10 {
            let ok = match m.state {
                State::SelectItem | State::SelectItemUnequip => {
                    m.selected.as_ref().is_some_and(|b| {
                        matches!(
                            b.compartments.get(m.scroll_slot as usize),
                            Some((Some(_), false))
                        )
                    })
                }
                State::SelectBox => (m.scroll_slot as usize) < m.boxes.len(),
                State::Detach => true,
            };
            if ok {
                break;
            }
            m.scroll_slot = (m.scroll_slot - dy.signum() as i32 + 8).rem_euclid(8);
        }
    });
    Flow::Cancel
}

/// `RadialToolboxMenu.keyPressed`: hotbar keys 1 to 8 pick that slot of the ring.
pub(crate) fn screen_key_pressed(
    host: &dyn ClientHost,
    event: &mut crate::platform::ScreenKeyPressedPreEvent<'_>,
) -> Flow {
    if host.mod_screen() != Some(MOD) || MENU.with_borrow(Option::is_none) {
        return Flow::Continue;
    }
    let hotbar =
        |i: &usize| crate::glue::keys::is(host, &format!("key.hotbar.{}", i + 1), event.key);
    let Some(i) = (0..8usize).find(hotbar) else {
        return Flow::Continue;
    };
    let mut picked = false;
    MENU.with_borrow_mut(|m| {
        let Some(m) = m.as_mut() else { return };
        let ok = match m.state {
            State::SelectItem | State::SelectItemUnequip => m
                .selected
                .as_ref()
                .is_some_and(|b| matches!(b.compartments.get(i), Some((Some(_), false)))),
            State::SelectBox => i < m.boxes.len(),
            State::Detach => true,
        };
        if ok {
            m.scroll_mode = true;
            m.scroll_slot = i as i32;
            picked = true;
        }
    });
    if picked {
        pressed(host, event.screen, 0);
        return Flow::Cancel;
    }
    Flow::Continue
}

/// `RadialToolboxMenu.keyReleased`: letting go of the tool belt key closes the menu.
pub(crate) fn screen_key_released(
    host: &dyn ClientHost,
    event: &mut crate::platform::ScreenKeyReleasedPreEvent<'_>,
) -> Flow {
    if host.mod_screen() != Some(MOD) || MENU.with_borrow(Option::is_none) {
        return Flow::Continue;
    }
    let bound = crate::glue::keys::mod_binding(host, MOD, KEY)
        .unwrap_or_else(|| "key.keyboard.left.alt".to_owned());
    if event.key != bound {
        return Flow::Continue;
    }
    HOTBAR.set(selected_hotbar(host));
    close_menu();
    Flow::Cancel
}

/// The screen closed some other way (Escape): it acts as `removed`.
pub(crate) fn screen_closing(host: &dyn ClientHost, screen: &crate::platform::ScreenView<'_>) {
    if screen.id != "mod" || host.mod_screen().is_some_and(|m| m != MOD) {
        return;
    }
    if MENU.with_borrow(Option::is_some) {
        HOTBAR.set(selected_hotbar(host));
        close_menu();
        CLOSE.set(false);
    }
}

/// `ToolboxHandlerClient.renderOverlay`: each equipped hotbar slot framed, lit while its toolbox
/// is in reach.
pub(crate) fn render_gui_post(
    host: &dyn ClientHost,
    event: &mut crate::platform::RenderGuiPostEvent<'_>,
) {
    let list = EQUIPPED.with_borrow(Clone::clone);
    if list.is_empty() {
        return;
    }
    let Some(player) = host.local_player() else {
        return;
    };
    if crate::glue::overlay::hud_hidden_or_spectating(host) {
        return;
    }
    let at = player.entity().position(host).unwrap_or([0.0; 3]);
    let selected = selected_hotbar(host);
    let draw = &mut *event.draw;
    let size = draw.size();
    let x = (size[0] / 2.0).floor() - 90.0;
    let y = size[1] - 23.0;
    let range = config::told().toolbox_range;
    for (slot, pos) in list {
        let sel = slot == selected;
        let offset = if sel { 1.0 } else { 0.0 };
        let near = tb::in_range(at, pos, range);
        let src = match (near, sel) {
            (true, true) => SELECTED_ON,
            (true, false) => HOTBAR_ON,
            (false, true) => SELECTED_OFF,
            (false, false) => HOTBAR_OFF,
        };
        widget(draw, src, [x + 20.0 * f32::from(slot) - offset, y + offset]);
    }
}

/// `ToolboxInventory.isItemValid` in a toolbox's menu: a compartment with a kind takes only
/// that kind, and no stack that can't go inside an item (a
/// shulker box, `canFitInsideContainerItems`), as `canItemsShareCompartment` compares them. The
/// kind is the kept one on the server, else what is in the compartment (all the client's
/// prediction knows).
struct CompartmentRules;

#[crate::platform::sunrise_part]
impl crate::platform::MenuPart for CompartmentRules {
    fn menu_slot_rules(
        &self,
        host: &dyn crate::platform::Host,
        event: &mut crate::platform::MenuSlotRulesEvent<'_>,
    ) {
        let (Some(pos), crate::platform::MenuContainer::Main) =
            (event.context.pos, event.container)
        else {
            return;
        };
        if event.slot >= tb::STORED {
            return;
        }
        let player = event.context.player.and_then(|u| host.player(u));
        let level = player
            .and_then(|p| p.dimension(host))
            .map(|d| d.to_string())
            .and_then(|d| host.level(&d));
        let Some(level) = level else {
            return;
        };
        // By name, which the client's prediction can read too (it has no Create world).
        let toolbox = level.block_state(host, pos).is_some_and(|s| {
            let name = s.block().name(host);
            name.starts_with("create:") && name.ends_with("_toolbox")
        });
        if !toolbox {
            return;
        }
        let c = event.slot / STACKS_PER_COMPARTMENT;
        let kind = host
            .block_entity(level, pos)
            .map(|entity| saved_kinds(host, entity))
            .and_then(|kinds| ItemStack::from_nbt(host, kinds[c].as_ref()?));
        let container = event.container;
        let context = &event.context;
        if !admits(
            &host,
            kind,
            |i| context.slot(container, i),
            event.slot,
            event.stack,
        ) {
            event.may_place = false;
        }
    }
}

/// The tool belt key: left Alt (`AllKeys.TOOLBELT`).
pub(crate) fn register(r: &mut dyn crate::platform::Registrar) {
    r.menu_part(tb::MENU, CompartmentRules);
    let mut k = crate::platform::KeyRegistration::new(KEY, "key.keyboard.left.alt");
    k.label = "create.keyinfo.toolbelt".into();
    r.register_key_mapping(k);
}

/// Whether `state` is a toolbox (for the glue's block hooks).
pub(crate) fn toolbox_block(b: Block) -> bool {
    dye::is_toolbox(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::{Identifier, prelude::ItemsHost, testing::FakeHost};

    const TOOLBOX_ID: &str = "create:toolbox";

    /// `ToolboxBlock.getCloneItemStack`.
    #[test]
    fn a_toolbox_is_picked_with_what_it_holds() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};

        const POS: [i32; 3] = [4, 64, 4];
        const STATE: &str = "create:brown_toolbox[facing=north,waterlogged=false]";
        isolated_assembly(
            "glue::processing::toolbelt::tests::a_toolbox_is_picked_with_what_it_holds",
            || {
                let names = ["create:brown_toolbox", "minecraft:diamond"];
                let (mut s, world) = TestServer::with_create(&[(STATE, 0)], &names);
                crate::glue::world::with_test_world(world, || {
                    let mut slot = s.stack("minecraft:diamond", 5).to_nbt(&s).unwrap();
                    slot.insert("Slot".into(), Tag::Byte(0));
                    let items = Tag::List(vec![Tag::Compound(slot)]);
                    let named = Compound::from([(
                        "minecraft:custom_name".into(),
                        Tag::String("Bo".into()),
                    )]);
                    s.place(POS, STATE);
                    s.stand_entity(POS);
                    s.entity_data.insert(
                        POS,
                        Compound::from([
                            ("Items".into(), items.clone()),
                            ("UniqueId".into(), uuid_tag(7)),
                            ("components".into(), Tag::Compound(named.clone())),
                        ]),
                    );
                    let lv = s.level();
                    let entity = lv.host.block_entity(lv.level, POS).unwrap();
                    let stack = picked(&*lv.host, entity, Block::BrownToolbox).unwrap();
                    let kept = stack.components().unwrap().as_nbt();
                    let name = "minecraft:custom_name".into();
                    assert_eq!(kept.get(&name), named.get(&name));
                    let Some(Tag::Compound(custom)) = kept.get(&"minecraft:custom_data".into())
                    else {
                        panic!("{kept:?}");
                    };
                    assert_eq!(custom.get(&UUID_KEY.into()), Some(&uuid_tag(7)));
                    let Some(Tag::Compound(held)) = custom.get(&ITEM_KEY.into()) else {
                        panic!("{custom:?}");
                    };
                    assert_eq!(held.get(&"Items".into()), Some(&items));
                });
            },
        );
    }

    #[test]
    fn a_client_that_started_over_is_sent_its_equipped_slots_again() {
        crate::glue::clients::tests::told_again(CHANNEL, |s, p| {
            let equipped = Compound::from([
                ("Slot".into(), Tag::Int(1)),
                ("Pos".into(), Tag::IntArray(vec![4, 5, 6])),
            ]);
            let slots = Compound::from([("2".into(), Tag::Compound(equipped))]);
            s.player_data = Compound::from([(DATA.into(), Tag::Compound(slots))]);
            player_entered_level(s, p);
        });
    }

    const BOX: [i32; 3] = [4, 64, 4];
    const TOOLBOX: &str = "create:brown_toolbox[facing=north,waterlogged=false]";

    /// A toolbox with `stored` diamonds in its first compartment, from which the players'
    /// hotbar slots 0 are equipped, each near it with the stack given.
    fn equipped_rig(
        test: &str,
        stored: u32,
        hands: &'static [(u128, u32)],
        f: impl FnOnce(&mut crate::glue::trains::test_server::TestServer, ItemStack),
    ) {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(test, || {
            let (mut s, world) = TestServer::with_extra_states_and_items(
                &[(TOOLBOX, 0)],
                &["create:brown_toolbox"],
                |_| {},
            );
            crate::glue::world::with_test_world(world, || {
                crate::glue::world::set_running(true);
                s.whole_transactions = true;
                s.container(BOX, TOOLBOX, tb::STORED);
                let one = s.stack("minecraft:diamond", 1);
                s.put_slot(BOX, 0, with_count(&one, stored));
                s.entity_data.insert(
                    BOX,
                    Compound::from([(
                        "Compartments".into(),
                        Tag::List(vec![Tag::Compound(one.to_nbt(&s).unwrap())]),
                    )]),
                );
                let slot = Compound::from([
                    ("Slot".into(), Tag::Int(0)),
                    ("Pos".into(), Tag::IntArray(BOX.to_vec())),
                ]);
                let slots = Compound::from([("0".into(), Tag::Compound(slot))]);
                s.player_data = Compound::from([(DATA.into(), Tag::Compound(slots))]);
                for &(uuid, held) in hands {
                    s.join(uuid);
                    s.standing.push((uuid, [4.5, 64.0, 6.5]));
                    hold(&mut s, uuid, with_count(&one, held));
                }
                f(&mut s, one);
            });
        });
    }

    /// A compartment's slots, and the hotbar slot kept at half a stack, go by the stack's size.
    #[test]
    fn a_compartment_goes_by_the_stack_s_own_size() {
        equipped_rig(
            "glue::processing::toolbelt::tests::a_compartment_goes_by_the_stack_s_own_size",
            0,
            &[(1, 0)],
            |s, mut one| {
                let size = [("minecraft:max_stack_size".into(), Tag::Int(16))];
                one.set_components(Compound::from(size)).unwrap();
                let kinds = vec![Tag::Compound(one.to_nbt(s).unwrap())];
                s.entity_data.insert(
                    BOX,
                    Compound::from([("Compartments".into(), Tag::List(kinds))]),
                );
                let forty = with_count(&one, 40).unwrap();
                assert_eq!(distribute(&mut s.level(), BOX, 0, forty, false), None);
                let held = |s: &mut crate::glue::trains::test_server::TestServer| -> Vec<u32> {
                    let all = stored(&s.level(), BOX);
                    all.iter().flatten().map(ItemStack::count).collect()
                };
                assert_eq!(held(s), [16, 16, 8]);
                tick(s);
                tick(s);
                assert_eq!(held(s), [16, 16]);
            },
        );
    }

    /// A compartment of big items leaves the ones after it readable.
    #[test]
    fn the_wheel_shows_a_toolbox_of_big_items() {
        equipped_rig(
            "glue::processing::toolbelt::tests::the_wheel_shows_a_toolbox_of_big_items",
            1,
            &[],
            |s, one| {
                let big = names::to_nbt(&names::testing::shulker());
                let kinds = vec![Tag::Compound(big), Tag::Compound(one.to_nbt(s).unwrap())];
                s.entity_data.insert(
                    BOX,
                    Compound::from([("Compartments".into(), Tag::List(kinds))]),
                );
                let mut m = Vec::new();
                put_box(&mut s.level(), &mut m, BOX);
                let lengths = |mut d: &[u8]| {
                    d = &d[12..];
                    d = &d[1 + usize::from(d[0])..];
                    let mut out = Vec::new();
                    for _ in 0..COMPARTMENTS {
                        let n = usize::from(u16::from_le_bytes([d[0], d[1]]));
                        out.push(names::kept(&d[2..2 + n]).is_some());
                        d = &d[2 + n + 1..];
                    }
                    (out, d.len())
                };
                let (kinds, rest) = lengths(&m);
                assert_eq!((&kinds[..3], rest), (&[true, true, false][..], 0));
            },
        );
    }

    fn hold(
        s: &mut crate::glue::trains::test_server::TestServer,
        uuid: u128,
        stack: Option<ItemStack>,
    ) {
        let p = crate::glue::player_of(s, uuid).unwrap();
        p.set_inventory_slot(s, 0, stack).unwrap();
    }

    fn held(s: &crate::glue::trains::test_server::TestServer, uuid: u128) -> u32 {
        let p = crate::glue::player_of(s, uuid).unwrap();
        hotbar_stack(s, p, 0).map_or(0, |s| s.count())
    }

    fn boxed(s: &mut crate::glue::trains::test_server::TestServer) -> u32 {
        let lv = s.level();
        stored(&lv, BOX)
            .iter()
            .flatten()
            .map(ItemStack::count)
            .sum()
    }

    /// The players' turn in a server tick, then the sync of their inventories.
    fn tick(s: &mut crate::glue::trains::test_server::TestServer) {
        for uuid in [1, 2] {
            if let Some(player) = crate::glue::player_of(s, uuid) {
                player_tick(s, player);
            }
        }
        inventories_sent(s);
    }

    /// `ToolboxBlock.attack`: with no room the toolbox lies at the player, in creative too.
    #[test]
    fn a_toolbox_taken_by_a_full_player_is_dropped() {
        use crate::platform::GameMode;
        equipped_rig(
            "glue::processing::toolbelt::tests::a_toolbox_taken_by_a_full_player_is_dropped",
            3,
            &[(1, 0)],
            |s, one| {
                let full = with_count(&one, 64);
                let toolbox = s.blocks[&BOX];
                // `ToolboxBlock.attack`, which a creative player's break does not run.
                for (mode, flow, want) in [
                    (GameMode::Survival, Flow::Cancel, vec![1]),
                    (GameMode::Creative, Flow::Continue, vec![]),
                ] {
                    s.blocks.insert(BOX, toolbox);
                    s.container(BOX, TOOLBOX, tb::STORED);
                    s.act(1, None);
                    s.set_game_mode(1, mode);
                    let p = crate::glue::player_of(s, 1).unwrap();
                    for slot in 0..36 {
                        p.set_inventory_slot(s, slot, full.clone()).unwrap();
                    }
                    s.dropped.clear();
                    assert_eq!(left_click(s, BOX), flow, "{mode:?}");
                    let dropped: Vec<u32> = s.dropped.iter().map(|d| d.1).collect();
                    assert_eq!(dropped, want, "{mode:?}");
                }
            },
        );
    }

    #[test]
    fn a_toolbox_the_world_keeps_keeps_what_it_holds() {
        use crate::platform::GameMode;
        equipped_rig(
            "glue::processing::toolbelt::tests::a_toolbox_the_world_keeps_keeps_what_it_holds",
            3,
            &[(1, 0)],
            |s, _| {
                s.act(1, None);
                s.set_game_mode(1, GameMode::Survival);
                s.refuse.insert(BOX);
                assert_eq!(left_click(s, BOX), Flow::Cancel);
                assert_eq!((boxed(s), held(s, 1), s.dropped.len()), (3, 0, 0));
            },
        );
    }

    #[test]
    fn a_slot_is_refilled_once_its_client_was_sent_the_change() {
        equipped_rig(
            "glue::processing::toolbelt::tests::a_slot_is_refilled_once_its_client_was_sent_the_change",
            50,
            &[(1, 32)],
            |s, one| {
                tick(s);
                // A block placed, which the client took off on its own.
                hold(s, 1, with_count(&one, 31));
                tick(s);
                assert_eq!((held(s, 1), boxed(s)), (31, 50), "32 would not be sent");
                tick(s);
                assert_eq!((held(s, 1), boxed(s)), (32, 49));
                // With one more placed every tick, what is written still differs from the 31 sent.
                hold(s, 1, with_count(&one, 31));
                tick(s);
                hold(s, 1, with_count(&one, 30));
                tick(s);
                assert_eq!((held(s, 1), boxed(s)), (32, 47));
            },
        );
    }

    #[test]
    fn two_players_at_one_compartment_share_what_it_holds() {
        equipped_rig(
            "glue::processing::toolbelt::tests::two_players_at_one_compartment_share_what_it_holds",
            20,
            &[(1, 0), (2, 0)],
            |s, _| {
                tick(s);
                tick(s);
                let mut hands = [held(s, 1), held(s, 2)];
                hands.sort_unstable();
                assert_eq!((hands, boxed(s)), ([0, 20], 0));
            },
        );
    }

    /// An item dropped, then the hands swapped: what the slot holds now isn't the box's.
    #[test]
    fn a_slot_that_holds_another_item_by_now_is_let_go() {
        equipped_rig(
            "glue::processing::toolbelt::tests::a_slot_that_holds_another_item_by_now_is_let_go",
            20,
            &[(1, 32)],
            |s, one| {
                tick(s);
                hold(s, 1, with_count(&one, 31));
                tick(s);
                let other = s.stack("minecraft:coal", 7);
                hold(s, 1, Some(other.clone()));
                tick(s);
                tick(s);
                let player = crate::glue::player_of(s, 1).unwrap();
                assert_eq!(hotbar_stack(s, player, 0), Some(other));
                assert_eq!(boxed(s), 20);
                assert!(equipped(s, player).is_empty());
            },
        );
    }

    #[test]
    fn a_refill_or_a_deposit_changes_both_sides_or_neither() {
        equipped_rig(
            "glue::processing::toolbelt::tests::a_refill_or_a_deposit_changes_both_sides_or_neither",
            20,
            &[(1, 40)],
            |s, one| {
                let player = crate::glue::player_of(s, 1).unwrap();
                tick(s);
                tick(s);
                assert_eq!((held(s, 1), boxed(s)), (32, 28), "what is over goes back");
                // Inventory slot 99 refuses any stack.
                refill(&mut s.level(), player, 99, None, (BOX, 0), 5);
                assert_eq!(boxed(s), 28);
                let five = with_count(&one, 5).unwrap();
                deposit(&mut s.level(), player, 99, &five, 5, |lv, s| {
                    distribute(lv, BOX, 0, s, false)
                });
                assert_eq!(boxed(s), 28);
                // A compartment that has no kind any more takes nothing.
                deposit(&mut s.level(), player, 0, &five, 5, |lv, s| {
                    distribute(lv, BOX, 3, s, false)
                });
                assert_eq!((held(s, 1), boxed(s)), (32, 28));
            },
        );
    }

    #[test]
    fn equipping_a_box_that_refuses_the_item_moves_nothing() {
        equipped_rig(
            "glue::processing::toolbelt::tests::equipping_a_box_that_refuses_the_item_moves_nothing",
            20,
            &[(1, 10)],
            |s, _| {
                let player = crate::glue::player_of(s, 1).unwrap();
                set_equipped(s, player, &[]);
                s.refuse_slots.insert(BOX);
                equip(s, player, Some(BOX), 1, 0);
                assert_eq!((held(s, 1), boxed(s)), (10, 20));
                assert!(equipped(s, player).is_empty());
                s.refuse_slots.clear();
                equip(s, player, Some(BOX), 1, 0);
                assert_eq!((held(s, 1), boxed(s)), (0, 30));
                assert_eq!(equipped(s, player), [(0, BOX, 1)]);
            },
        );
    }

    #[test]
    fn a_compartment_with_an_unknown_item_is_left_alone() {
        equipped_rig(
            "glue::processing::toolbelt::tests::a_compartment_with_an_unknown_item_is_left_alone",
            20,
            &[],
            |s, one| {
                use crate::platform::HostTransaction as _;
                let before = boxed(s);
                let unknown = (BOX, 1);
                s.unknown_slots.insert(unknown);
                let five = with_count(&one, 5).unwrap();
                let items = ToolboxItems {
                    dimension: "minecraft:overworld".into(),
                    pos: BOX,
                };
                let resource = ItemResource::of(&five);
                let host: &mut dyn ServerHost = s;
                let put = host.transaction(|host, tx| items.insert_at(host, tx, 0, &resource, 5));
                assert_eq!(put.unwrap(), 0);
                assert!(s.unknown_slots.contains(&unknown));
                assert_eq!(stored(&s.level(), BOX)[0].as_ref().unwrap().count(), before);
                s.unknown_slots.clear();
                assert_eq!(boxed(s), before);
            },
        );
    }

    #[test]
    fn seed_kinds_uses_the_first_occupied_slot_and_never_replaces_a_kind() {
        let mut host = FakeHost::new();
        let diamond = Identifier::parse("minecraft:diamond").unwrap();
        let copper = Identifier::parse("minecraft:copper_ingot").unwrap();
        host.registries
            .resolve_items([diamond.clone(), copper.clone()])
            .unwrap();
        let diamond = host.item_key(&diamond).unwrap();
        let copper = ItemStack::of(host.item_key(&copper).unwrap());
        let mut kinds = Filters::default();
        let mut slots = vec![None; tb::STORED];
        slots[1] = Some(ItemStack::new(diamond, 7).unwrap());
        slots[2] = Some(copper.clone());

        assert!(seed_kinds(&host, &mut kinds, &slots));
        assert_eq!(kinds[0], ItemStack::of(diamond).to_nbt(&host));
        assert!(kinds[0].is_some());
        assert!(kinds[1..].iter().all(Option::is_none));
        let saved = kinds.clone();

        slots[1] = None;
        assert!(!seed_kinds(&host, &mut kinds, &slots));
        assert_eq!(kinds, saved);
        slots[2] = None;
        assert!(!seed_kinds(&host, &mut kinds, &slots));
        assert_eq!(kinds, saved);
    }

    #[test]
    fn the_hook_lets_one_tool_s_damages_share_a_compartment_without_a_host() {
        let mut host = FakeHost::new();
        let ids = ["minecraft:iron_pickaxe", "minecraft:diamond"];
        host.registries
            .resolve_items(ids.map(|i| Identifier::parse(i).unwrap()))
            .unwrap();
        let pickaxe = "minecraft:iron_pickaxe";
        host.registries
            .item_component(pickaxe, "minecraft:max_stack_size", Tag::Int(1))
            .item_component(pickaxe, "minecraft:max_damage", Tag::Int(250));
        super::super::stacks::publish_test_items(&host, &ids);
        let stack = |id: &str| {
            ItemStack::new(host.item_key(&Identifier::parse(id).unwrap()).unwrap(), 1).unwrap()
        };
        let worn = |damage| {
            let mut s = stack(pickaxe);
            s.set_components(Compound::from([(
                "minecraft:damage".into(),
                Tag::Int(damage),
            )]))
            .unwrap();
            s
        };
        let mut kinds = Filters::default();
        kinds[0] = kind_of(&host, &worn(5));
        let mut items = vec![None; tb::STORED];
        items[STACKS_PER_COMPARTMENT] = Some(worn(90));
        let entity = crate::platform::ModBlockEntity::new(
            TOOLBOX_ID.into(),
            crate::platform::item::containers::ModBlockEntityFields {
                nbt: Compound::from([("Compartments".into(), write_kinds(&kinds))]),
                items,
                data: Vec::new(),
            },
        );
        let place = |slot, s: ItemStack| can_place_item(&entity, slot, &s);

        // A kept worn pickaxe takes the same tool however worn, and nothing else.
        assert!(place(0, worn(40)));
        assert!(place(1, stack(pickaxe)));
        assert!(!place(0, stack("minecraft:diamond")));
        // So does a compartment holding one.
        assert!(place(STACKS_PER_COMPARTMENT + 1, worn(7)));
        assert!(!place(
            STACKS_PER_COMPARTMENT + 1,
            stack("minecraft:diamond")
        ));
    }

    #[test]
    fn the_hook_keeps_a_compartment_to_its_kept_kind_without_a_host() {
        let mut host = FakeHost::new();
        let ids = [
            "minecraft:diamond",
            "minecraft:copper_ingot",
            "minecraft:shulker_box",
        ];
        host.registries
            .resolve_items(ids.map(|i| Identifier::parse(i).unwrap()))
            .unwrap();
        super::super::stacks::publish_test_items(&host, &ids);
        let stack = |id: &str, n| {
            ItemStack::new(host.item_key(&Identifier::parse(id).unwrap()).unwrap(), n).unwrap()
        };
        let mut kinds = Filters::default();
        kinds[0] = kind_of(&host, &stack("minecraft:diamond", 3));
        let mut items = vec![None; tb::STORED];
        items[STACKS_PER_COMPARTMENT] = Some(stack("minecraft:copper_ingot", 5));
        let entity = crate::platform::ModBlockEntity::new(
            TOOLBOX_ID.into(),
            crate::platform::item::containers::ModBlockEntityFields {
                nbt: Compound::from([("Compartments".into(), write_kinds(&kinds))]),
                items,
                data: Vec::new(),
            },
        );
        let place = |slot, id| can_place_item(&entity, slot, &stack(id, 1));

        // Compartment 0 is empty but keeps the diamond's kind.
        assert!(place(0, "minecraft:diamond"));
        assert!(!place(3, "minecraft:copper_ingot"));
        // Compartment 1 has no kept kind: what it holds decides.
        assert!(place(STACKS_PER_COMPARTMENT + 2, "minecraft:copper_ingot"));
        assert!(!place(STACKS_PER_COMPARTMENT, "minecraft:diamond"));
        // An empty compartment takes any kind, but never what can't go inside an item.
        assert!(place(2 * STACKS_PER_COMPARTMENT, "minecraft:copper_ingot"));
        assert!(!place(2 * STACKS_PER_COMPARTMENT, "minecraft:shulker_box"));
        assert!(!place(tb::STORED, "minecraft:diamond"));
    }

    #[test]
    fn a_write_with_an_enclosing_transactions_context_is_refused() {
        let mut host = FakeHost::new();
        let diamond = Identifier::parse("minecraft:diamond").unwrap();
        host.registries.resolve_items([diamond.clone()]).unwrap();
        let diamond = ItemResource::of(&ItemStack::of(host.item_key(&diamond).unwrap()));
        let toolbox = ToolboxItems {
            dimension: "minecraft:overworld".into(),
            pos: [0, 8, 0],
        };
        let r = host.transaction(|host, outer| {
            let inner = host.transaction(|host, _| {
                let put = toolbox.insert_at(host, outer, 0, &diamond, 1);
                let took = toolbox.extract_at(host, outer, 0, &diamond, 1);
                assert_eq!(
                    (put, took),
                    (
                        Err(TransactionError::InvalidContext),
                        Err(TransactionError::InvalidContext)
                    )
                );
                Ok::<_, ()>(())
            });
            assert!(inner.is_ok());
            Ok::<_, ()>(())
        });
        assert!(r.is_ok());
    }
}
