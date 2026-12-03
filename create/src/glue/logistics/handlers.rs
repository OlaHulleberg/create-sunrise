//! What Create's depots, item vaults and chutes give and take through `ITEMS`, for hoppers,
//! pipes and other mods (their `IItemHandler`s), ahead of the game's plain slots: their stacks
//! live in their block entities' slots, so the game's journal covers every write. The engine
//! learns of a change at its commit (`contents_changed`), but for a depot's held stack: the
//! game tells of no write to a mod's own block entity, so its handler sets it as it moves.

use super::super::states;
use super::super::world::{level_index, with_world};
use crate::glue::items::filters;
use crate::platform::{
    BlockEntityItemError, BlockEntityRef, BlockSide, ItemResource, ItemStack, LevelRef,
    Overanswered, ResourceHandler, RootCommitJournal, ServerHost, SnapshotJournal,
    TransactionContext, TransactionError,
};
use create_engine::Block;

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

fn provide(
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
        Block::Depot | Block::WeightedEjector => Some(Box::new(DepotItems(at))),
        Block::Belt => {
            // `BeltBlockEntity.registerCapabilities`: none where the belt cannot transport
            // (`canTransportObjects`: not sideways or vertical).
            let transports = with_world(|w| {
                let Some(c) = w.dims[dim].belt_of.get(&side.pos).copied() else {
                    return false;
                };
                w.dims[dim]
                    .belts
                    .get(&c)
                    .is_some_and(|b| b.segment.transports())
            })
            .unwrap_or(false);
            transports.then(|| Box::new(BeltItems(at)) as Box<dyn ResourceHandler<ItemResource>>)
        }
        Block::ItemVault => {
            let parts = with_world(|w| w.dims[dim].vaults.inventory(side.pos)).flatten()?;
            Some(Box::new(VaultItems { at, parts }))
        }
        Block::Chute | Block::SmartChute => Some(Box::new(ChuteItems(at))),
        Block::BrassTunnel => Some(Box::new(TunnelItems(at))),
        Block::Packager | Block::Repackager | Block::PackageFrogport => {
            crate::glue::packages::packager_items(side, dim)
        }
        b if create_engine::dye::is_postbox(b) => crate::glue::packages::packager_items(side, dim),
        _ => None,
    }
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
}

fn read(
    host: &dyn crate::platform::Host,
    e: Option<BlockEntityRef>,
    slot: usize,
) -> Option<ItemStack> {
    e?.item_slot(host, slot as u32).ok().flatten()
}

fn limit(host: &dyn crate::platform::Host, resource: &ItemResource) -> u32 {
    host.max_stack_size(resource.item())
        .unwrap_or(64)
        .clamp(1, 64)
}

/// `getStackInSlot(slot).getOrDefault(MAX_STACK_SIZE, 64)`.
fn held_limit(host: &dyn crate::platform::Host, e: Option<BlockEntityRef>, slot: usize) -> u32 {
    read(host, e, slot).map_or(64, |s| host.max_stack_size(s.item()).unwrap_or(64))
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
/// are kept in the engine: a transaction that later aborts cannot take them back (as with a
/// belt's handler; `items::insert_room` answers ejectors from the engine).
struct DepotItems(At);

impl DepotItems {
    /// `insertItem` on an ejector (`DepotBehaviour.insert` with merging): onto an empty one
    /// into the held slot, journaled, arriving from above (`handler_motion`); onto a held stack
    /// into `incoming` at once.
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
        let left = super::depot::merge_insert(&mut lv, pos, &key, count, motion, !held);
        let n = u32::from(count - left);
        if held {
            return Ok(n);
        }
        let n = put(host, tx, e, 0, resource, n, n)?;
        if n > 0 {
            with_world(|w| w.depot_put(self.0.dim, pos, Some(motion)));
        }
        Ok(n)
    }

    /// `DepotBehaviour.insert` onto an empty depot: the stack put into its held slot is its held
    /// stack, arriving from above (`handler_motion`).
    fn arrived(&self, host: &mut dyn ServerHost, e: BlockEntityRef) {
        let Some(dimension) = self.0.level.dimension().id(&*host).map(str::to_owned) else {
            return;
        };
        let Some(lv) = super::super::server::ServerLevel::new(host, &dimension) else {
            return;
        };
        let Some(stack) = read(&*lv.host, Some(e), 0) else {
            return;
        };
        let key = super::items::key_of(&*lv.host, &stack);
        let motion = super::depot::handler_motion(&lv, self.0.pos, &key);
        with_world(|w| w.depot_put(self.0.dim, self.0.pos, Some(motion)));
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
    fn is_valid(&self, _host: &mut dyn ServerHost, index: usize, _: &ItemResource) -> bool {
        index == 0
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
        let slots: Vec<Option<ItemStack>> = (0..create_engine::depot::SLOTS)
            .map(|i| read(&*host, Some(e), i))
            .collect();
        if with_world(|w| w.dims[self.0.dim].ejectors.contains_key(&self.0.pos)) == Some(true) {
            return self.merge(host, tx, e, resource, amount);
        }
        if slots.iter().any(Option::is_some) {
            return Ok(0);
        }
        let max = limit(&*host, resource);
        let n = put(host, tx, e, 0, resource, amount, max)?;
        if n > 0 {
            self.arrived(host, e);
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
        if n > 0 && index == 0 && read(&*host, e, 0).is_none() {
            with_world(|w| w.depot_put(self.0.dim, self.0.pos, None));
        }
        Ok(n)
    }
}

/// `ItemHandlerBeltSegment` (registered by `BeltBlockEntity.registerCapabilities`): the belt
/// segment's own slot. In: onto the segment while `canInsertAt` allows, limited to one stack,
/// from the next tick (`addItem`); out: `getStackAtOffset`, split in place, one it empties only
/// marked `toRemove`. The stack lives in the engine, so an insert the host's transaction later
/// aborts cannot be taken back (no caller of this mod does: `insert_room` answers belts from
/// the engine, and the game's own moves commit).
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
                .map_or(64, |r| host.max_stack_size(r.item()).unwrap_or(64)),
        }
    }
    fn insert_at(
        &self,
        host: &mut dyn ServerHost,
        _tx: &TransactionContext,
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
        Ok(
            match super::belt::put_on_from_above(&mut lv, self.0.pos, &id, count, progress, false) {
                Some(left) => u32::from(count - left),
                None => 0,
            },
        )
    }
    fn extract_at(
        &self,
        host: &mut dyn ServerHost,
        _tx: &TransactionContext,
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
        Ok(with_world(|w| {
            w.extract_belt_item(dim, c, segment, amount.min(u32::from(u8::MAX)) as u8, false)
        })
        .flatten()
        .map_or(0, |(_, n)| u32::from(n)))
    }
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
        put(host, tx, e, slot, resource, amount, room)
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
        take(host, tx, e, slot, resource, amount)
    }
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
        if read(&*host, Some(e), 0).is_some() {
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
        BeltItems(At {
            pos: [self.0.pos[0], self.0.pos[1] - 1, self.0.pos[2]],
            ..self.0
        })
    }

    fn target(&self, host: &mut dyn ServerHost) -> Option<create_engine::tunnel::HandlerTarget> {
        let dimension = self.0.level.dimension().id(&*host).map(str::to_owned)?;
        let lv = super::super::server::ServerLevel::new(host, &dimension)?;
        let pos = self.0.pos;
        let target = super::tunnel::handler_target(&lv, pos)?;
        if target == create_engine::tunnel::HandlerTarget::Distribute
            && read(&*lv.host, lv.host.block_entity(lv.level, pos), 0).is_some()
        {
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
