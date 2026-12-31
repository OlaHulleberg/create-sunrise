//! Stacks of Create for Java that come to a player: what it kept in its own components moves to where
//! the port keeps it, once, as the stack is first in the inventory.

use crate::platform::{Host, ItemStack, PlayerRef, ServerHost};
use std::cell::RefCell;
use std::collections::HashSet;

thread_local! {
    static CHANGED: RefCell<HashSet<u128>> = RefCell::default();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::prelude::PlayersHost as _;
    use crate::platform::{Compound, Tag};

    const ANNA: u128 = 7;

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
}
