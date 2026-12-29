//! What Create's depots, item vaults and chutes give and take through `ITEMS`, for hoppers,
//! pipes and other mods (their `IItemHandler`s), ahead of the game's plain slots: their stacks
//! live in their block entities' slots, so the game's journal covers every write. The engine
//! learns of a change at its commit (`contents_changed`), but for a depot's held stack: the
//! game tells of no write to a mod's own block entity, so its handler sets it as it moves.

use super::super::states;
use super::super::world::{level_index, with_world};
use super::items;
use crate::glue::items::filters;
use crate::glue::journal::StoreJournal;
use crate::glue::processing::stacks;
use crate::platform::{
    BlockEntityItemError, BlockEntityRef, BlockSide, ItemResource, ItemStack, LevelRef,
    Overanswered, ResourceHandler, RootCommitJournal, ServerHost, SnapshotJournal,
    TransactionContext, TransactionError,
};
use create_engine::Block;
use create_engine::journal::Store;

/// The engine's index of `level`.
fn dim_of(host: &dyn crate::platform::Host, level: LevelRef) -> Option<usize> {
    level_index(&level.dimension().id(host).map(str::to_owned)?)
}

/// The Create block at `pos` and its state's facts.
fn block_at(
    host: &dyn crate::platform::Host,
    level: LevelRef,
    pos: [i32; 3],
) -> Option<(Block, create_engine::parts::StateInfo)> {
    let id = states::id(level.block_state(host, pos)?)?;
    with_world(|w| w.table.get(id).map(|(b, i)| (b, *i))).flatten()
}

/// Offers the handler `side` asks the block of: a depot's, a belt segment's, a vault's or a
/// chute's; none for the rest.
pub fn offer(
    _level: &dyn crate::platform::LevelHost,
    side: BlockSide,
    state: crate::platform::BlockState,
    _entity: BlockEntityRef,
    offer: &mut crate::platform::BlockCapabilityOffer<'_, dyn ResourceHandler<ItemResource>>,
) {
    if let Some(handler) = provide(side, state) {
        offer.offer(|| handler);
    }
}

pub(in crate::glue) fn provide(
    side: BlockSide,
    state: crate::platform::BlockState,
) -> Option<Box<dyn ResourceHandler<ItemResource>>> {
    let id = states::id(state)?;
    let block = with_world(|w| w.table.get(id).map(|(b, _)| b)).flatten()?;
    let dim = super::super::world::level_of(side.level)?;
    let at = At {
        level: side.level,
        pos: side.pos,
        dim,
    };
    match block {
        Block::Depot | Block::TrackStation | Block::WeightedEjector => {
            Some(Box::new(DepotItems(at)))
        }
        Block::Belt => belt_items(at),
        // `BeltTunnelBlockEntity.registerCapabilities`: the belt's below.
        Block::AndesiteTunnel => belt_items(at.below()),
        // `ItemDrainBlockEntity.registerCapabilities`: one for each horizontal side.
        Block::ItemDrain => {
            let from = super::belt_inputs::dir(side.side?);
            (from.axis() != create_engine::kinetics::Axis::Y)
                .then(|| Box::new(DrainItems { at, from }) as _)
        }
        Block::ItemVault => {
            let parts = with_world(|w| w.dims[dim].vaults.inventory(side.pos)).flatten()?;
            Some(Box::new(VaultItems { at, parts }))
        }
        Block::Chute | Block::SmartChute => Some(Box::new(ChuteItems(at))),
        Block::PortableStorageInterface => Some(crate::glue::contraptions::interface::items(
            at.level, dim, at.pos,
        )),
        Block::BrassTunnel => Some(Box::new(TunnelItems(at))),
        Block::Packager | Block::Repackager | Block::PackageFrogport => {
            crate::glue::packages::packager_items(side, dim)
        }
        b if create_engine::dye::is_postbox(b) => crate::glue::packages::packager_items(side, dim),
        _ => None,
    }
}

/// `BeltBlockEntity.registerCapabilities`: none where the belt cannot transport
/// (`canTransportObjects`: not sideways or vertical).
fn belt_items(at: At) -> Option<Box<dyn ResourceHandler<ItemResource>>> {
    with_world(|w| {
        let d = &w.dims[at.dim];
        d.belts
            .get(d.belt_of.get(&at.pos)?)
            .map(|b| b.segment.transports())
    })
    .flatten()
    .unwrap_or(false)
    .then(|| Box::new(BeltItems(at)) as _)
}

#[derive(Clone, Copy)]
struct At {
    level: LevelRef,
    pos: [i32; 3],
    dim: usize,
}

impl At {
    fn entity(&self, host: &dyn crate::platform::Host, pos: [i32; 3]) -> Option<BlockEntityRef> {
        host.block_entity(self.level, pos)
    }

    fn below(self) -> At {
        let [x, y, z] = self.pos;
        At {
            pos: [x, y - 1, z],
            ..self
        }
    }
}

fn read(
    host: &dyn crate::platform::Host,
    e: Option<BlockEntityRef>,
    slot: usize,
) -> Option<ItemStack> {
    e?.item_slot(host, slot as u32).ok().flatten()
}

fn limit(host: &dyn crate::platform::Host, resource: &ItemResource) -> u32 {
    items::slot_limit(host, resource.as_stack())
}

/// `getStackInSlot(slot).getOrDefault(MAX_STACK_SIZE, 64)`.
fn held_limit(host: &dyn crate::platform::Host, e: Option<BlockEntityRef>, slot: usize) -> u32 {
    read(host, e, slot).map_or(64, |s| items::max_stack(host, &s))
}

/// Takes up to `amount` of `resource` out of slot `slot` of `e`.
fn take(
    host: &mut dyn ServerHost,
    tx: &TransactionContext,
    e: Option<BlockEntityRef>,
    slot: usize,
    resource: &ItemResource,
    amount: u32,
) -> Result<u32, TransactionError<Overanswered>> {
    let Some(e) = e else { return Ok(0) };
    let Some(held) = read(&*host, Some(e), slot) else {
        return Ok(0);
    };
    if !resource.matches(&held) {
        return Ok(0);
    }
    let n = held.count().min(amount);
    if n == 0 {
        return Ok(0);
    }
    let rest = held.shrink(n);
    match e.set_item_slot(host, tx, slot as u32, rest) {
        Ok(_) => Ok(n),
        Err(BlockEntityItemError::InvalidContext) => Err(TransactionError::InvalidContext),
        Err(_) => Ok(0),
    }
}

/// Puts up to `amount` of `resource` onto slot `slot` of `e`, up to `room` in all there.
fn put(
    host: &mut dyn ServerHost,
    tx: &TransactionContext,
    e: BlockEntityRef,
    slot: usize,
    resource: &ItemResource,
    amount: u32,
    room: u32,
) -> Result<u32, TransactionError<Overanswered>> {
    if stacks::holds_unknown(&*host, e, slot as u32) {
        return Ok(0);
    }
    let held = read(&*host, Some(e), slot);
    let now = held.as_ref().map_or(0, ItemStack::count);
    if held.as_ref().is_some_and(|h| !resource.matches(h)) {
        return Ok(0);
    }
    let n = amount.min(room.saturating_sub(now));
    if n == 0 {
        return Ok(0);
    }
    let Some(stack) = resource.to_stack(now + n) else {
        return Ok(0);
    };
    match e.set_item_slot(host, tx, slot as u32, Some(stack)) {
        Ok(_) => Ok(n),
        Err(BlockEntityItemError::InvalidContext) => Err(TransactionError::InvalidContext),
        Err(_) => Ok(0),
    }
}

/// `DepotItemHandler` (the ejector's `DepotBehaviour` too): in only to the held slot; a depot
/// while it holds nothing (`canMergeItems` false), an ejector only while charged, merging onto
/// what it holds up to its stack size (`enableMerging`, `getRemainingSpace`); out of every slot.
/// The held stack's motion and what goes onto an ejector already holding a stack (`incoming`)
/// are the engine's, written at once under the depot's [`StoreJournal`]; the slots are the block
/// entity's.
struct DepotItems(At);

impl DepotItems {
    /// `acceptedItems.test`.
    fn accepts(&self, host: &dyn crate::platform::Host, resource: &ItemResource) -> bool {
        let id = super::items::id_of(host, resource.as_stack());
        super::depot::accepts(self.0.dim, self.0.pos, &id)
    }

    /// `insertItem` on an ejector (`DepotBehaviour.insert` with merging): onto an empty one
    /// into the held slot, arriving from above (`handler_motion`); onto a held stack into
    /// `incoming`.
    fn merge(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        e: BlockEntityRef,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        let Some(stack) = resource
            .to_stack(amount.min(u32::from(u8::MAX)))
            .filter(|_| amount > 0)
        else {
            return Ok(0);
        };
        let Some(dimension) = self.0.level.dimension().id(&*host).map(str::to_owned) else {
            return Ok(0);
        };
        let Some(mut lv) = super::super::server::ServerLevel::new(host, &dimension) else {
            return Ok(0);
        };
        let key = super::items::key_of(&*lv.host, &stack);
        let count = stack.count().min(u32::from(u8::MAX)) as u8;
        let pos = self.0.pos;
        let motion = super::depot::handler_motion(&lv, pos, &key);
        let held = read(&*lv.host, Some(e), 0).is_some();
        let left = super::depot::merge_insert(&mut lv, pos, &key, count, motion, true);
        let n = count - left;
        if n == 0 {
            return Ok(0);
        }
        let dim = self.0.dim;
        if held {
            let i = create_engine::depot::Incoming {
                item: key,
                count: n,
                motion,
            };
            slide_in_journaled(host, tx, dim, pos, i)?;
            return Ok(u32::from(n));
        }
        let n = put(host, tx, e, 0, resource, u32::from(n), u32::from(n))?;
        if n > 0 {
            hold_journaled(host, tx, dim, pos, Some(motion))?;
        }
        Ok(n)
    }

    /// `DepotBehaviour.insert` onto an empty depot: the stack put into its held slot is its held
    /// stack, arriving from above (`handler_motion`).
    fn arrived(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        e: BlockEntityRef,
    ) -> Result<(), TransactionError<Overanswered>> {
        let Some(dimension) = self.0.level.dimension().id(&*host).map(str::to_owned) else {
            return Ok(());
        };
        let Some(motion) =
            super::super::server::ServerLevel::new(host, &dimension).and_then(|lv| {
                let stack = read(&*lv.host, Some(e), 0)?;
                let key = super::items::key_of(&*lv.host, &stack);
                Some(super::depot::handler_motion(&lv, self.0.pos, &key))
            })
        else {
            return Ok(());
        };
        hold_journaled(host, tx, self.0.dim, self.0.pos, Some(motion))?;
        let sound = create_engine::depot::arrival_sound(motion.from.is_some());
        crate::glue::processing::play_when_kept(host, tx, self.0.level, self.0.pos, sound)?;
        Ok(())
    }
}

impl ResourceHandler<ItemResource> for DepotItems {
    fn size(&self, _host: &mut dyn ServerHost) -> usize {
        create_engine::depot::SLOTS
    }
    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemResource> {
        read(&*host, self.0.entity(&*host, self.0.pos), index).map(|s| ItemResource::of(&s))
    }
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        read(&*host, self.0.entity(&*host, self.0.pos), index).map_or(0, |s| s.count())
    }
    /// `getSlotLimit`: the main slot's `maxStackSize` (an ejector's setting, else the held
    /// stack's), 64 for the outputs.
    fn capacity(
        &self,
        host: &mut dyn ServerHost,
        index: usize,
        resource: Option<&ItemResource>,
    ) -> u32 {
        if let Some(resource) = resource {
            return limit(&*host, resource);
        }
        if index != 0 {
            return 64;
        }
        let ejector = with_world(|w| {
            w.dims[self.0.dim]
                .ejectors
                .get(&self.0.pos)
                .map(|e| u32::from(e.max_stack))
        })
        .flatten();
        ejector.unwrap_or_else(|| held_limit(&*host, self.0.entity(&*host, self.0.pos), 0))
    }
    /// `isItemValid`: the main slot, for what the depot takes.
    fn is_valid(&self, host: &mut dyn ServerHost, index: usize, resource: &ItemResource) -> bool {
        index == 0 && self.accepts(&*host, resource)
    }
    fn insert_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        if index != 0 {
            return Ok(0);
        }
        let Some(e) = self.0.entity(&*host, self.0.pos) else {
            return Ok(0);
        };
        if with_world(|w| w.dims[self.0.dim].ejectors.contains_key(&self.0.pos)) == Some(true) {
            return self.merge(host, tx, e, resource, amount);
        }
        if !self.accepts(&*host, resource) {
            return Ok(0);
        }
        if !(0..create_engine::depot::SLOTS as u32).all(|i| stacks::is_free(&*host, e, i)) {
            return Ok(0);
        }
        let max = limit(&*host, resource);
        let n = put(host, tx, e, 0, resource, amount, max)?;
        if n > 0 {
            self.arrived(host, tx, e)?;
        }
        Ok(n)
    }
    fn extract_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        let e = self.0.entity(&*host, self.0.pos);
        let n = take(host, tx, e, index, resource, amount)?;
        // `extractItem`: a held stack taken whole is no longer held.
        if n > 0 && index == 0 {
            if read(&*host, e, 0).is_none() {
                hold_journaled(host, tx, self.0.dim, self.0.pos, None)?;
            } else if super::depot::is_station(self.0.dim, self.0.pos) {
                // The game tells of no part taken, and the port has to know what is left.
                with_world(|w| w.depot_changed(self.0.dim, self.0.pos));
            }
        }
        Ok(n)
    }
}

/// `DepotBehaviour`'s `heldItem` set in `tx` (None: taken), the depot's journal enlisted first.
fn hold_journaled(
    host: &mut dyn ServerHost,
    tx: &TransactionContext,
    dim: usize,
    pos: [i32; 3],
    held: Option<create_engine::depot::Held>,
) -> Result<(), TransactionError<Overanswered>> {
    StoreJournal::enlist(host, tx, dim, Store::Depot, pos)?;
    with_world(|w| w.tx_depot_put(dim, pos, held));
    Ok(())
}

/// `incoming.add(i)` in `tx`, the depot's journal enlisted first.
fn slide_in_journaled(
    host: &mut dyn ServerHost,
    tx: &TransactionContext,
    dim: usize,
    pos: [i32; 3],
    i: create_engine::depot::Incoming,
) -> Result<(), TransactionError<Overanswered>> {
    StoreJournal::enlist(host, tx, dim, Store::Depot, pos)?;
    with_world(|w| w.tx_depot_add_incoming(dim, pos, i));
    Ok(())
}

/// `ItemHandlerBeltSegment` (registered by `BeltBlockEntity.registerCapabilities`): the belt
/// segment's own slot. In: onto the segment while `canInsertAt` allows, limited to one stack,
/// from the next tick (`addItem`); out: `getStackAtOffset`, split in place, one it empties only
/// marked `toRemove`. Writes go straight to the engine's belt, as Create's do, under the belt's
/// [`StoreJournal`]: an abort puts the belt back, and clients and saves hear of them at the
/// outermost commit.
struct BeltItems(At);

impl BeltItems {
    /// `getStackAtOffset(offset)`: the engine's first item inside the segment at `pos`, with
    /// the segment's offset in its belt.
    fn stack_at(
        &self,
        host: &dyn crate::platform::Host,
    ) -> Option<([i32; 3], i32, create_engine::belt::Item)> {
        let dim = dim_of(host, self.0.level)?;
        with_world(|w| {
            let d = &w.dims[dim];
            let c = d.belt_of.get(&self.0.pos).copied()?;
            let b = d.belts.get(&c)?;
            if !b.segment.transports() {
                return None;
            }
            let i = b.chain.iter().position(|p| *p == self.0.pos)? as i32;
            b.items.stack_at(i).map(|s| (c, i, s.clone()))
        })
        .flatten()
    }
}

impl ResourceHandler<ItemResource> for BeltItems {
    fn size(&self, _host: &mut dyn ServerHost) -> usize {
        1
    }
    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemResource> {
        if index != 0 {
            return None;
        }
        let (_, _, item) = self.stack_at(&*host)?;
        let dimension = self.0.level.dimension().id(&*host).map(str::to_owned)?;
        let lv = super::super::server::ServerLevel::new(host, &dimension)?;
        super::belt::belt_stack(&lv, &item).map(|s| ItemResource::of(&s))
    }
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        if index != 0 {
            return 0;
        }
        self.stack_at(&*host)
            .map_or(0, |(_, _, s)| u32::from(s.count))
    }
    /// `getSlotLimit`: the stack at the offset's own limit, else 64.
    fn capacity(
        &self,
        host: &mut dyn ServerHost,
        index: usize,
        resource: Option<&ItemResource>,
    ) -> u32 {
        match resource {
            Some(resource) => limit(&*host, resource),
            None => self
                .resource(host, index)
                .map_or(64, |r| items::max_stack(&*host, r.as_stack())),
        }
    }
    fn insert_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        if index != 0 {
            return Ok(0);
        }
        let Some(stack) = resource.to_stack(amount.min(u32::from(u8::MAX))) else {
            return Ok(0);
        };
        let Some(dimension) = self.0.level.dimension().id(&*host).map(str::to_owned) else {
            return Ok(0);
        };
        let Some(mut lv) = super::super::server::ServerLevel::new(host, &dimension) else {
            return Ok(0);
        };
        // `insertItem`: canInsertAt, the count limited to one stack, the rest refused.
        let (id, progress) = super::belt::belt_name(&*lv.host, &stack);
        let count = stack.count().min(u32::from(u8::MAX)) as u8;
        let takes =
            super::belt::put_on_from_above(&mut lv, self.0.pos, &id, count, progress.clone(), true)
                .is_some_and(|left| left < count);
        let Some(put) = takes
            .then(|| super::belt::from_above(&lv, self.0.pos, &id, count, progress))
            .flatten()
        else {
            return Ok(0);
        };
        let dim = lv.dim;
        insert_journaled(host, tx, dim, put)
    }
    fn extract_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        if index != 0 {
            return Ok(0);
        }
        let Some((c, segment, item)) = self.stack_at(&*host) else {
            return Ok(0);
        };
        let Some(dimension) = self.0.level.dimension().id(&*host).map(str::to_owned) else {
            return Ok(0);
        };
        let Some(lv) = super::super::server::ServerLevel::new(host, &dimension) else {
            return Ok(0);
        };
        if !super::belt::belt_stack(&lv, &item).is_some_and(|s| resource.matches(&s)) {
            return Ok(0);
        }
        let dim = lv.dim;
        let amount = amount.min(u32::from(u8::MAX)) as u8;
        let takes = with_world(|w| w.extract_belt_item(dim, c, segment, amount, true))
            .flatten()
            .is_some_and(|(_, n)| n > 0);
        if !takes {
            return Ok(0);
        }
        extract_journaled(host, tx, dim, c, segment, amount)
    }
}

/// `insertItem` of `put` in `tx`, the belt's journal enlisted first.
fn insert_journaled(
    host: &mut dyn ServerHost,
    tx: &TransactionContext,
    dim: usize,
    put: super::belt::FromAbove,
) -> Result<u32, TransactionError<Overanswered>> {
    StoreJournal::enlist(host, tx, dim, Store::Belt, put.controller)?;
    let n = put.item.count;
    let put_on =
        with_world(|w| w.belt_tx_insert(dim, put.controller, put.index, put.movement, put.item));
    Ok(if put_on == Some(true) {
        u32::from(n)
    } else {
        0
    })
}

/// `extractItem` of up to `amount` at `segment` in `tx`, the belt's journal enlisted first.
fn extract_journaled(
    host: &mut dyn ServerHost,
    tx: &TransactionContext,
    dim: usize,
    controller: [i32; 3],
    segment: i32,
    amount: u8,
) -> Result<u32, TransactionError<Overanswered>> {
    StoreJournal::enlist(host, tx, dim, Store::Belt, controller)?;
    Ok(
        with_world(|w| w.belt_tx_extract(dim, controller, segment, amount))
            .flatten()
            .map_or(0, |(_, n)| u32::from(n)),
    )
}

/// `ItemVaultBlockEntity`'s capability: the whole vault's stacks (`CombinedInvWrapper` of each
/// block's `ItemStackHandler`, `vaultCapacity` stacks a block), in and out through any face.
struct VaultItems {
    at: At,
    parts: Vec<[i32; 3]>,
}

impl VaultItems {
    fn slot(&self, index: usize) -> Option<([i32; 3], usize)> {
        let n = create_engine::vault::SLOTS;
        Some((*self.parts.get(index / n)?, index % n))
    }
}

impl ResourceHandler<ItemResource> for VaultItems {
    fn size(&self, _host: &mut dyn ServerHost) -> usize {
        self.parts.len() * create_engine::vault::SLOTS
    }
    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemResource> {
        let (pos, slot) = self.slot(index)?;
        read(&*host, self.at.entity(&*host, pos), slot).map(|s| ItemResource::of(&s))
    }
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        let Some((pos, slot)) = self.slot(index) else {
            return 0;
        };
        read(&*host, self.at.entity(&*host, pos), slot).map_or(0, |s| s.count())
    }
    fn capacity(
        &self,
        host: &mut dyn ServerHost,
        _index: usize,
        resource: Option<&ItemResource>,
    ) -> u32 {
        resource.map_or(64, |r| limit(&*host, r))
    }
    fn insert_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        let Some((pos, slot)) = self.slot(index) else {
            return Ok(0);
        };
        let Some(e) = self.at.entity(&*host, pos) else {
            return Ok(0);
        };
        let room = limit(&*host, resource);
        let n = put(host, tx, e, slot, resource, amount, room)?;
        if n > 0 {
            vault_changed(self.at.dim, pos);
        }
        Ok(n)
    }
    fn extract_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        let Some((pos, slot)) = self.slot(index) else {
            return Ok(0);
        };
        let e = self.at.entity(&*host, pos);
        let n = take(host, tx, e, slot, resource, amount)?;
        if n > 0 {
            vault_changed(self.at.dim, pos);
        }
        Ok(n)
    }
}

/// `ItemVaultBlockEntity`'s `onContentsChanged`: the comparators around the whole vault look
/// again (`updateComparators`). A slot write through `ITEMS` tells the game nothing
/// (`contents_changed`), so the vault's handler tells them; the read is after the level's tick,
/// from the committed slots.
fn vault_changed(dim: usize, pos: [i32; 3]) {
    crate::glue::redstone::analog_touched(dim, pos);
}

/// `ChuteItemHandler`: one stack, taken only while the chute holds nothing and it may take
/// the item (`canAcceptItem`: a smart chute's filter, and not while powered).
struct ChuteItems(At);

impl ResourceHandler<ItemResource> for ChuteItems {
    fn size(&self, _host: &mut dyn ServerHost) -> usize {
        1
    }
    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemResource> {
        read(&*host, self.0.entity(&*host, self.0.pos), index).map(|s| ItemResource::of(&s))
    }
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        read(&*host, self.0.entity(&*host, self.0.pos), index).map_or(0, |s| s.count())
    }
    /// `getSlotLimit`: the held stack's limit, else 64.
    fn capacity(
        &self,
        host: &mut dyn ServerHost,
        index: usize,
        resource: Option<&ItemResource>,
    ) -> u32 {
        match resource {
            Some(resource) => limit(&*host, resource),
            None => held_limit(&*host, self.0.entity(&*host, self.0.pos), index),
        }
    }
    fn is_valid(&self, host: &mut dyn ServerHost, index: usize, resource: &ItemResource) -> bool {
        index == 0 && accepts(&*host, self.0, resource.as_stack())
    }
    fn insert_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        if index != 0 || !accepts(&*host, self.0, resource.as_stack()) {
            return Ok(0);
        }
        let Some(e) = self.0.entity(&*host, self.0.pos) else {
            return Ok(0);
        };
        if !stacks::is_free(&*host, e, 0) {
            return Ok(0);
        }
        let room = limit(&*host, resource);
        let n = put(host, tx, e, 0, resource, amount, room)?;
        if n > 0 {
            chute_given(host, self.0);
        }
        Ok(n)
    }
    fn extract_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        let e = self.0.entity(&*host, self.0.pos);
        take(host, tx, e, index, resource, amount)
    }
}

/// `ChuteItemHandler.insertItem` → `ChuteBlockEntity.setItem`: the stack starts moving from the
/// top, or from the bottom while the fans blow up the chute. A vanilla hopper's insert reaches
/// the chute at no commit it hears of (no `contents_changed`), so it is told here; should the
/// transaction abort, the chute's next tick finds it empty and lets it go again.
fn chute_given(host: &mut dyn ServerHost, at: At) {
    let Some(dimension) = at.level.dimension().id(&*host).map(str::to_owned) else {
        return;
    };
    let Some(lv) = super::super::server::ServerLevel::new(host, &dimension) else {
        return;
    };
    let start = if super::chute::chute_motion(&lv, at.pos) > 0.0 {
        0.0
    } else {
        1.0
    };
    with_world(|w| {
        if !w.dims[at.dim].chutes.contains_key(&at.pos) {
            w.set_chute_position(at.dim, at.pos, start);
        }
    });
}

/// `ChuteBlockEntity.canAcceptItem` / `SmartChuteBlockEntity.canAcceptItem`.
fn accepts(host: &dyn crate::platform::Host, at: At, stack: &ItemStack) -> bool {
    match block_at(host, at.level, at.pos) {
        Some((Block::Chute, _)) => true,
        Some((Block::SmartChute, info)) => {
            !info.powered
                && with_world(|w| {
                    filters::passes(host, w.dims[at.dim].chute_filters.get(&at.pos), stack)
                })
                .unwrap_or(false)
        }
        _ => false,
    }
}

/// `BrassTunnelItemHandler`: one slot, the stack the tunnel hands out. A distributing tunnel
/// (`hasDistributionBehaviour`) takes a stack, up to its stack size, while it holds none and
/// hands out with no synchronized group (`canTakeItems`); otherwise inserts pass to the belt
/// below (`getBeltCapability`), and extraction always delegates to the belt below. A write to
/// the slot gives no `contents_changed`, so a real insert has the outermost commit take the slot
/// as `setStackToDistribute` (`tunnel::slot_changed`); an aborted or simulated one gives none.
struct TunnelItems(At);

impl TunnelItems {
    fn belt(&self) -> BeltItems {
        BeltItems(self.0.below())
    }

    fn target(&self, host: &mut dyn ServerHost) -> Option<create_engine::tunnel::HandlerTarget> {
        let dimension = self.0.level.dimension().id(&*host).map(str::to_owned)?;
        let lv = super::super::server::ServerLevel::new(host, &dimension)?;
        let pos = self.0.pos;
        let target = super::tunnel::handler_target(&lv, pos)?;
        if target == create_engine::tunnel::HandlerTarget::Distribute && !lv.slot_free(pos, 0) {
            return Some(create_engine::tunnel::HandlerTarget::Busy);
        }
        Some(target)
    }
}

impl ResourceHandler<ItemResource> for TunnelItems {
    fn size(&self, _host: &mut dyn ServerHost) -> usize {
        1
    }
    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemResource> {
        read(&*host, self.0.entity(&*host, self.0.pos), index).map(|s| ItemResource::of(&s))
    }
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        read(&*host, self.0.entity(&*host, self.0.pos), index).map_or(0, |s| s.count())
    }
    /// `getSlotLimit`: the stack to distribute's limit, else 64.
    fn capacity(
        &self,
        host: &mut dyn ServerHost,
        index: usize,
        resource: Option<&ItemResource>,
    ) -> u32 {
        match resource {
            Some(resource) => limit(&*host, resource),
            None => held_limit(&*host, self.0.entity(&*host, self.0.pos), index),
        }
    }
    fn insert_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        match self.target(host) {
            Some(create_engine::tunnel::HandlerTarget::BeltBelow) => {
                self.belt().insert_at(host, tx, index, resource, amount)
            }
            Some(create_engine::tunnel::HandlerTarget::Distribute) if index == 0 => {
                let Some(e) = self.0.entity(&*host, self.0.pos) else {
                    return Ok(0);
                };
                let room = limit(&*host, resource);
                let n = put(host, tx, e, 0, resource, amount, room)?;
                if n > 0 {
                    let dimension = self.0.level.dimension().id(&*host).map(str::to_owned);
                    let pos = self.0.pos;
                    RootCommitJournal::new(move |host: &mut dyn ServerHost| {
                        if let Some(lv) = dimension
                            .as_deref()
                            .and_then(|d| super::super::server::ServerLevel::new(host, d))
                        {
                            super::tunnel::slot_changed(&lv, pos);
                        }
                    })
                    .update_snapshots(host, tx)?;
                }
                Ok(n)
            }
            _ => Ok(0),
        }
    }
    fn extract_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        self.belt().extract_at(host, tx, index, resource, amount)
    }
}

/// `ItemDrainItemHandler`: a stack goes in from `from` while the drain holds none, one at a time
/// when it can be emptied, and travels across; what the drain holds comes out by every side.
struct DrainItems {
    at: At,
    from: create_engine::kinetics::Dir,
}

impl DrainItems {
    fn held(&self, host: &mut dyn ServerHost) -> Option<ItemStack> {
        let held = with_world(|w| {
            let d = w.dims[self.at.dim].drains.get(&self.at.pos)?;
            d.held.as_ref().map(|h| (h.item.clone(), h.count))
        })
        .flatten()?;
        items::stack_of(&*host, &held.0, u32::from(held.1))
    }
}

impl ResourceHandler<ItemResource> for DrainItems {
    fn size(&self, _host: &mut dyn ServerHost) -> usize {
        1
    }
    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemResource> {
        let held = (index == 0).then(|| self.held(host)).flatten()?;
        Some(ItemResource::of(&held))
    }
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        let held = (index == 0).then(|| self.held(host)).flatten();
        held.map_or(0, |s| s.count())
    }
    /// `getSlotLimit`: 64, and no more than a stack goes in.
    fn capacity(
        &self,
        host: &mut dyn ServerHost,
        _index: usize,
        resource: Option<&ItemResource>,
    ) -> u32 {
        resource.map_or(64, |r| limit(&*host, r))
    }
    fn insert_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        let At { level, pos, dim } = self.at;
        let count = amount.min(limit(&*host, resource));
        let Some(stack) = resource.to_stack(count).filter(|_| index == 0) else {
            return Ok(0);
        };
        let Some(dimension) = level.dimension().id(&*host).map(str::to_owned) else {
            return Ok(0);
        };
        let item = items::key_of(&*host, &stack);
        let toward = self.from.opposite();
        let free = with_world(|w| w.dims[dim].drains.get(&pos).map(|d| d.held.is_none()));
        if free.flatten() != Some(true) {
            return Ok(0);
        }
        let Some(mut lv) = super::super::server::ServerLevel::new(host, &dimension) else {
            return Ok(0);
        };
        let count = count as u8;
        let singly = crate::glue::fluids::taken_singly(&mut lv, &item, count);
        StoreJournal::enlist(host, tx, dim, Store::Drain, pos)?;
        let took = with_world(|w| {
            let d = w.dims[dim].drains.get_mut(&pos)?;
            Some(create_engine::drain::insert(
                d, &item, count, toward, &singly,
            ))
        });
        Ok(took.flatten().map_or(0, u32::from))
    }
    fn extract_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        let held = (index == 0).then(|| self.held(host)).flatten();
        if amount == 0 || !held.is_some_and(|s| resource.matches(&s)) {
            return Ok(0);
        }
        let At { pos, dim, .. } = self.at;
        StoreJournal::enlist(host, tx, dim, Store::Drain, pos)?;
        let taken = with_world(|w| {
            let d = w.dims[dim].drains.get_mut(&pos)?;
            Some(create_engine::drain::extract(d, amount))
        });
        Ok(taken.flatten().unwrap_or(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::world::with_test_world;
    use crate::platform::HostTransaction as _;
    use crate::platform::testing::FakeHost;
    use create_engine::belt::{Inventory, Item};
    use create_engine::kinetics::Dir;
    use create_engine::world::{CreateWorld, StateTable};
    use std::sync::Arc;

    const C: [i32; 3] = [0, 8, 0];

    /// A three-segment belt east of `C`, three iron ingots on its middle segment.
    fn belt_world() -> CreateWorld {
        let mut w = CreateWorld::new(StateTable::new(
            10,
            ["start", "middle", "end"].into_iter().map(|part| {
                (
                    "create:belt",
                    [("facing", "east"), ("slope", "horizontal"), ("part", part)].into_iter(),
                )
            }),
        ));
        w.block_loaded(0, C, 10);
        w.block_loaded(0, [1, 8, 0], 11);
        w.block_loaded(0, [2, 8, 0], 12);
        let mut turns = w.block_entity_ticks(0, 0);
        while turns.next(&mut w).is_some() {}
        let mut iron = Item::new("minecraft:iron_ingot", 3, 0, false);
        iron.position = 1.5;
        w.read_belt_items(0, C, Inventory::fresh(vec![iron]));
        w.dims[0].belt_changes.clear();
        w.take_belt_saved_changes(0);
        w
    }

    fn gold(segment: i32, count: u8) -> super::super::belt::FromAbove {
        let mut item = Item::new("minecraft:gold_ingot", count, 0, false);
        item.inserted_at = segment;
        item.inserted_from = Some(Dir::Up);
        item.position = segment as f32 + 0.5 + 1.0 / 16.0;
        super::super::belt::FromAbove {
            controller: C,
            index: segment,
            movement: Dir::East,
            item,
        }
    }

    /// Every item on the belt, waiting ones too, as (item, count); emptied ones left out.
    fn on_belt() -> Vec<(String, u8)> {
        let mut out: Vec<_> = with_world(|w| w.dims[0].belts[&C].items.to_save().items)
            .unwrap()
            .into_iter()
            .map(|i| (i.item.to_string(), i.count))
            .collect();
        out.sort();
        out
    }

    fn saved() -> Vec<(String, u8)> {
        let mut out: Vec<_> = with_world(|w| w.column_belts(0, 0, 0)[0].1.items.clone())
            .unwrap()
            .into_iter()
            .map(|i| (i.item.to_string(), i.count))
            .collect();
        out.sort();
        out
    }

    /// Client updates and save marks so far: (changes queued, controllers marked).
    fn told() -> (usize, usize) {
        with_world(|w| {
            let changes = std::mem::take(&mut w.dims[0].belt_changes).len();
            (changes, w.take_belt_saved_changes(0).len())
        })
        .unwrap()
    }

    fn iron(n: u8) -> (String, u8) {
        ("minecraft:iron_ingot".to_owned(), n)
    }

    fn gold_n(n: u8) -> (String, u8) {
        ("minecraft:gold_ingot".to_owned(), n)
    }

    #[test]
    fn a_simulated_insert_and_extract_leave_the_belt_and_its_journals_alone() {
        with_test_world(belt_world(), || {
            let mut host = FakeHost::new();
            let before = on_belt();
            let r = host.transaction(|host, tx| {
                assert_eq!(insert_journaled(host, tx, 0, gold(0, 5)), Ok(5));
                assert_eq!(extract_journaled(host, tx, 0, C, 1, 2), Ok(2));
                assert_eq!(on_belt(), [gold_n(5), iron(1)]);
                Err::<(), _>(())
            });
            assert_eq!(r, Err(TransactionError::Aborted(())));
            assert_eq!(on_belt(), before);
            assert_eq!(told(), (0, 0));
        });
    }

    #[test]
    fn a_committed_insert_and_extract_reach_the_belt_once_with_the_world_told_once() {
        with_test_world(belt_world(), || {
            let mut host = FakeHost::new();
            let r = host.transaction(|host, tx| {
                insert_journaled(host, tx, 0, gold(0, 5))?;
                insert_journaled(host, tx, 0, gold(2, 4))?;
                extract_journaled(host, tx, 0, C, 1, 2)
            });
            assert_eq!(r, Ok(2));
            assert_eq!(on_belt(), [gold_n(4), gold_n(5), iron(1)]);
            assert_eq!(told(), (1, 1));
            assert_eq!(saved(), [gold_n(4), gold_n(5), iron(1)]);
        });
    }

    #[test]
    fn two_inserts_on_one_segment_in_one_transaction_put_on_only_the_first() {
        with_test_world(belt_world(), || {
            let mut host = FakeHost::new();
            let r = host.transaction(|host, tx| {
                let a = insert_journaled(host, tx, 0, gold(0, 5))?;
                let b = insert_journaled(host, tx, 0, gold(0, 5))?;
                Ok::<_, TransactionError<Overanswered>>((a, b))
            });
            assert_eq!(r, Ok((5, 0)));
            assert_eq!(on_belt(), [gold_n(5), iron(3)]);
        });
    }

    #[test]
    fn extract_then_insert_in_one_root_moves_the_count_without_making_or_losing_any() {
        with_test_world(belt_world(), || {
            let mut host = FakeHost::new();
            let r = host.transaction(|host, tx| {
                let out = extract_journaled(host, tx, 0, C, 1, 3)?;
                let mut back = gold(0, 0);
                back.item = Item::new("minecraft:iron_ingot", out as u8, 0, false);
                back.item.inserted_at = 0;
                back.item.inserted_from = Some(Dir::Up);
                back.item.position = 0.5 + 1.0 / 16.0;
                insert_journaled(host, tx, 0, back)
            });
            assert_eq!(r, Ok(3));
            assert_eq!(on_belt(), [iron(3)]);
            assert_eq!(told(), (1, 1));
        });
    }

    #[test]
    fn an_aborted_nested_transaction_takes_back_only_its_own_belt_writes() {
        with_test_world(belt_world(), || {
            let mut host = FakeHost::new();
            let r = host.transaction(|host, tx| {
                extract_journaled(host, tx, 0, C, 1, 1)?;
                let inner = host.transaction(|host, tx| {
                    insert_journaled(host, tx, 0, gold(0, 5))?;
                    extract_journaled(host, tx, 0, C, 1, 1)?;
                    Err::<(), TransactionError<Overanswered>>(TransactionError::Unavailable)
                });
                assert!(inner.is_err());
                assert_eq!(on_belt(), [iron(2)]);
                Ok::<_, TransactionError<Overanswered>>(())
            });
            assert_eq!(r, Ok(()));
            assert_eq!(on_belt(), [iron(2)]);
            assert_eq!(told(), (1, 1));
        });
    }

    #[test]
    fn a_root_abort_takes_back_what_a_committed_nested_transaction_wrote() {
        with_test_world(belt_world(), || {
            let mut host = FakeHost::new();
            let before = on_belt();
            let r = host.transaction(|host, _| {
                host.transaction(|host, tx| {
                    insert_journaled(host, tx, 0, gold(0, 5))?;
                    extract_journaled(host, tx, 0, C, 1, 3)
                })
                .map_err(|_| ())?;
                Err::<(), ()>(())
            });
            assert!(r.is_err());
            assert_eq!(on_belt(), before);
            assert_eq!(told(), (0, 0));
        });
    }

    #[test]
    fn a_save_while_a_transaction_holds_the_belt_writes_what_was_committed() {
        with_test_world(belt_world(), || {
            let mut host = FakeHost::new();
            let r = host.transaction(|host, tx| {
                extract_journaled(host, tx, 0, C, 1, 3)?;
                insert_journaled(host, tx, 0, gold(0, 5))?;
                assert_eq!(saved(), [iron(3)]);
                Ok::<_, TransactionError<Overanswered>>(())
            });
            assert_eq!(r, Ok(()));
            assert_eq!(saved(), [gold_n(5)]);

            let r = host.transaction(|host, tx| {
                extract_journaled(host, tx, 0, C, 0, 5)?;
                assert_eq!(saved(), [gold_n(5)]);
                Err::<(), _>(TransactionError::<Overanswered>::Unavailable)
            });
            assert!(r.is_err());
            assert_eq!(saved(), [gold_n(5)]);
        });
    }

    #[test]
    fn a_write_with_an_enclosing_transactions_context_is_refused_and_writes_nothing() {
        with_test_world(belt_world(), || {
            let mut host = FakeHost::new();
            let before = on_belt();
            let r = host.transaction(|host, outer| {
                let inner = host.transaction(|host, _| extract_journaled(host, outer, 0, C, 1, 3));
                assert!(inner.is_err());
                Ok::<_, ()>(())
            });
            assert_eq!(r, Ok(()));
            assert_eq!(on_belt(), before);
            assert_eq!(told(), (0, 0));
        });
    }

    #[test]
    fn one_journal_stands_for_the_whole_belt_while_a_transaction_holds_it() {
        with_test_world(belt_world(), || {
            let held = StoreJournal::of(0, Store::Belt, C);
            assert!(Arc::ptr_eq(&held, &StoreJournal::of(0, Store::Belt, C)));
            assert!(!Arc::ptr_eq(
                &held,
                &StoreJournal::of(0, Store::Belt, [9, 8, 0])
            ));
            assert!(!Arc::ptr_eq(&held, &StoreJournal::of(0, Store::Depot, C)));
        });
    }
}

#[cfg(test)]
mod depot_tests {
    use super::*;
    use crate::glue::world::with_test_world;
    use crate::platform::HostTransaction as _;
    use crate::platform::testing::FakeHost;
    use create_engine::depot::{Held, Incoming};
    use create_engine::world::{CreateWorld, StateTable};

    const DEPOT: [i32; 3] = [0, 8, 0];
    const IRON: &str = "minecraft:iron_ingot";

    type Tx<T> = Result<T, TransactionError<Overanswered>>;

    /// A depot holding iron from above, nothing told yet.
    fn world() -> CreateWorld {
        let mut w = CreateWorld::new(StateTable::new(
            10,
            [("create:depot", [("waterlogged", "false")].into_iter())].into_iter(),
        ));
        w.apply_block_change(0, DEPOT, 0, 10, false);
        w.depot_put(0, DEPOT, Some(Held::new(180, false)));
        w.dims[0].depot_changes.clear();
        w
    }

    fn arriving(angle: i32) -> Held {
        Held {
            position: 0.0,
            ..Held::new(angle, false)
        }
    }

    fn incoming(count: u8) -> Incoming {
        Incoming {
            item: IRON.into(),
            count,
            motion: arriving(37),
        }
    }

    /// The engine's held stack and the counts sliding in.
    fn depot() -> (Option<Held>, Vec<u8>) {
        with_world(|w| {
            (
                w.dims[0].depots[&DEPOT],
                w.depot_incoming(0, DEPOT).iter().map(|i| i.count).collect(),
            )
        })
        .unwrap()
    }

    fn saved() -> (Option<Held>, Vec<u8>) {
        with_world(|w| {
            let d = w.saved_depot(0, DEPOT).unwrap();
            (d.held, d.incoming.iter().map(|i| i.count).collect())
        })
        .unwrap()
    }

    fn told() -> usize {
        with_world(|w| std::mem::take(&mut w.dims[0].depot_changes).len()).unwrap()
    }

    #[test]
    fn an_aborted_hold_or_slide_in_is_put_back_and_told_to_no_one() {
        with_test_world(world(), || {
            let mut host = FakeHost::new();
            let before = depot();
            let r = host.transaction(|host, tx| -> Tx<()> {
                hold_journaled(host, tx, 0, DEPOT, None)?;
                hold_journaled(host, tx, 0, DEPOT, Some(arriving(90)))?;
                slide_in_journaled(host, tx, 0, DEPOT, incoming(3))?;
                assert_eq!(depot(), (Some(arriving(90)), vec![3]));
                Err(TransactionError::Unavailable)
            });
            assert!(r.is_err());
            assert_eq!(depot(), before, "the same held stack, motion and all");
            assert_eq!(told(), 0);
        });
    }

    #[test]
    fn a_committed_hold_slides_in_and_is_told_once() {
        with_test_world(world(), || {
            let mut host = FakeHost::new();
            let r = host.transaction(|host, tx| -> Tx<()> {
                hold_journaled(host, tx, 0, DEPOT, Some(arriving(90)))?;
                slide_in_journaled(host, tx, 0, DEPOT, incoming(3))?;
                slide_in_journaled(host, tx, 0, DEPOT, incoming(2))?;
                assert_eq!(told(), 0);
                Ok(())
            });
            assert!(r.is_ok());
            assert_eq!(depot(), (Some(arriving(90)), vec![3, 2]));
            assert_eq!(told(), 1);
            with_world(|w| assert!(w.dims[0].sliding.contains(&DEPOT)));
        });
    }

    #[test]
    fn an_aborted_nested_slide_in_keeps_the_outer_one() {
        with_test_world(world(), || {
            let mut host = FakeHost::new();
            let r = host.transaction(|host, tx| -> Tx<()> {
                slide_in_journaled(host, tx, 0, DEPOT, incoming(3))?;
                let inner = host.transaction(|host, tx| -> Tx<()> {
                    slide_in_journaled(host, tx, 0, DEPOT, incoming(4))?;
                    hold_journaled(host, tx, 0, DEPOT, None)?;
                    Err(TransactionError::Unavailable)
                });
                assert!(inner.is_err());
                Ok(())
            });
            assert!(r.is_ok());
            assert_eq!(depot(), (Some(Held::new(180, false)), vec![3]));
            assert_eq!(told(), 1);

            let r = host.transaction(|host, _| {
                host.transaction(|host, tx| slide_in_journaled(host, tx, 0, DEPOT, incoming(5)))
                    .map_err(|_| ())?;
                Err::<(), ()>(())
            });
            assert!(r.is_err());
            assert_eq!(depot(), (Some(Held::new(180, false)), vec![3]));
            assert_eq!(told(), 0);
        });
    }

    #[test]
    fn taken_then_put_back_in_one_root_tells_no_one() {
        with_test_world(world(), || {
            let mut host = FakeHost::new();
            let before = depot();
            let r = host.transaction(|host, tx| -> Tx<()> {
                hold_journaled(host, tx, 0, DEPOT, None)?;
                hold_journaled(host, tx, 0, DEPOT, before.0)
            });
            assert!(r.is_ok());
            assert_eq!(depot(), before);
            assert_eq!(told(), 0);
        });
    }

    #[test]
    fn a_save_inside_a_transaction_writes_what_was_committed() {
        with_test_world(world(), || {
            let mut host = FakeHost::new();
            let committed = saved();
            let r = host.transaction(|host, tx| -> Tx<()> {
                hold_journaled(host, tx, 0, DEPOT, Some(arriving(90)))?;
                slide_in_journaled(host, tx, 0, DEPOT, incoming(3))?;
                assert_eq!(saved(), committed);
                Ok(())
            });
            assert!(r.is_ok());
            assert_eq!(saved(), (Some(arriving(90)), vec![3]));
        });
    }

    #[test]
    fn a_depot_broken_inside_an_aborted_transaction_drops_only_what_slid_in_before() {
        with_test_world(world(), || {
            let mut host = FakeHost::new();
            let r =
                host.transaction(|host, tx| slide_in_journaled(host, tx, 0, DEPOT, incoming(2)));
            assert!(r.is_ok());
            let r = host.transaction(|host, tx| -> Tx<()> {
                slide_in_journaled(host, tx, 0, DEPOT, incoming(4))?;
                with_world(|w| w.apply_block_change(0, DEPOT, 10, 0, false));
                Err(TransactionError::Unavailable)
            });
            assert!(r.is_err());
            with_world(|w| {
                assert!(!w.dims[0].depots.contains_key(&DEPOT));
                assert_eq!(w.dims[0].depot_drops, [(DEPOT, IRON.to_owned(), 2)]);
            });
        });
    }

    /// `onlyAccepts(AllItems.SCHEDULE::isIn)`.
    #[test]
    fn a_station_takes_only_schedules() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};

        isolated_assembly(
            "glue::logistics::handlers::depot_tests::a_station_takes_only_schedules",
            || {
                let (mut s, _) = TestServer::with_create(&[], &["create:schedule", IRON]);
                with_test_world(world(), || {
                    let level = s.level().level;
                    let at = DepotItems(At {
                        level,
                        dim: 0,
                        pos: DEPOT,
                    });
                    for station in [false, true] {
                        if station {
                            let place = create_engine::network::Place { dim: 0, pos: DEPOT };
                            with_world(|w| w.railway.stations.insert(place, "Alpha".into()));
                        }
                        for (id, taken) in [("create:schedule", true), (IRON, !station)] {
                            let resource = ItemResource::of(&s.stack(id, 1));
                            assert_eq!(at.is_valid(&mut s, 0, &resource), taken, "{id}");
                        }
                    }
                });
            },
        );
    }

    #[test]
    fn a_part_taken_out_of_a_station_is_noticed() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};

        isolated_assembly(
            "glue::logistics::handlers::depot_tests::a_part_taken_out_of_a_station_is_noticed",
            || {
                let (mut s, _) =
                    TestServer::with_create(&[("create:track_station", 0)], &["create:schedule"]);
                with_test_world(world(), || {
                    s.whole_transactions = true;
                    s.container(DEPOT, "create:track_station", create_engine::depot::SLOTS);
                    let stack = s.stack("create:schedule", 5);
                    assert!(super::super::items::set_slot(
                        &mut s.level(),
                        DEPOT,
                        0,
                        Some(stack)
                    ));
                    let level = s.level().level;
                    let place = create_engine::network::Place { dim: 0, pos: DEPOT };
                    with_world(|w| w.railway.stations.insert(place, "Alpha".into()));
                    let at = DepotItems(At {
                        level,
                        dim: 0,
                        pos: DEPOT,
                    });
                    told();
                    let one = ItemResource::of(&s.stack("create:schedule", 1));
                    let host: &mut dyn ServerHost = &mut s;
                    let taken = host.transaction(|host, tx| at.extract_at(host, tx, 0, &one, 1));
                    assert_eq!(taken.ok(), Some(1));
                    assert_eq!(told(), 1);
                });
            },
        );
    }

    #[test]
    fn a_stationary_item_interface_offers_an_items_handler() {
        use crate::glue::trains::test_server::{
            PORTABLE_STORAGE_INTERFACE, TestServer, isolated_assembly,
        };
        use crate::platform::Direction;

        isolated_assembly(
            "glue::logistics::handlers::depot_tests::a_stationary_item_interface_offers_an_items_handler",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                let pos = [9, 64, 9];
                s.place(pos, PORTABLE_STORAGE_INTERFACE);
                with_test_world(world, || {
                    let (state, level) = {
                        let lv = s.level();
                        (lv.block_state(pos).unwrap(), lv.level)
                    };
                    crate::glue::world::note_level(level, 0);
                    let side = BlockSide {
                        level,
                        pos,
                        side: Some(Direction::Down),
                    };
                    assert!(provide(side, state).is_some());
                });
            },
        );
    }
}

#[cfg(test)]
mod vault_tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::HostTransaction as _;

    const A: [i32; 3] = [0, 64, 0];
    const B: [i32; 3] = [1, 64, 0];
    const VAULT: &str = "create:item_vault[axis=x,large=false]";
    const IRON: &str = "minecraft:iron_ingot";
    const COAL: &str = "minecraft:coal";

    /// Issue #1010: a change through `ITEMS` tells the comparators around the whole vault
    /// (`ItemVaultBlockEntity.updateComparators`); the game tells of no write to a mod's own
    /// block entity, so nothing else would.
    #[test]
    fn a_vault_tells_the_comparators_around_the_whole_vault_when_its_items_change() {
        isolated_assembly(
            "glue::logistics::handlers::vault_tests::a_vault_tells_the_comparators_around_the_whole_vault_when_its_items_change",
            || {
                let (mut s, world) = TestServer::with_create(&[(VAULT, 0)], &[IRON, COAL]);
                with_test_world(world, || {
                    let id = crate::glue::contraptions::num(s.state(VAULT));
                    s.whole_transactions = true;
                    let kind = crate::glue::kinetics::kind().unwrap();
                    for pos in [A, B] {
                        s.container(pos, VAULT, create_engine::vault::SLOTS);
                        s.set_entity_kind(pos, kind);
                        with_world(|w| w.apply_block_change(0, pos, 0, id, false));
                    }
                    with_world(|w| {
                        w.tick_vaults(0);
                        assert_eq!(w.dims[0].vaults.inventory(A).map(|p| p.len()), Some(2));
                        w.dims[0].analog_checks.clear();
                    });
                    let iron = s.stack(IRON, 1);
                    let resource = ItemResource::of(&iron);
                    let mut lv = s.level();
                    crate::glue::world::note_level(lv.level, 0);
                    let handler = super::super::items::items_at(&mut lv, B, None).unwrap();
                    let went = lv
                        .host
                        .transaction(|host, tx| handler.insert_at(host, tx, 0, &resource, 1));
                    assert_eq!(went, Ok(1));
                    let checks = with_world(|w| w.dims[0].analog_checks.clone()).unwrap();
                    assert!(!checks.is_empty(), "the comparators were told");
                    // The whole vault is read again, not only the block written to.
                    assert_eq!(
                        with_world(|w| w.analog_unit(0, checks[0])).unwrap(),
                        vec![A, B]
                    );
                    // Nothing moved: nothing is told.
                    with_world(|w| w.dims[0].analog_checks.clear());
                    let wrong = s.stack(COAL, 1);
                    let wrong = ItemResource::of(&wrong);
                    let mut lv = s.level();
                    crate::glue::world::note_level(lv.level, 0);
                    let handler = super::super::items::items_at(&mut lv, B, None).unwrap();
                    let went = lv
                        .host
                        .transaction(|host, tx| handler.insert_at(host, tx, 0, &wrong, 0));
                    assert_eq!(went, Ok(0));
                    assert!(with_world(|w| w.dims[0].analog_checks.is_empty()).unwrap());
                });
            },
        );
    }
}

#[cfg(test)]
mod arrival_tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::HostTransaction as _;

    const AT: [i32; 3] = [0, 64, 0];

    const DEPOT: &str = "create:depot";
    const CRAFTER: &str = "create:mechanical_crafter[facing=south,pointing=up]";
    const IRON: &str = "minecraft:iron_ingot";

    fn machine(block: &'static str, slots: usize, test: &'static str, run: fn(&mut TestServer)) {
        isolated_assembly(test, move || {
            let (mut s, world) = TestServer::with_create(&[(block, 0)], &[IRON]);
            with_test_world(world, || {
                let id = crate::glue::contraptions::num(s.state(block));
                s.whole_transactions = true;
                s.container(AT, block, slots);
                s.set_entity_kind(AT, crate::glue::kinetics::kind().unwrap());
                with_world(|w| w.apply_block_change(0, AT, 0, id, false));
                crate::glue::world::note_level(s.level().level, 0);
                run(&mut s);
            });
        });
    }

    /// An insert through `ITEMS` that is given up makes no sound; the same one kept makes one.
    fn through_the_handler(s: &mut TestServer, sound: (&str, f32, f32)) {
        let iron = ItemResource::of(&s.stack(IRON, 1));
        for keep in [false, true] {
            let mut lv = s.level();
            let handler = super::super::items::items_at(&mut lv, AT, None).unwrap();
            let went =
                lv.host
                    .transaction(|host, tx| match handler.insert_at(host, tx, 0, &iron, 1) {
                        Ok(1) if !keep => Err(TransactionError::Unavailable),
                        went => went,
                    });
            assert_eq!(went.is_ok(), keep, "{went:?}");
            assert_eq!(s.sounds.len(), usize::from(keep), "{:?}", s.sounds);
        }
        assert_eq!(s.sounds, [sound.0]);
        assert_eq!(s.sounds_volume, [(sound.1, sound.2)]);
        assert_eq!(s.sounds_at, [[0.5, 64.5, 0.5]]);
    }

    #[test]
    fn a_depot_is_heard_taking_an_item_from_its_handler_once_it_is_kept() {
        machine(
            DEPOT,
            create_engine::depot::SLOTS,
            "glue::logistics::handlers::arrival_tests::a_depot_is_heard_taking_an_item_from_its_handler_once_it_is_kept",
            |s| through_the_handler(s, create_engine::depot::PLOP),
        );
    }

    #[test]
    fn a_crafter_is_heard_taking_an_item_from_its_handler_once_it_is_kept() {
        machine(
            CRAFTER,
            1,
            "glue::logistics::handlers::arrival_tests::a_crafter_is_heard_taking_an_item_from_its_handler_once_it_is_kept",
            |s| through_the_handler(s, create_engine::crafter::INSERT),
        );
    }

    #[test]
    fn a_crafter_is_heard_taking_an_item_by_hand() {
        machine(
            CRAFTER,
            1,
            "glue::logistics::handlers::arrival_tests::a_crafter_is_heard_taking_an_item_by_hand",
            |s| {
                for (simulate, heard) in [(true, 0), (false, 1), (false, 1)] {
                    let iron = s.stack(IRON, 1);
                    let mut lv = s.level();
                    let _ = crate::glue::processing::crafter_handler_insert(
                        &mut lv, AT, iron, simulate,
                    );
                    assert_eq!(s.sounds.len(), heard);
                }
            },
        );
    }

    /// `DepotBehaviour.insert`: an arm lets go from above.
    #[test]
    fn a_depot_is_heard_as_an_arm_puts_an_item_on_it() {
        machine(
            DEPOT,
            create_engine::depot::SLOTS,
            "glue::logistics::handlers::arrival_tests::a_depot_is_heard_as_an_arm_puts_an_item_on_it",
            |s| {
                let above = create_engine::depot::Held::new(0, false);
                for (simulate, heard) in [(true, 0), (false, 1), (false, 1)] {
                    let mut lv = s.level();
                    super::super::arms::depot_insert(&mut lv, AT, IRON, 1, above, simulate);
                    assert_eq!(s.sounds.len(), heard);
                }
                assert_eq!(s.sounds, ["minecraft:entity.item_frame.add_item"]);
            },
        );
    }
}

/// Issue #1571: what a hopper beside each of these feeds and takes from.
#[cfg(test)]
pub(in crate::glue) mod hopper_tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::{Direction, HostTransaction as _};
    use create_engine::belt::{Inventory, Item};
    use create_engine::kinetics::Dir;

    pub(in crate::glue) const AT: [i32; 3] = [0, 64, 0];
    const BELOW: [i32; 3] = [0, 63, 0];
    const DRAIN: &str = "create:item_drain";
    const TUNNEL: &str = "create:andesite_tunnel[axis=x,shape=straight]";
    const START: &str = "create:belt[casing=false,facing=east,part=start,slope=horizontal]";
    const IRON: &str = "minecraft:iron_ingot";
    const HONEY: &str = "minecraft:honey_bottle";
    pub(in crate::glue) const SIDES: [Option<Direction>; 7] = [
        None,
        Some(Direction::Down),
        Some(Direction::Up),
        Some(Direction::North),
        Some(Direction::South),
        Some(Direction::West),
        Some(Direction::East),
    ];

    pub(in crate::glue) fn blocks(
        at: &'static [([i32; 3], &str)],
        test: &str,
        run: fn(&mut TestServer),
    ) {
        isolated_assembly(test, move || {
            let states: Vec<_> = at.iter().map(|(_, b)| (*b, 0)).collect();
            let (mut s, world) = TestServer::with_create(&states, &[IRON, HONEY]);
            with_test_world(world, || {
                s.whole_transactions = true;
                for (pos, block) in at {
                    let id = crate::glue::contraptions::num(s.state(block));
                    s.container(*pos, block, 0);
                    s.set_entity_kind(*pos, crate::glue::kinetics::kind().unwrap());
                    with_world(|w| w.block_loaded(0, *pos, id));
                }
                crate::glue::world::note_level(s.level().level, 0);
                run(&mut s);
            });
        });
    }

    /// Puts `stack` in (`give`) or takes it out, by `side`; `keep` what the transaction did.
    pub(in crate::glue) fn moved(
        s: &mut TestServer,
        side: Option<Direction>,
        stack: &ItemStack,
        give: bool,
        keep: bool,
    ) -> Option<u32> {
        let what = ItemResource::of(stack);
        let mut lv = s.level();
        let to = items::items_at(&mut lv, AT, side)?;
        let mut n = None;
        let _ = lv.host.transaction(|host, tx| {
            let done = if give {
                to.insert_at(host, tx, 0, &what, stack.count())
            } else {
                to.extract_at(host, tx, 0, &what, stack.count())
            };
            n = done.ok();
            if keep { Ok(()) } else { Err(()) }
        });
        n
    }

    fn held() -> Option<(String, u8, Dir)> {
        with_world(|w| w.dims[0].drains[&AT].held.clone())
            .unwrap()
            .map(|h| (h.item, h.count, h.from))
    }

    #[test]
    fn a_drain_takes_a_stack_by_its_sides_and_gives_it_back() {
        let at = &[(AT, DRAIN)];
        blocks(
            at,
            "glue::logistics::handlers::hopper_tests::a_drain_takes_a_stack_by_its_sides_and_gives_it_back",
            |s| {
                let iron = s.stack(IRON, 5);
                let honey = s.stack(HONEY, 3);
                crate::glue::processing::recipes::install_emptying(&[(
                    HONEY,
                    create_engine::tank::Fluid::Honey,
                )]);
                for side in SIDES {
                    let across = match side {
                        Some(Direction::North) => Dir::South,
                        Some(Direction::South) => Dir::North,
                        Some(Direction::West) => Dir::East,
                        Some(Direction::East) => Dir::West,
                        _ => {
                            assert_eq!(moved(s, side, &iron, true, true), None, "{side:?}");
                            continue;
                        }
                    };
                    assert_eq!(moved(s, side, &iron, true, false), Some(5));
                    assert_eq!(held(), None, "given up");
                    assert_eq!(moved(s, side, &iron, true, true), Some(5));
                    assert_eq!(held(), Some((IRON.to_owned(), 5, across)));
                    assert_eq!(moved(s, side, &iron, true, true), Some(0), "it holds one");
                    assert_eq!(moved(s, side, &honey, false, true), Some(0));
                    assert_eq!(moved(s, side, &s.stack(IRON, 2), false, false), Some(2));
                    assert_eq!(moved(s, side, &s.stack(IRON, 2), false, true), Some(2));
                    assert_eq!(held(), Some((IRON.to_owned(), 3, across)));
                    assert_eq!(moved(s, side, &iron, false, true), Some(3));
                    assert_eq!(held(), None);
                    assert_eq!(moved(s, side, &honey, true, true), Some(1), "one to empty");
                    assert_eq!(moved(s, side, &honey, false, true), Some(1));
                }
            },
        );
    }

    #[test]
    fn an_andesite_tunnel_gives_and_takes_for_the_belt_below() {
        let at = &[(AT, TUNNEL), (BELOW, START)];
        blocks(
            at,
            "glue::logistics::handlers::hopper_tests::an_andesite_tunnel_gives_and_takes_for_the_belt_below",
            |s| {
                let iron = s.stack(IRON, 5);
                assert_eq!(moved(s, None, &iron, true, true), None, "no belt yet");
                with_world(|w| {
                    let mut item = Item::new(IRON, 5, 0, false);
                    item.position = 0.5;
                    let belt = create_engine::world::Belt {
                        chain: vec![BELOW, [1, 63, 0]],
                        segment: create_engine::belt::Segment {
                            facing: Dir::East,
                            slope: create_engine::belt::Slope::Horizontal,
                            part: create_engine::belt::Part::Start,
                        },
                        items: Inventory::fresh(vec![item]),
                        passengers: Default::default(),
                    };
                    w.dims[0].belt_of.insert(BELOW, BELOW);
                    w.dims[0].belts.insert(BELOW, belt);
                });
                for side in SIDES {
                    assert_eq!(moved(s, side, &iron, false, false), Some(5), "{side:?}");
                }
                assert_eq!(moved(s, None, &iron, false, true), Some(5));
                assert_eq!(moved(s, None, &iron, false, true), Some(0));
            },
        );
    }
}
