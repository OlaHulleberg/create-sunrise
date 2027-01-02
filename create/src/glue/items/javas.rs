//! Stacks of Create for Java outside its own blocks: what it kept in its own components moves to where
//! the port keeps it, once: as a column that holds them comes in, as the stack is first in a player's
//! inventory, or as one of Create's blocks is to take it out of a container. Hoppers never wait for it.

use crate::glue::logistics::items;
use crate::glue::schematics::holds_carried;
use crate::glue::server::ServerLevel;
use crate::glue::world_data;
use crate::platform::{
    Host, HostTransaction as _, ItemResource, ItemStack, PlayerRef, ResourceHandler, ServerHost,
};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashSet};

thread_local! {
    static CHANGED: RefCell<HashSet<u128>> = RefCell::default();
    /// Columns whose containers are still to be read.
    static CAME: RefCell<BTreeSet<(usize, [i32; 2])>> = const { RefCell::new(BTreeSet::new()) };
    /// Whether the open world may hold such stacks (`world_data::may_be_javas`).
    static JAVAS: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Written at the player's tick, not while the game looks through the inventory.
pub(crate) fn inventory_changed(host: &dyn Host, player: u128, stacks: &[Option<ItemStack>]) {
    if stacks.iter().flatten().any(|s| read(host, s).is_some()) {
        CHANGED.with_borrow_mut(|c| c.insert(player));
    }
}

fn read(host: &dyn Host, stack: &ItemStack) -> Option<ItemStack> {
    crate::glue::schematics::carried(host, stack)
}

pub(super) fn player_tick(host: &mut dyn ServerHost, player: PlayerRef) {
    if !CHANGED.with_borrow_mut(|c| c.remove(&player.uuid())) {
        return;
    }
    let stacks: Vec<(u32, ItemStack)> = player
        .with_inventory(&*host, |view| {
            let held = view
                .iter()
                .filter_map(|(slot, s)| Some((slot, s.project()?)));
            held.collect()
        })
        .unwrap_or_default();
    for (slot, stack) in stacks {
        if let Some(read) = read(&*host, &stack)
            && let Err(e) = player.set_inventory_slot(host, slot, Some(read))
        {
            log::warn!("create: slot {slot} keeps an item of Create for Java as it is: {e:?}");
        }
    }
}

/// Reads the stacks in `from` where they are. One it wouldn't take back stays as it is.
pub(in crate::glue) fn read_in(
    host: &mut dyn ServerHost,
    from: &dyn ResourceHandler<ItemResource>,
) {
    for i in 0..from.size(host) {
        let Some(java) = from.resource(host, i) else {
            continue;
        };
        let Some(own) = read(&*host, java.as_stack()) else {
            continue;
        };
        let (own, n) = (ItemResource::of(&own), from.amount(host, i));
        let _ = host.transaction(|host, tx| {
            let moved = from.extract_at(host, tx, i, &java, n) == Ok(n)
                && from.insert_at(host, tx, i, &own, n) == Ok(n);
            moved.then_some(()).ok_or(())
        });
    }
}

/// Column `chunk` of level `dim` came out of the save.
pub(crate) fn column_came(host: &dyn ServerHost, dim: usize, chunk: [i32; 2]) {
    if JAVAS.get().is_none() {
        JAVAS.set(world_data::may_be_javas(host));
    }
    if JAVAS.get() == Some(true) {
        CAME.with_borrow_mut(|c| c.insert((dim, chunk)));
    }
}

pub(crate) fn column_left(dim: usize, chunk: [i32; 2]) {
    CAME.with_borrow_mut(|c| c.remove(&(dim, chunk)));
}

/// Reads the containers in the columns of `lv` that came, before anything in the level ticks. One
/// whose loot is still to be made holds nothing yet and isn't touched.
pub(crate) fn read_columns(lv: &mut ServerLevel<'_>) {
    let came: Vec<[i32; 2]> = CAME.with_borrow_mut(|c| {
        let here = c.extract_if(.., |(dim, _)| *dim == lv.dim);
        here.map(|(_, chunk)| chunk).collect()
    });
    for [x, z] in came.into_iter().map(|c| c.map(|v| v << 4)) {
        let (min, max) = ([x, i32::MIN, z], [x + 16, i32::MAX, z + 16]);
        let all = lv.level.block_entities(&*lv.host, min, max);
        for at in all.into_iter().flatten() {
            let held = lv
                .host
                .block_entity(lv.level, at.pos)
                .filter(|_| {
                    !at.kind
                        .id(&*lv.host)
                        .is_some_and(|k| k.starts_with("create:"))
                })
                .and_then(|entity| entity.data(&*lv.host));
            if held.is_some_and(|data| holds_carried(&data))
                && let Some(from) = items::items_at(lv, at.pos, None)
            {
                read_in(lv.host, &*from);
            }
        }
    }
}

pub(super) fn world_closed() {
    CHANGED.take();
    CAME.take();
    JAVAS.set(None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{BARREL, TestServer, game_kinds, isolated_assembly};
    use crate::glue::world::{self, with_test_world};
    use crate::platform::prelude::PlayersHost as _;
    use crate::platform::{
        Compound, Hooks, ModEntry, Registrar, RegistrationContext, Tag, dispatch_chunk_load,
        dispatch_inventory_move_item,
    };

    const ANNA: u128 = 7;
    const KIND: &str = "minecraft:barrel";

    struct Kinds;

    #[crate::platform::__subscriptions]
    impl Hooks for Kinds {
        fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
            game_kinds(r, &[KIND]);
        }
    }

    fn with(mut stack: ItemStack, components: Vec<(&str, Tag)>) -> ItemStack {
        let all = components.into_iter().map(|(k, v)| (k.into(), v));
        stack.set_components(all.collect::<Compound>()).unwrap();
        stack
    }

    #[test]
    fn a_stack_of_java_s_is_read_as_it_comes_to_a_player() {
        let name = "glue::items::javas::tests::a_stack_of_java_s_is_read_as_it_comes_to_a_player";
        isolated_assembly(name, || {
            let items = [
                "create:filter",
                "create:minecart_contraption",
                "minecraft:bundle",
            ];
            let (mut s, world) = TestServer::with_create(&[], &items);
            with_test_world(world, || {
                s.join(ANNA);
                let player = s.player(ANNA).unwrap();
                let deny = || ("create:filter_items_blacklist", Tag::Byte(1));
                let own = || ("minecraft:custom_data", Tag::compound([deny()]));
                let filter = |s: &TestServer, c| with(s.stack("create:filter", 3), vec![c]);
                let inside = |c| {
                    let components = ("components", Tag::compound([c]));
                    let stack =
                        Tag::compound([("id", Tag::String("create:filter".into())), components]);
                    vec![("minecraft:bundle_contents", Tag::List(vec![stack]))]
                };
                let bundle = |s: &TestServer, c| with(s.stack("minecraft:bundle", 1), inside(c));
                let blocks = Tag::compound([("Blocks", Tag::Byte(1))]);
                let cart = vec![(create_engine::mounted::DATA_KEY, blocks)];
                let cart = with(s.stack("create:minecart_contraption", 1), cart);
                let before = [filter(&s, deny()), bundle(&s, deny()), cart.clone()];
                let after = [filter(&s, own()), bundle(&s, own()), cart];
                for (slot, stack) in before.iter().enumerate() {
                    player
                        .set_inventory_slot(&mut s, slot as u32, Some(stack.clone()))
                        .unwrap();
                }
                let slots = |s: &TestServer| {
                    let slot = |i: usize| {
                        player.with_inventory(s, |v| {
                            v.iter()
                                .find(|(n, _)| *n == i as u32)
                                .and_then(|(_, s)| s.project())
                        })
                    };
                    [0, 1, 2].map(|i| slot(i).flatten().unwrap())
                };
                player_tick(&mut s, player);
                assert_eq!(slots(&s), before, "nothing told");
                inventory_changed(&s, ANNA, &before.map(Some));
                player_tick(&mut s, player);
                assert_eq!(slots(&s), after);
                assert!(
                    after.iter().all(|stack| read(&s, stack).is_none()),
                    "read once"
                );
                let mut held = after[2].to_nbt(&s).unwrap();
                held.insert("Slot".into(), Tag::Int(0));
                let inside = Tag::compound([("Items", Tag::List(vec![Tag::Compound(held)]))]);
                let vault = Compound::from([("Inventory".into(), inside)]);
                let block = create_engine::Block::ItemVault;
                let read = crate::glue::schematics::from_java(&s, block, &vault).unwrap();
                let Some(Tag::List(items)) = read.get(&"Items".into()) else {
                    panic!("{read:?}")
                };
                let Tag::Compound(item) = &items[0] else {
                    panic!("{items:?}")
                };
                let kept = ItemStack::from_nbt(&s, item).unwrap();
                assert_eq!(kept, after[2], "a minecart's structure in a block");
            });
        });
    }

    /// In a world of Java's the stacks in containers are read as their column comes, where they
    /// are; loot still to be made, and any other world's, is left alone. No hopper is ever refused.
    #[test]
    fn a_column_of_java_s_is_read_as_it_comes_and_no_hopper_waits() {
        let name =
            "glue::items::javas::tests::a_column_of_java_s_is_read_as_it_comes_and_no_hopper_waits";
        isolated_assembly(name, || {
            const AT: [i32; 3] = [2, 64, 2];
            let kinds = ModEntry::new("kinds", Box::new(Kinds));
            let (mut s, world) =
                TestServer::with_create_and_addon(&[], &["create:filter"], Some(kinds));
            with_test_world(world, || {
                s.whole_transactions = true;
                let level = s.level().level;
                world::note_level(level, 0);
                let deny = || ("create:filter_items_blacklist", Tag::Byte(1));
                let java = with(s.stack("create:filter", 3), vec![deny()]);
                let custom = ("minecraft:custom_data", Tag::compound([deny()]));
                let own = with(s.stack("create:filter", 3), vec![custom]);
                let saved = |s: &TestServer, stack: &ItemStack| {
                    Compound::from([("Items".into(), {
                        Tag::List(vec![Tag::Compound(stack.to_nbt(s).unwrap())])
                    })])
                };
                let fill = |s: &mut TestServer, data: Compound| {
                    s.container(AT, BARREL, 27);
                    s.game_entity(AT, BARREL, KIND, data);
                    s.put_slot(AT, 0, Some(java.clone()));
                };
                let comes = |s: &mut TestServer, new: bool| {
                    dispatch_chunk_load(s, "minecraft:overworld", [0, 0], new);
                    for hopper in [[2, 63, 2], [2, 65, 2]] {
                        let mut cancel = false;
                        let item = "create:filter";
                        dispatch_inventory_move_item(s, AT, hopper, item, &mut cancel);
                        assert!(!cancel);
                    }
                    read_columns(&mut s.level());
                    s.barrel_slot(AT).cloned()
                };
                let held = saved(&s, &java);
                fill(&mut s, held.clone());
                assert_eq!(
                    comes(&mut s, false).as_ref(),
                    Some(&java),
                    "a world of ours"
                );
                let folder = crate::glue::world_data::folder(&s).unwrap();
                let file = folder.ancestors().nth(2).unwrap().join("data");
                std::fs::create_dir_all(&file).unwrap();
                std::fs::write(file.join("create_tracks.dat"), b"").unwrap();
                world_closed();
                assert_eq!(comes(&mut s, true).as_ref(), Some(&java), "a new column");
                fill(&mut s, Compound::new());
                assert_eq!(
                    comes(&mut s, false).as_ref(),
                    Some(&java),
                    "its loot isn't made"
                );
                fill(&mut s, held);
                assert_eq!(comes(&mut s, false), Some(own.clone()));
                s.put_slot(AT, 0, Some(java.clone()));
                read_columns(&mut s.level());
                assert_eq!(s.barrel_slot(AT), Some(&java), "read once");
                let up = crate::platform::Direction::Up;
                let took = items::take_from(&mut s.level(), AT, up, |_| true, 64, false);
                assert_eq!(
                    took,
                    Some(own),
                    "one of Create's blocks reads it as it takes it"
                );
            });
        });
    }
}
