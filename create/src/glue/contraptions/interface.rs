//! A fixed portable interface's capability (`PortableItemInterfaceBlockEntity`,
//! `PortableFluidInterfaceBlockEntity`): the shared storage of the contraption it is connected
//! to, as the hoppers, chutes, funnels and pipes round it reach it.

use super::actors::{self, CarriedTank, Mounted, Stored};
use super::carried::{self, Source};
use super::mounted_items;
use crate::glue::fluids::handler::{fluid_of, stack_of};
use crate::glue::logistics::items::slot_limit;
use crate::glue::trains::trades::{self, Good};
use crate::glue::world::with_world;
use crate::platform::{
    FluidResource, Host, ItemResource, ItemStack, LevelRef, Overanswered, ResourceHandler,
    RootCommitJournal, ServerHost, SnapshotJournal as _, TransactionContext, TransactionError,
};
use create_engine::Block;
use create_engine::tank::Fluid;
use create_engine::toolbox;
use std::collections::HashSet;

/// Where a fixed interface is.
#[derive(Clone, Copy, Debug)]
pub(crate) struct At {
    pub level: LevelRef,
    pub dim: usize,
    pub pos: [i32; 3],
}

impl At {
    /// What the interface (one of kind `kind`) hands on now (`canTransfer`).
    pub(crate) fn connected(self, host: &dyn Host, kind: Block) -> Option<Shared> {
        let id = crate::glue::states::id(self.level.block_state(host, self.pos)?)?;
        let key = with_world(|w| {
            if w.table.get(id)?.0 != kind {
                return None;
            }
            w.dims[self.dim].psis.get(&self.pos)?.can_transfer()
        })
        .flatten()?;
        let source = Source::of(self.dim, key)?;
        let storage_kind = if kind == Block::PortableFluidInterface {
            crate::glue::states::state(id)
                .map(|s| super::mounted_fluids::interface_kind_state(host, s))
                .unwrap_or(create_engine::mounted_fluids::DEFAULT_KIND)
        } else {
            create_engine::mounted_fluids::DEFAULT_KIND
        };
        Some(Shared {
            dim: self.dim,
            pos: self.pos,
            key,
            source,
            kind: storage_kind,
        })
    }
}

/// The item handler of the fixed interface at `pos`.
pub(crate) fn items(
    level: LevelRef,
    dim: usize,
    pos: [i32; 3],
) -> Box<dyn ResourceHandler<ItemResource>> {
    Box::new(InterfaceItems(At { level, dim, pos }))
}

/// The fluid handler of the fixed interface at `pos`.
pub(crate) fn fluids(
    level: LevelRef,
    dim: usize,
    pos: [i32; 3],
) -> Box<dyn ResourceHandler<FluidResource>> {
    Box::new(InterfaceFluids(At { level, dim, pos }))
}

/// The slots of a carried storage block the contraption's shared inventory has
/// (`MountedStorageManager.getAllItems`): none of an internal one, a toolbox's own 32.
fn reached(stored: &Stored) -> usize {
    if !stored.exposed() {
        0
    } else if actors::takes_any(stored) {
        stored.len()
    } else {
        stored.len().min(toolbox::STORED)
    }
}

/// The blocks whose storage an interface reaches ([`actors::interface_reach`]).
type Reach = Option<HashSet<[i32; 3]>>;

fn within(reach: &Reach, block: [i32; 3]) -> bool {
    reach.as_ref().is_none_or(|r| r.contains(&block))
}

/// Slot `index` of the shared inventory: its storage block and the slot in it.
fn locate(storage: &Mounted, reach: &Reach, mut index: usize) -> Option<(usize, usize)> {
    for (b, (o, stored)) in storage.iter().enumerate() {
        if !within(reach, *o) {
            continue;
        }
        let n = reached(stored);
        if index < n {
            return Some((b, index));
        }
        index -= n;
    }
    None
}

/// A slot of the shared inventory.
struct Slot {
    held: Option<ItemStack>,
    /// Whether it takes items (a carried toolbox's don't).
    takes: bool,
    /// A creative crate's (`CreativeCrateMountedStorage`): no move changes it.
    endless: bool,
}

fn slot(storage: &Mounted, reach: &Reach, index: usize) -> Option<Slot> {
    let (b, s) = locate(storage, reach, index)?;
    let stored = &storage[b].1;
    Some(Slot {
        held: stored[s].clone(),
        takes: actors::takes_any(stored),
        endless: stored.endless(),
    })
}

/// The storage of contraption `key`, as the interface at `pos` shares it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Shared {
    dim: usize,
    pos: [i32; 3],
    key: [i32; 3],
    source: Source,
    /// The storage kind this interface reaches.
    kind: u32,
}

type Moved = Result<u32, TransactionError<Overanswered>>;

impl Shared {
    /// `onContentTransferred` at the outermost commit of `tx`: the contraption got `n` of `good`
    /// or, as `sign` says, gave it. No good where that changes nothing.
    fn transferred(
        self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        n: u32,
        sign: i64,
        good: Option<Good>,
    ) -> Moved {
        if n > 0 {
            RootCommitJournal::new(move |_: &mut dyn ServerHost| {
                actors::psi_transferred(self.dim, self.pos);
                crate::glue::trains::cargo_moved(self.key);
                if let Some(good) = good.clone() {
                    trades::through(self.dim, self.key, self.pos, good, sign * i64::from(n));
                }
            })
            .update_snapshots(host, tx)?;
        }
        Ok(n)
    }

    /// `resource`, if the contraption is a carriage, which the log tells of what it traded.
    fn good(self, host: &dyn Host, resource: &ItemResource) -> Option<Good> {
        matches!(self.source, Source::Carriage { .. }).then(|| Good::item(host, resource))?
    }

    /// The same of fluid in tank `index`.
    fn fluid(self, host: &mut dyn ServerHost, index: usize, fluid: Fluid) -> Option<Good> {
        matches!(self.source, Source::Carriage { .. }).then_some(())?;
        let endless = carried::tanks(host, self.source)
            .get(index)?
            .mounted()
            .endless;
        (!endless).then_some(Good::Fluid(fluid))
    }

    fn reach(self) -> Reach {
        actors::interface_reach(self.dim, self.pos)
    }

    /// The handlers addons keep for its storage blocks.
    fn addons(self, host: &mut dyn ServerHost) -> Vec<mounted_items::Carried> {
        match self.reach() {
            Some(blocks) => actors::on_hand(blocks, || mounted_items::of(host, self.source)),
            None => mounted_items::of(host, self.source),
        }
    }

    /// The slots of the storage blocks whose items the contraption carries itself.
    fn own_slots(self, host: &mut dyn ServerHost) -> usize {
        let reach = self.reach();
        carried::with_items(host, self.source, |s| {
            let mine = s.iter().filter(|(o, _)| within(&reach, *o));
            mine.map(|(_, b)| reached(b)).sum()
        })
        .unwrap_or(0)
    }

    fn slots(self, host: &mut dyn ServerHost) -> usize {
        let shared = self.addons(host);
        self.own_slots(host) + shared.iter().map(|h| h.size(host)).sum::<usize>()
    }

    /// The handler an addon keeps that slot `index` is of, which come after the contraption's
    /// own storage blocks, and the slot in it.
    fn shared(
        self,
        host: &mut dyn ServerHost,
        index: usize,
    ) -> Option<(mounted_items::Carried, usize)> {
        let mut index = index.checked_sub(self.own_slots(host))?;
        for handler in self.addons(host) {
            let size = handler.size(host);
            if index < size {
                return Some((handler, index));
            }
            index -= size;
        }
        None
    }

    fn slot(self, host: &mut dyn ServerHost, index: usize) -> Option<Slot> {
        let reach = self.reach();
        carried::with_items(host, self.source, |s| slot(s, &reach, index)).flatten()
    }

    /// `ItemStackHandler.insertItem`: how much of `amount` of `resource` went into slot `index`.
    pub(crate) fn insert(
        self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Moved {
        let Some(Slot {
            held,
            takes: true,
            endless,
        }) = self.slot(host, index)
        else {
            if let Some((handler, index)) = self.shared(host, index) {
                let n = handler.insert_at(host, tx, index, resource, amount)?;
                let good = self.good(&*host, resource);
                return self.transferred(host, tx, n, 1, good);
            }
            return Ok(0);
        };
        if endless {
            return self.transferred(host, tx, amount, 1, None);
        }
        if held
            .as_ref()
            .is_some_and(|h| !h.is_stackable_with(resource.as_stack()))
        {
            return Ok(0);
        }
        let have = held.as_ref().map_or(0, ItemStack::count);
        let n = amount.min(slot_limit(&*host, resource.as_stack()).saturating_sub(have));
        let Some(stack) = resource.to_stack(have + n).filter(|_| n > 0) else {
            return Ok(0);
        };
        let reach = self.reach();
        let wrote = carried::change_items(host, tx, self.source, |storage| {
            let (b, s) = locate(storage, &reach, index)?;
            storage[b].1[s] = Some(stack);
            Some(n)
        })?;
        let good = self.good(&*host, resource);
        self.transferred(host, tx, wrote.flatten().unwrap_or(0), 1, good)
    }

    /// `ItemStackHandler.extractItem`: how much of `amount` of `resource` came out of slot
    /// `index`.
    pub(crate) fn extract(
        self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Moved {
        let Some(Slot {
            held: Some(held),
            endless,
            ..
        }) = self.slot(host, index)
        else {
            if let Some((handler, index)) = self.shared(host, index) {
                let n = handler.extract_at(host, tx, index, resource, amount)?;
                let good = self.good(&*host, resource);
                return self.transferred(host, tx, n, -1, good);
            }
            return Ok(0);
        };
        let n = amount.min(held.count());
        if n == 0 || !resource.matches(&held) {
            return Ok(0);
        }
        if endless {
            return self.transferred(host, tx, n, -1, None);
        }
        let max = slot_limit(&*host, &held);
        let reach = self.reach();
        let wrote = carried::change_items(host, tx, self.source, |storage| {
            let (b, s) = locate(storage, &reach, index)?;
            let stored = &mut storage[b].1;
            stored[s] = held.shrink(n);
            if !actors::takes_any(stored) {
                // `ToolboxInventory.settle`.
                let first = s - s % toolbox::STACKS_PER_COMPARTMENT;
                let compartment = &mut stored[first..first + toolbox::STACKS_PER_COMPARTMENT];
                crate::glue::processing::toolbelt::pack(compartment, max);
            }
            Some(n)
        })?;
        let good = self.good(&*host, resource);
        self.transferred(host, tx, wrote.flatten().unwrap_or(0), -1, good)
    }

    /// The carried tank indices this interface reaches, in carried order.
    fn reached_indices(&self, tanks: &[CarriedTank]) -> Vec<usize> {
        let kind = |i: &usize| tanks[*i].reached(self.kind);
        match self.reach() {
            None => (0..tanks.len()).filter(kind).collect(),
            reach => {
                let mine = actors::tanks_within(self.dim, self.key, reach.as_ref());
                mine.into_iter()
                    .filter(|i| *i < tanks.len() && kind(i))
                    .collect()
            }
        }
    }

    /// `FluidTank.fill`: how much of `amount` of `fluid` went into tank `index` (the carried
    /// index, not the interface's visible one).
    pub(crate) fn fill(
        self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        fluid: Fluid,
        amount: u32,
    ) -> Moved {
        let filled = carried::change_tank(host, tx, self.source, index, |host, t| {
            if !t.reached(self.kind) {
                return 0;
            }
            if !t.mounted().takes(fluid) {
                return 0;
            }
            if !super::mounted_fluids::accepts_tank(host, t, fluid) {
                return 0;
            }
            t.fill(fluid, amount, true)
        })?;
        let good = self.fluid(host, index, fluid);
        self.transferred(host, tx, filled.unwrap_or(0), 1, good)
    }

    /// `FluidTank.drain`: how much of `amount` of `fluid` came out of tank `index`.
    pub(crate) fn drain(
        self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        fluid: Fluid,
        amount: u32,
    ) -> Moved {
        let drained = carried::change_tank(host, tx, self.source, index, |_, t| {
            if !t.reached(self.kind) {
                return 0;
            }
            t.drain(fluid, amount)
        })?;
        let good = self.fluid(host, index, fluid);
        self.transferred(host, tx, drained.unwrap_or(0), -1, good)
    }
}

struct InterfaceItems(At);

impl InterfaceItems {
    fn shared(&self, host: &dyn Host) -> Option<Shared> {
        self.0.connected(host, Block::PortableStorageInterface)
    }

    fn slot(&self, host: &mut dyn ServerHost, index: usize) -> Option<Slot> {
        self.shared(&*host)?.slot(host, index)
    }

    /// The addon's handler slot `index` is of, and the slot in it.
    fn addon(
        &self,
        host: &mut dyn ServerHost,
        index: usize,
    ) -> Option<(mounted_items::Carried, usize)> {
        self.shared(&*host)?.shared(host, index)
    }
}

impl ResourceHandler<ItemResource> for InterfaceItems {
    fn size(&self, host: &mut dyn ServerHost) -> usize {
        self.shared(&*host).map_or(0, |s| s.slots(host))
    }
    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemResource> {
        if let Some(Slot { held, .. }) = self.slot(host, index) {
            return held.as_ref().map(ItemResource::of);
        }
        let (handler, index) = self.addon(host, index)?;
        handler.resource(host, index)
    }
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        if let Some(Slot { held, .. }) = self.slot(host, index) {
            return held.map_or(0, |s| s.count());
        }
        self.addon(host, index)
            .map_or(0, |(handler, index)| handler.amount(host, index))
    }
    fn capacity(
        &self,
        host: &mut dyn ServerHost,
        index: usize,
        resource: Option<&ItemResource>,
    ) -> u32 {
        let Some(Slot { held, .. }) = self.slot(host, index) else {
            return self.addon(host, index).map_or(0, |(handler, index)| {
                handler.capacity(host, index, resource)
            });
        };
        resource
            .map(ItemResource::as_stack)
            .or(held.as_ref())
            .map_or(64, |s| slot_limit(&*host, s))
    }
    fn is_valid(&self, host: &mut dyn ServerHost, index: usize, resource: &ItemResource) -> bool {
        if let Some(Slot { takes, .. }) = self.slot(host, index) {
            return takes;
        }
        self.addon(host, index)
            .is_some_and(|(handler, index)| handler.is_valid(host, index, resource))
    }
    fn insert_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Moved {
        if !host.transaction_matches(Some(tx)) {
            return Err(TransactionError::InvalidContext);
        }
        self.shared(&*host)
            .map_or(Ok(0), |s| s.insert(host, tx, index, resource, amount))
    }
    fn extract_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Moved {
        if !host.transaction_matches(Some(tx)) {
            return Err(TransactionError::InvalidContext);
        }
        self.shared(&*host)
            .map_or(Ok(0), |s| s.extract(host, tx, index, resource, amount))
    }
}

struct InterfaceFluids(At);

impl InterfaceFluids {
    fn shared(&self, host: &dyn Host) -> Option<Shared> {
        self.0.connected(host, Block::PortableFluidInterface)
    }

    /// The shared storage, its carried tanks, and the carried index of the interface's tank
    /// `index` (an interface hides the tanks it does not reach).
    fn locate(
        &self,
        host: &mut dyn ServerHost,
        index: usize,
    ) -> Option<(Shared, Vec<CarriedTank>, usize)> {
        let shared = self.shared(&*host)?;
        let tanks = carried::tanks(host, shared.source);
        let actual = *shared.reached_indices(&tanks).get(index)?;
        Some((shared, tanks, actual))
    }

    fn visible_len(&self, host: &mut dyn ServerHost) -> Option<usize> {
        let shared = self.shared(&*host)?;
        let tanks = carried::tanks(host, shared.source);
        Some(shared.reached_indices(&tanks).len())
    }

    fn tank(&self, host: &mut dyn ServerHost, index: usize) -> Option<CarriedTank> {
        let (_, tanks, actual) = self.locate(host, index)?;
        tanks.get(actual).cloned()
    }
}

impl ResourceHandler<FluidResource> for InterfaceFluids {
    /// One tank of no capacity while it is connected to nothing (`createEmptyHandler`); a
    /// connected interface reports only the tanks it reaches.
    fn size(&self, host: &mut dyn ServerHost) -> usize {
        self.visible_len(host).unwrap_or(1)
    }
    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<FluidResource> {
        let t = self.tank(host, index)?.mounted().tank;
        Some(FluidResource::of(&stack_of(&*host, t.fluid?, t.amount)?))
    }
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        self.tank(host, index)
            .map(|t| t.mounted().tank)
            .filter(|t| t.fluid.is_some())
            .map_or(0, |t| t.amount)
    }
    fn capacity(&self, host: &mut dyn ServerHost, index: usize, _: Option<&FluidResource>) -> u32 {
        self.tank(host, index).map_or(0, |t| t.mounted().capacity)
    }
    fn is_valid(&self, host: &mut dyn ServerHost, index: usize, resource: &FluidResource) -> bool {
        if fluid_of(&*host, resource).is_none() {
            return false;
        }
        // A disconnected fluid interface answers through one tank of capacity zero (Create's
        // empty handler), which accepts any fluid it can name.
        let Some(shared) = self.shared(&*host) else {
            return index == 0;
        };
        let tanks = carried::tanks(host, shared.source);
        let Some(actual) = shared.reached_indices(&tanks).get(index).copied() else {
            return false;
        };
        let Some(fluid) = fluid_of(&*host, resource) else {
            return false;
        };
        tanks
            .get(actual)
            .is_some_and(|t| super::mounted_fluids::accepts_tank(&*host, t, fluid))
    }
    fn insert_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &FluidResource,
        amount: u32,
    ) -> Moved {
        if !host.transaction_matches(Some(tx)) {
            return Err(TransactionError::InvalidContext);
        }
        let Some((shared, _, actual)) = self.locate(host, index) else {
            return Ok(0);
        };
        match fluid_of(&*host, resource) {
            Some(fluid) if amount > 0 => shared.fill(host, tx, actual, fluid, amount),
            _ => Ok(0),
        }
    }
    fn extract_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &FluidResource,
        amount: u32,
    ) -> Moved {
        if !host.transaction_matches(Some(tx)) {
            return Err(TransactionError::InvalidContext);
        }
        let Some((shared, _, actual)) = self.locate(host, index) else {
            return Ok(0);
        };
        match fluid_of(&*host, resource) {
            Some(fluid) if amount > 0 => shared.drain(host, tx, actual, fluid, amount),
            _ => Ok(0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{
        PORTABLE_FLUID_INTERFACE, PORTABLE_STORAGE_INTERFACE, TestServer, isolated_assembly,
    };
    use crate::glue::world::with_test_world;
    use crate::platform::HostTransaction as _;
    use create_engine::psi::Stationary;
    use create_engine::tank::{Multi, Tank};

    const ITEMS: [i32; 3] = [9, 64, 9];
    const OTHER: [i32; 3] = [9, 64, 5];

    /// An interface connected to contraption `key` some ticks ago: a transfer changes its timer.
    fn connect(at: [i32; 3], key: [i32; 3]) -> Stationary {
        let mut s = Stationary::default();
        s.start_transferring_to(key, 1.0);
        s.timer = create_engine::psi::ANIMATION + 1;
        assert!(s.is_connected());
        with_world(|w| w.dims[0].psis.insert(at, s));
        s
    }

    fn interface_now(at: [i32; 3]) -> Stationary {
        with_world(|w| w.dims[0].psis[&at]).unwrap()
    }

    #[test]
    fn an_abort_undoes_every_item_write_through_any_interface() {
        isolated_assembly(
            "glue::contraptions::interface::tests::an_abort_undoes_every_item_write_through_any_interface",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                s.place(ITEMS, PORTABLE_STORAGE_INTERFACE);
                s.place(OTHER, PORTABLE_STORAGE_INTERFACE);
                with_test_world(world, || {
                    let five = s.barrel([20, 64, 20], 5);
                    let r = ItemResource::of(&five);
                    let level = s.level().level;
                    let a = items(level, 0, ITEMS);
                    assert_eq!(a.size(&mut s), 0);
                    let internal = Stored {
                        slots: vec![Some(five.clone())],
                        internal: true,
                        ..Stored::default()
                    };
                    let before: Mounted = vec![
                        ([0, 0, 0], internal),
                        ([1, 0, 0], vec![Some(five.clone()), Some(five), None].into()),
                    ];
                    for key in [[3, 64, 3], crate::glue::trains::cargo_key(7, 0)] {
                        actors::set_carried_storage(0, key, before.clone());
                        let was = (connect(ITEMS, key), connect(OTHER, key));
                        assert_eq!(a.size(&mut s), 3);
                        let source = Source::of(0, key).unwrap();
                        let shared = |s: &TestServer, pos| {
                            let at = At { level, dim: 0, pos };
                            at.connected(s, Block::PortableStorageInterface).unwrap()
                        };
                        let (x, y) = (shared(&s, ITEMS), shared(&s, OTHER));
                        for keep in [false, true] {
                            let _ = s.transaction(|host, tx| {
                                assert_eq!(x.extract(host, tx, 0, &r, 1).unwrap(), 1);
                                let nested = host.transaction(|host, tx| {
                                    assert_eq!(y.extract(host, tx, 0, &r, 4).unwrap(), 4);
                                    Err::<(), ()>(())
                                });
                                assert!(nested.is_err());
                                assert_eq!(y.extract(host, tx, 1, &r, 2).unwrap(), 2);
                                carried::change_items(host, tx, source, |s| s[0].1[0] = None)
                                    .unwrap();
                                assert_eq!(x.insert(host, tx, 2, &r, 3).unwrap(), 3);
                                if keep { Ok(()) } else { Err(()) }
                            });
                            let now = actors::carried_storage(0, key).unwrap();
                            let told = (interface_now(ITEMS), interface_now(OTHER));
                            if keep {
                                assert_eq!([0, 1, 2].map(|i| a.amount(&mut s, i)), [4, 3, 3]);
                                assert_eq!(now[0].1[0], None);
                                assert!(told.0 != was.0 && told.1 != was.1);
                            } else {
                                assert_eq!(now, before, "{key:?}");
                                assert_eq!(told, was, "an abort tells nobody");
                            }
                        }
                    }
                });
            },
        );
    }

    #[test]
    fn a_creative_crates_slots_never_change() {
        isolated_assembly(
            "glue::contraptions::interface::tests::a_creative_crates_slots_never_change",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                s.place(ITEMS, PORTABLE_STORAGE_INTERFACE);
                with_test_world(world, || {
                    let five = s.barrel([20, 64, 20], 5);
                    let (r, coal) = (ItemResource::of(&five), s.stack("minecraft:coal", 1));
                    let coal = ItemResource::of(&coal);
                    let crate_of = Stored {
                        slots: vec![r.to_stack(64), None],
                        source: actors::RidesAs::Crate,
                        ..Stored::default()
                    };
                    let before: Mounted = vec![([1, 0, 0], crate_of)];
                    let (key, level) = ([3, 64, 3], s.level().level);
                    actors::set_carried_storage(0, key, before.clone());
                    connect(ITEMS, key);
                    let a = items(level, 0, ITEMS);
                    assert_eq!(a.size(&mut s), 2);
                    assert!(a.is_valid(&mut s, 0, &coal) && a.is_valid(&mut s, 1, &coal));
                    let at = At {
                        level,
                        dim: 0,
                        pos: ITEMS,
                    };
                    let x = at.connected(&s, Block::PortableStorageInterface).unwrap();
                    s.transaction(|host, tx| {
                        for _ in 0..3 {
                            assert_eq!(x.extract(host, tx, 0, &r, 64).unwrap(), 64);
                        }
                        assert_eq!(x.extract(host, tx, 1, &r, 1).unwrap(), 0);
                        for slot in [0, 1] {
                            assert_eq!(x.insert(host, tx, slot, &coal, 64).unwrap(), 64);
                        }
                        Ok::<(), ()>(())
                    })
                    .unwrap();
                    assert_eq!(actors::carried_storage(0, key), Some(before));
                });
            },
        );
    }

    #[test]
    fn an_abort_undoes_every_fluid_write() {
        isolated_assembly(
            "glue::contraptions::interface::tests::an_abort_undoes_every_fluid_write",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                s.place(OTHER, PORTABLE_FLUID_INTERFACE);
                with_test_world(world, || {
                    let level = s.level().level;
                    let f = fluids(level, 0, OTHER);
                    assert_eq!((f.size(&mut s), f.capacity(&mut s, 0, None)), (1, 0));
                    let key = [3, 64, 3];
                    let tank = Multi {
                        width: 1,
                        height: 1,
                        window: false,
                        tank: Tank {
                            fluid: Some(Fluid::Water),
                            amount: 900,
                        },
                    };
                    let saved = actors::saved_test_tank(tank);
                    actors::storage_from_nbt(&s.level(), key, Some(&saved));
                    let was = connect(OTHER, key);
                    let dirty = actors::dirty_serial(0, key);
                    let at = At {
                        level,
                        dim: 0,
                        pos: OTHER,
                    };
                    let x = at.connected(&s, Block::PortableFluidInterface).unwrap();
                    let w = Fluid::Water;
                    for keep in [false, true] {
                        let _ = s.transaction(|host, tx| {
                            assert_eq!(x.drain(host, tx, 0, w, 200).unwrap(), 200);
                            assert_eq!(x.drain(host, tx, 0, w, 300).unwrap(), 300);
                            assert_eq!(x.fill(host, tx, 0, w, 50).unwrap(), 50);
                            if keep { Ok(()) } else { Err(()) }
                        });
                        assert_eq!(f.amount(&mut s, 0), if keep { 450 } else { 900 });
                        assert_eq!(interface_now(OTHER) != was, keep);
                        assert_eq!(actors::dirty_serial(0, key) != dirty, keep);
                    }
                    // What a pump moves is saved with the structure, not at its next save.
                    use crate::glue::persist;
                    persist::clear();
                    assert_eq!(actors::pfi_drain(&s.level(), OTHER, 50, w), 50);
                    assert!(persist::marked(0, key));
                    persist::clear();
                    assert_eq!(actors::pfi_fill(&s.level(), OTHER, w, 50), Some(50));
                    assert!(persist::marked(0, key));
                });
            },
        );
    }

    #[test]
    fn a_carried_toolbox_gives_its_items_and_takes_none() {
        isolated_assembly(
            "glue::contraptions::interface::tests::a_carried_toolbox_gives_its_items_and_takes_none",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                s.place(ITEMS, PORTABLE_STORAGE_INTERFACE);
                with_test_world(world, || {
                    let five = s.barrel([20, 64, 20], 5);
                    let r = ItemResource::of(&five);
                    let mut toolbox: Stored = vec![None; create_engine::toolbox::SLOTS].into();
                    toolbox[4] = Some(five.clone());
                    toolbox[5] = Some(five);
                    let key = [3, 64, 3];
                    let storage = vec![([0, 0, 0], toolbox), ([1, 0, 0], vec![None; 2].into())];
                    actors::set_carried_storage(0, key, storage);
                    connect(ITEMS, key);
                    let level = s.level().level;
                    let h = items(level, 0, ITEMS);
                    assert_eq!(h.size(&mut s), create_engine::toolbox::STORED + 2);
                    let at = At {
                        level,
                        dim: 0,
                        pos: ITEMS,
                    };
                    let x = at.connected(&s, Block::PortableStorageInterface).unwrap();
                    let _ = s.transaction(|host, tx| {
                        assert_eq!(x.insert(host, tx, 0, &r, 1).unwrap(), 0);
                        assert_eq!(x.insert(host, tx, 5, &r, 1).unwrap(), 0);
                        assert_eq!(x.insert(host, tx, 32, &r, 1).unwrap(), 1);
                        assert_eq!(x.extract(host, tx, 4, &r, 5).unwrap(), 5);
                        Ok::<(), ()>(())
                    });
                    assert_eq!([4, 5, 32].map(|i| h.amount(&mut s, i)), [5, 0, 1]);
                });
            },
        );
    }

    /// `PortableStorageInterfaceBlockEntity.startTransferringTo` takes one contraption's storage:
    /// each hand of a clock is one.
    #[test]
    fn an_interface_on_one_hand_of_a_clock_reaches_only_that_hand() {
        isolated_assembly(
            "glue::contraptions::interface::tests::an_interface_on_one_hand_of_a_clock_reaches_only_that_hand",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                s.place(ITEMS, PORTABLE_STORAGE_INTERFACE);
                s.place(OTHER, PORTABLE_FLUID_INTERFACE);
                with_test_world(world, || {
                    let key = [3, 64, 3];
                    let hands = [[0, 1, 0], [0, 2, 0]];
                    with_world(|w| {
                        let clock = create_engine::lifts::RunningClock {
                            clock: Default::default(),
                            facing: create_engine::kinetics::Dir::Up,
                            rpm: 16.0,
                            hour: vec![(hands[0], 1)],
                            minute: Some((0, vec![(hands[1], 1)])),
                        };
                        w.dims[0].lifts.clocks.insert(key, clock);
                    });
                    let tanks = [500, 900].into_iter().zip(hands).map(|(amount, at)| {
                        let tank = Tank {
                            fluid: Some(Fluid::Water),
                            amount,
                        };
                        let saved = actors::saved_test_tank(Multi {
                            width: 1,
                            height: 1,
                            window: false,
                            tank,
                        });
                        let crate::platform::Tag::List(mut l) = saved else {
                            unreachable!()
                        };
                        let crate::platform::Tag::Compound(mut c) = l.remove(0) else {
                            unreachable!()
                        };
                        let at = crate::platform::Tag::IntArray(at.to_vec());
                        c.insert("pos".into(), at);
                        crate::platform::Tag::Compound(c)
                    });
                    let tanks = crate::platform::Tag::List(tanks.collect());
                    actors::storage_from_nbt(&s.level(), key, Some(&tanks));
                    let five = s.barrel([20, 64, 20], 5);
                    let r = ItemResource::of(&five);
                    let fresh: Mounted = vec![
                        (hands[0], vec![Some(five.clone())].into()),
                        (hands[1], vec![None, Some(five), None].into()),
                    ];
                    let level = s.level().level;
                    let (h, f) = (items(level, 0, ITEMS), fluids(level, 0, OTHER));
                    for (part, slots, water) in [(1, 1, 500), (2, 3, 900)] {
                        actors::set_carried_storage(0, key, fresh.clone());
                        for at in [ITEMS, OTHER] {
                            let mut psi = connect(at, key);
                            psi.part = part;
                            with_world(|w| w.dims[0].psis.insert(at, psi));
                        }
                        assert_eq!(h.size(&mut s), slots);
                        let pos = ITEMS;
                        let at = At { level, dim: 0, pos };
                        let x = at.connected(&s, Block::PortableStorageInterface).unwrap();
                        let _ = s.transaction(|host, tx| {
                            for i in 0..slots {
                                x.extract(host, tx, i, &r, 5).unwrap();
                                assert_eq!(x.insert(host, tx, i, &r, 7).unwrap(), 7);
                            }
                            Ok::<(), ()>(())
                        });
                        let now = actors::carried_storage(0, key).unwrap();
                        let (mine, other) = (usize::from(part) - 1, 2 - usize::from(part));
                        assert_eq!(now[other], fresh[other], "the other hand's");
                        assert!(now[mine].1.iter().all(|s| s.as_ref().unwrap().count() == 7));
                        assert_eq!((f.size(&mut s), f.amount(&mut s, 0)), (1, water));
                        let w = Fluid::Water;
                        assert_eq!(actors::pfi_drain(&s.level(), OTHER, 5000, w), water);
                        assert_eq!(actors::pfi_fill(&s.level(), OTHER, w, water), Some(water));
                    }
                });
            },
        );
    }
}
