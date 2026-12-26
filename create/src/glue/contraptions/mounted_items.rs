//! Addon blocks whose items stay the addon's own while a structure carries them
//! (`MountedItemStorageType` of a storage that only points at its items, a wireless chest's):
//! the block rides with its block entity's data, and the registered callback makes an item
//! handler of that data whenever the structure's shared inventory is used.

use super::actors;
use super::carried::Source;
use crate::api::contraptions::{MountedItems, RegisterError};
use crate::glue::addon_calls::Role;
use crate::platform::{
    Compound, HostTransaction as _, ItemResource, ItemStack, Overanswered, ResourceHandler,
    ServerHost, TransactionContext, TransactionError,
};

/// A carried block with items of its own: the addon block's id and its block entity's data.
pub(crate) type Access = (String, Compound);

type Answer = Result<u32, TransactionError<Overanswered>>;

pub(crate) fn register(
    block: &str,
    open: crate::api::contraptions::MountedItemsFn,
) -> Result<(), RegisterError> {
    super::addon::register(block, |entry| {
        entry.items = Some(open);
        entry.storage = false;
    })?;
    Role::MountedItems.registered(block);
    Ok(())
}

/// One carried block's handler. A panic in it drops the block's registration, undoes what the
/// call wrote and answers as a handler with no slots.
pub(crate) struct Carried {
    block: String,
    handler: Box<dyn ResourceHandler<ItemResource>>,
}

impl Carried {
    fn ask<R>(
        &self,
        name: &str,
        f: impl FnOnce(&dyn ResourceHandler<ItemResource>) -> R,
    ) -> Option<R> {
        Role::MountedItems.call(self.block.as_str(), name, || f(&*self.handler))
    }

    /// A write through the handler, in a transaction of its own that a panic rolls back.
    fn write(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        name: &str,
        f: impl FnOnce(
            &dyn ResourceHandler<ItemResource>,
            &mut dyn ServerHost,
            &TransactionContext,
        ) -> Answer,
    ) -> Answer {
        if !host.transaction_matches(Some(tx)) {
            return Err(TransactionError::InvalidContext);
        }
        let mut f = Some(f);
        let wrote = host.transaction(|host, tx| match f.take() {
            Some(f) => self
                .ask(name, |h| f(h, host, tx))
                .ok_or(None)?
                .map_err(Some),
            None => Err(None),
        });
        match wrote {
            Ok(n) => Ok(n),
            Err(TransactionError::Aborted(None)) => Ok(0),
            Err(TransactionError::Aborted(Some(e))) => Err(e),
            Err(TransactionError::InvalidContext) => Err(TransactionError::InvalidContext),
            Err(TransactionError::Unavailable) => Err(TransactionError::Unavailable),
            Err(TransactionError::CommitRefused) => Err(TransactionError::CommitRefused),
        }
    }
}

impl ResourceHandler<ItemResource> for Carried {
    fn size(&self, host: &mut dyn ServerHost) -> usize {
        self.ask("size", |h| h.size(host)).unwrap_or(0)
    }
    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemResource> {
        self.ask("resource", |h| h.resource(host, index)).flatten()
    }
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        self.ask("amount", |h| h.amount(host, index)).unwrap_or(0)
    }
    fn capacity(
        &self,
        host: &mut dyn ServerHost,
        index: usize,
        resource: Option<&ItemResource>,
    ) -> u32 {
        self.ask("capacity", |h| h.capacity(host, index, resource))
            .unwrap_or(0)
    }
    fn is_valid(&self, host: &mut dyn ServerHost, index: usize, resource: &ItemResource) -> bool {
        self.ask("is_valid", |h| h.is_valid(host, index, resource))
            .unwrap_or(false)
    }
    fn insert_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Answer {
        self.write(host, tx, "insert_at", |h, host, tx| {
            h.insert_at(host, tx, index, resource, amount)
        })
    }
    fn extract_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Answer {
        self.write(host, tx, "extract_at", |h, host, tx| {
            h.extract_at(host, tx, index, resource, amount)
        })
    }
}

/// The handlers of the carried blocks `list` names, those the addon has items for now.
fn opened(list: Vec<Access>) -> Vec<Carried> {
    list.into_iter()
        .filter_map(|(block, data)| {
            let open = super::addon::entry(&block).items?;
            let handler = Role::MountedItems
                .call(block.as_str(), "open", || {
                    open(&MountedItems {
                        block: &block,
                        data: &data,
                    })
                })
                .flatten()?;
            Some(Carried { block, handler })
        })
        .collect()
}

/// The handlers contraption `key` of level `dim` carries.
pub(crate) fn carried(dim: usize, key: [i32; 3]) -> Vec<Carried> {
    opened(actors::item_accesses(dim, key))
}

/// The handlers `source` carries, a cart's read from its rider unless it is lent.
pub(crate) fn of(host: &mut dyn ServerHost, source: Source) -> Vec<Carried> {
    match (source.key(), source) {
        (Some((dim, key)), _) => carried(dim, key),
        (None, Source::Cart { rider }) => {
            opened(crate::glue::trains::cart_item_accesses(host, rider).unwrap_or_default())
        }
        (None, _) => Vec::new(),
    }
}

/// The handlers saved with a cart's other block data (`held_to_nbt`).
pub(crate) fn saved(held: Option<&crate::platform::Tag>) -> Vec<Carried> {
    opened(actors::saved_item_accesses(held))
}

/// `ItemHandlerHelper.insertItem` of `stack` into the first of `handlers` with room, then the
/// next: what is left.
pub(crate) fn insert(
    host: &mut dyn ServerHost,
    handlers: &[Carried],
    stack: ItemStack,
) -> Option<ItemStack> {
    let resource = ItemResource::of(&stack);
    let mut left = stack.count();
    for handler in handlers {
        if left == 0 {
            break;
        }
        let put = host.transaction(|host, tx| handler.insert(host, tx, &resource, left));
        left -= put.unwrap_or(0).min(left);
    }
    if left == stack.count() {
        return Some(stack);
    }
    resource.to_stack(left).filter(|_| left > 0)
}

/// `ItemHelper.extract(storage, test, 1, false)`: one of the first stack in `handlers` that
/// `accepts`.
pub(crate) fn extract_one(
    host: &mut dyn ServerHost,
    handlers: &[Carried],
    accepts: impl Fn(&mut dyn ServerHost, &ItemStack) -> bool,
) -> Option<ItemStack> {
    for handler in handlers {
        for index in 0..handler.size(host) {
            if handler.amount(host, index) == 0 {
                continue;
            }
            let Some(resource) = handler.resource(host, index) else {
                continue;
            };
            if !resource.to_stack(1).is_some_and(|s| accepts(host, &s)) {
                continue;
            }
            let took = host.transaction(|host, tx| {
                match handler.extract_at(host, tx, index, &resource, 1) {
                    Ok(1) => Ok(()),
                    _ => Err(()),
                }
            });
            if took.is_ok() {
                return resource.to_stack(1);
            }
        }
    }
    None
}

/// Every stack in `handlers`, copied.
pub(crate) fn stacks(host: &mut dyn ServerHost, handlers: &[Carried]) -> Vec<ItemStack> {
    let mut out = Vec::new();
    for handler in handlers {
        for index in 0..handler.size(host) {
            let mut left = handler.amount(host, index);
            let Some(resource) = handler.resource(host, index).filter(|_| left > 0) else {
                continue;
            };
            // A slot may hold more than a stack can say.
            let max = host.max_stack_size(resource.item()).unwrap_or(64).max(1);
            while left > 0 {
                let n = left.min(max);
                out.extend(resource.to_stack(n));
                left -= n;
            }
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::api::contraptions as api;
    use crate::glue::contraptions::{num, unnum};
    use crate::glue::names::Named as _;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::{SnapshotJournal, Tag};
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;
    use std::sync::Arc;

    pub(in crate::glue) const CHEST: &str = "example:linked_chest";
    const KEY: [i32; 3] = [5, 64, 5];
    const SLOTS: usize = 2;
    type Slots = Vec<Option<ItemStack>>;

    thread_local! {
        /// The addon's channels, which every chest of a channel shows.
        static CHANNELS: RefCell<BTreeMap<i32, Slots>> = const { RefCell::new(BTreeMap::new()) };
        static KIND: Cell<Option<crate::platform::BlockEntityTypeKey>> = const { Cell::new(None) };
        static JOURNAL: Arc<Journal> = Arc::new(Journal(1));
        static PANICS: Cell<bool> = const { Cell::new(false) };
        /// How many times over a slot holds its stack.
        static BULK: Cell<u32> = const { Cell::new(1) };
    }

    struct Channel(i32);
    struct Journal(i32);

    impl SnapshotJournal for Journal {
        type Snapshot = Slots;
        fn create_snapshot(&self) -> Slots {
            channel(self.0)
        }
        fn revert_to_snapshot(&self, was: Slots) {
            CHANNELS.with_borrow_mut(|c| c.insert(self.0, was));
        }
    }

    fn channel(n: i32) -> Slots {
        CHANNELS.with_borrow(|c| c[&n].clone())
    }

    pub(in crate::glue) fn counts(n: i32) -> Vec<u32> {
        let count = |s: &Option<ItemStack>| s.as_ref().map_or(0, ItemStack::count);
        channel(n).iter().map(count).collect()
    }

    impl Channel {
        fn write(
            &self,
            host: &mut dyn ServerHost,
            tx: &TransactionContext,
            index: usize,
            to: Option<ItemStack>,
        ) -> Result<(), TransactionError<Overanswered>> {
            // One journal for the channel, whichever chest writes it.
            let journal = JOURNAL.with(Arc::clone);
            journal.update_snapshots(host, tx)?;
            CHANNELS.with_borrow_mut(|c| c.get_mut(&self.0).unwrap()[index] = to);
            assert!(!PANICS.get(), "the addon's mistake");
            Ok(())
        }
    }

    impl ResourceHandler<ItemResource> for Channel {
        fn size(&self, _: &mut dyn ServerHost) -> usize {
            SLOTS
        }
        fn resource(&self, _: &mut dyn ServerHost, index: usize) -> Option<ItemResource> {
            channel(self.0)[index].as_ref().map(ItemResource::of)
        }
        fn amount(&self, _: &mut dyn ServerHost, index: usize) -> u32 {
            counts(self.0)[index] * BULK.get()
        }
        fn capacity(&self, _: &mut dyn ServerHost, _: usize, _: Option<&ItemResource>) -> u32 {
            64
        }
        fn insert_at(
            &self,
            host: &mut dyn ServerHost,
            tx: &TransactionContext,
            index: usize,
            resource: &ItemResource,
            amount: u32,
        ) -> Answer {
            let held = channel(self.0)[index].clone();
            if held.as_ref().is_some_and(|h| !resource.matches(h)) {
                return Ok(0);
            }
            let have = held.map_or(0, |h| h.count());
            let n = amount.min(64 - have);
            if n > 0 {
                self.write(host, tx, index, resource.to_stack(have + n))?;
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
        ) -> Answer {
            let Some(held) = channel(self.0)[index]
                .clone()
                .filter(|h| resource.matches(h))
            else {
                return Ok(0);
            };
            let n = amount.min(held.count());
            self.write(host, tx, index, held.shrink(n))?;
            Ok(n)
        }
    }

    fn open(block: &MountedItems<'_>) -> Option<Box<dyn ResourceHandler<ItemResource>>> {
        assert_eq!(block.block, CHEST);
        match block.data.get(&"Channel".into()) {
            Some(Tag::Int(n)) => Some(Box::new(Channel(*n))),
            _ => None,
        }
    }

    fn data(n: i32) -> Compound {
        Compound::from([("Channel".into(), Tag::Int(n))])
    }

    /// A level with a chest of channel 1, whose slots are empty, at [`KEY`]; `path` is the
    /// test's.
    pub(in crate::glue) fn with_chest(path: &str, f: fn(&mut TestServer)) {
        isolated_assembly(path, || {
            let (mut s, world) =
                TestServer::with_extra_states(&[[0.5, 64.0, 0.5]], &[(CHEST, 0)], |r| {
                    crate::glue::trains::register_riders(r);
                    r.block_key(CHEST);
                    KIND.set(Some(r.block_entity_type(CHEST).blocks(&[CHEST]).build()));
                    api::register_simple_storage(r, CHEST).unwrap();
                    api::register_mounted_items(r, CHEST, open).unwrap();
                });
            s.whole_transactions = true;
            s.with_entity(KEY, CHEST, KIND.get().unwrap(), data(1));
            CHANNELS.with_borrow_mut(|c| c.insert(1, vec![None; SLOTS]));
            with_test_world(world, || f(&mut s));
        });
    }

    /// A chest of channel 1 put at `pos`.
    pub(in crate::glue) fn place_chest(s: &mut TestServer, pos: [i32; 3]) {
        s.with_entity(pos, CHEST, KIND.get().unwrap(), data(1));
    }

    pub(in crate::glue) fn fill(slots: [Option<ItemStack>; SLOTS]) {
        CHANNELS.with_borrow_mut(|c| c.insert(1, slots.to_vec()));
    }

    #[test]
    fn a_carried_chest_reads_and_writes_its_addons_items_and_lands_with_its_data() {
        const TO: [i32; 3] = [9, 64, 5];
        with_chest(
            "glue::contraptions::mounted_items::tests::a_carried_chest_reads_and_writes_its_addons_items_and_lands_with_its_data",
            |s| {
                let coal = s.stack("minecraft:coal", 60);
                fill([Some(coal.clone()), None]);
                let state = s.state(CHEST);
                assert_eq!(unnum(num(state)), Some(state));
                let blocks = [([0; 3], num(state))];
                let (_, failed) = actors::carry_storage(&mut s.level(), KEY, KEY, &blocks);
                assert!(failed.is_empty());
                assert_eq!(
                    counts(1),
                    [60, 0],
                    "assembly takes nothing out of the channel"
                );
                assert_eq!(actors::carried_storage(0, KEY), None);

                // It is saved and loaded with the block's data alone.
                let saved = actors::storage_to_nbt(&s.level(), KEY);
                actors::forget_carried(0, KEY, |_| true);
                assert!(carried(0, KEY).is_empty());
                actors::storage_from_nbt(&s.level(), KEY, saved.as_ref());
                assert_eq!(self::saved(saved.as_ref()).len(), 1);

                let handlers = carried(0, KEY);
                assert_eq!(handlers.len(), 1);
                let diamond = s.stack("minecraft:diamond", 70);
                assert_eq!(insert(s, &handlers, coal.clone()), None);
                assert_eq!(counts(1), [64, 56]);
                assert_eq!(
                    insert(s, &handlers, diamond.clone()),
                    Some(diamond),
                    "nothing fits"
                );
                let coal_left = s.stack("minecraft:coal", 20);
                let over = insert(s, &handlers, coal_left).unwrap();
                assert_eq!((over.count(), counts(1)), (12, vec![64, 64]));
                assert!(extract_one(s, &handlers, |_, _| false).is_none());
                let one = extract_one(s, &handlers, |h, i| i.item().name(&*h) == "minecraft:coal");
                assert_eq!(one.unwrap().count(), 1);
                assert_eq!(counts(1), [63, 64]);
                let read = actors::storage_stacks(s, 0, KEY);
                assert_eq!(read.iter().map(ItemStack::count).sum::<u32>(), 127);

                s.with_entity(TO, CHEST, KIND.get().unwrap(), Compound::new());
                actors::release_storage(&mut s.level(), KEY, |_| TO, |_| true);
                assert_eq!(
                    s.entity_data[&TO].get(&"Channel".into()),
                    Some(&Tag::Int(1))
                );
                assert_eq!(counts(1), [63, 64], "landing gives the block no items");
            },
        );
    }

    /// The chest at [`KEY`] taken by contraption `key`.
    pub(in crate::glue) fn take_chest(s: &mut TestServer, key: [i32; 3]) {
        let blocks = [([0; 3], num(s.state(CHEST)))];
        let (_, failed) = actors::carry_storage(&mut s.level(), key, KEY, &blocks);
        assert!(failed.is_empty());
    }

    /// An addon opens the menu of the channel the clicked chest rides with.
    #[test]
    fn a_clicked_chest_gives_its_data() {
        with_chest(
            "glue::contraptions::mounted_items::tests::a_clicked_chest_gives_its_data",
            |s| {
                take_chest(s, KEY);
                s.join(42);
                let host: &dyn ServerHost = s;
                let player = host.players().server_players()[0];
                let clicked = |local| api::MovingInteraction {
                    level: host.level("minecraft:overworld").unwrap(),
                    player,
                    hand: crate::platform::Hand::Main,
                    state: s.state(CHEST),
                    local,
                    dim: 0,
                    clicked: actors::Clicked::Anchored {
                        anchor: KEY,
                        key: KEY,
                    },
                };
                let (chest, none) = (clicked([0; 3]), clicked([0, 1, 0]));
                let data = chest.block_data(s).unwrap();
                assert_eq!(data.get(&"Channel".into()), Some(&Tag::Int(1)));
                assert_eq!(none.block_data(s), None);
            },
        );
    }

    /// `MountedItemStorageType.REGISTRY`: a block's own registration comes before the storage its
    /// tag would give it (`MountedItemStorageFallbackProvider`).
    #[test]
    fn a_registered_block_in_the_simple_storage_tag_keeps_its_items() {
        with_chest(
            "glue::contraptions::mounted_items::tests::a_registered_block_in_the_simple_storage_tag_keeps_its_items",
            |s| {
                s.tag_block("create:simple_mounted_storage", CHEST);
                let state = s.state(CHEST);
                assert!(actors::vanilla_storage(s, state).is_some());
                assert!(!actors::is_storage(&s.level(), KEY));
                take_chest(s, KEY);
                assert_eq!(carried(0, KEY).len(), 1);
            },
        );
    }

    #[test]
    fn a_panic_undoes_what_the_handler_wrote_and_drops_it() {
        with_chest(
            "glue::contraptions::mounted_items::tests::a_panic_undoes_what_the_handler_wrote_and_drops_it",
            |s| {
                fill([Some(s.stack("minecraft:coal", 5)), None]);
                take_chest(s, KEY);
                let handlers = carried(0, KEY);
                PANICS.set(true);
                assert!(extract_one(s, &handlers, |_, _| true).is_none());
                PANICS.set(false);
                assert_eq!(counts(1), [5, 0]);
                assert_eq!(handlers[0].size(s), 0);
                assert!(carried(0, KEY).is_empty());
                assert!(actors::storage_stacks(s, 0, KEY).is_empty());
            },
        );
    }

    /// A cargo condition counts whole stacks by the item's own size.
    #[test]
    fn a_slot_of_many_stacks_is_read_as_stacks_of_the_items_size() {
        with_chest(
            "glue::contraptions::mounted_items::tests::a_slot_of_many_stacks_is_read_as_stacks_of_the_items_size",
            |s| {
                fill([
                    Some(s.stack("minecraft:slime_ball", 16)),
                    Some(s.stack("minecraft:coal", 50)),
                ]);
                take_chest(s, KEY);
                s.fake.registries.item_component(
                    "minecraft:slime_ball",
                    "minecraft:max_stack_size",
                    Tag::Int(16),
                );
                BULK.set(2);
                let read = actors::storage_stacks(s, 0, KEY);
                BULK.set(1);
                let read: Vec<u32> = read.iter().map(ItemStack::count).collect();
                assert_eq!(read, [16, 16, 64, 36]);
            },
        );
    }

    #[test]
    fn an_interface_reaches_an_addons_items_after_the_structures_own() {
        use crate::glue::contraptions::interface;
        use crate::glue::trains::test_server::PORTABLE_STORAGE_INTERFACE;
        const AT: [i32; 3] = [9, 64, 9];
        with_chest(
            "glue::contraptions::mounted_items::tests::an_interface_reaches_an_addons_items_after_the_structures_own",
            |s| {
                let coal = s.stack("minecraft:coal", 5);
                let r = ItemResource::of(&coal);
                fill([None, Some(coal.clone())]);
                take_chest(s, KEY);
                let own = vec![([1, 0, 0], vec![Some(coal)].into())];
                actors::set_carried_storage(0, KEY, own.clone());
                s.place(AT, PORTABLE_STORAGE_INTERFACE);
                let mut psi = create_engine::psi::Stationary::default();
                psi.start_transferring_to(KEY, 1.0);
                psi.timer = create_engine::psi::ANIMATION + 1;
                crate::glue::world::with_world(|w| w.dims[0].psis.insert(AT, psi));

                let level = s.level().level;
                let items = interface::items(level, 0, AT);
                assert_eq!(items.size(s), 1 + SLOTS);
                assert_eq!([0, 1, 2].map(|i| items.amount(s, i)), [5, 0, 5]);
                assert_eq!(items.resource(s, 1), None);
                assert_eq!(items.resource(s, 2), Some(r.clone()));
                assert_eq!(
                    (items.capacity(s, 1, None), items.capacity(s, 3, None)),
                    (64, 0)
                );
                assert!(items.is_valid(s, 2, &r) && !items.is_valid(s, 3, &r));
                for keep in [false, true] {
                    let _ = s.transaction(|host, tx| {
                        assert_eq!(items.extract_at(host, tx, 2, &r, 9).unwrap(), 5);
                        assert_eq!(items.insert_at(host, tx, 1, &r, 3).unwrap(), 3);
                        assert_eq!(items.insert_at(host, tx, 3, &r, 3).unwrap(), 0);
                        if keep { Ok(()) } else { Err(()) }
                    });
                    let left = if keep { [3, 0] } else { [0, 5] };
                    assert_eq!(counts(1), left);
                }
                assert_eq!(actors::carried_storage(0, KEY), Some(own));
            },
        );
    }
}
