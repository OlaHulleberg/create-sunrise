//! Stacks of Create for Java outside its own blocks: what it kept in its own components moves to where
//! the port keeps it, once, as the stack is first in a player's inventory, or as one of Create's blocks
//! or a hopper is to take it out of a container.

use crate::glue::logistics::items;
use crate::glue::server::ServerLevel;
use crate::glue::world;
use crate::platform::{
    Host, HostTransaction as _, InventoryMoveItemEvent, ItemResource, ItemStack, LevelRef,
    PlayerRef, ResourceHandler, ServerHost,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

thread_local! {
    static CHANGED: RefCell<HashSet<u128>> = RefCell::default();
    /// The containers hoppers took items of Create out of lately.
    static HOPPED: RefCell<HashMap<(LevelRef, [i32; 3]), Hopped>> = RefCell::default();
}

/// Ticks without a hopper's move until a container may hold stacks that weren't read again.
const LOOKED: u8 = 20;

#[derive(Default)]
struct Hopped {
    /// What is in it is read at the next tick.
    looks: bool,
    /// Ticks for which it counts as read.
    left: u8,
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

/// The first item a hopper is to take out of a container waits until the level's next tick read
/// what is in it: the hook can't look into it, nor write.
pub(crate) fn hopper_moves(host: &dyn Host, event: &mut InventoryMoveItemEvent<'_>) {
    let holds = ["shulker_box", "bundle", "crossbow"];
    if !event.item.starts_with("create:") && !holds.iter().any(|h| event.item.ends_with(h)) {
        return;
    }
    let level = (0..world::level_count())
        .filter_map(world::level_handle)
        .find(|l| l.in_place(host));
    if let Some(level) = level {
        HOPPED.with_borrow_mut(|h| {
            let at = h.entry((level, event.source)).or_default();
            at.looks = true;
            event.cancelled = at.left == 0;
        });
    }
}

pub(super) fn level_tick(lv: &mut ServerLevel<'_>) {
    let level = lv.level;
    let looks: Vec<[i32; 3]> = HOPPED.with_borrow_mut(|h| {
        h.retain(|(l, _), at| {
            if *l != level {
                return true;
            }
            at.left = if at.looks { LOOKED } else { at.left - 1 };
            at.left > 0
        });
        let here = h.iter_mut().filter(|((l, _), _)| *l == level);
        here.filter_map(|((_, pos), at)| std::mem::take(&mut at.looks).then_some(*pos))
            .collect()
    });
    for pos in looks {
        if let Some(from) = items::items_at(lv, pos, None) {
            read_in(lv.host, &*from);
        }
    }
}

pub(super) fn world_closed() {
    CHANGED.take();
    HOPPED.take();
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

    /// One of Create's blocks takes a stack of Java's out of a barrel read, and a hopper waits
    /// until it is.
    #[test]
    fn a_stack_of_java_s_is_read_as_it_leaves_a_container() {
        let name = "glue::items::javas::tests::a_stack_of_java_s_is_read_as_it_leaves_a_container";
        isolated_assembly(name, || {
            const AT: [i32; 3] = [2, 64, 2];
            let (mut s, world) = TestServer::with_create(&[], &["create:filter"]);
            with_test_world(world, || {
                s.whole_transactions = true;
                let level = s.level().level;
                world::note_level(level, 0);
                let deny = || ("create:filter_items_blacklist", Tag::Byte(1));
                let java = with(s.stack("create:filter", 3), vec![deny()]);
                let custom = ("minecraft:custom_data", Tag::compound([deny()]));
                let own = with(s.stack("create:filter", 3), vec![custom]);
                let fill = |s: &mut TestServer| {
                    s.container(AT, crate::glue::trains::test_server::BARREL, 27);
                    s.put_slot(AT, 0, Some(java.clone()));
                };
                fill(&mut s);
                let up = crate::platform::Direction::Up;
                let took = items::take_from(&mut s.level(), AT, up, |_| true, 64, false);
                assert_eq!(took, Some(own.clone()));
                let asks = |s: &TestServer, item: &str| {
                    let mut cancel = false;
                    crate::platform::dispatch_inventory_move_item(
                        s,
                        AT,
                        [2, 63, 2],
                        item,
                        &mut cancel,
                    );
                    cancel
                };
                fill(&mut s);
                assert!(!asks(&s, "minecraft:stone"));
                assert!(asks(&s, "create:filter"));
                assert_eq!(s.barrel_slot(AT), Some(&java));
                level_tick(&mut s.level());
                assert_eq!(s.barrel_slot(AT), Some(&own));
                assert!(!asks(&s, "create:filter"));
                level_tick(&mut s.level());
                (1..LOOKED).for_each(|_| level_tick(&mut s.level()));
                assert!(
                    !asks(&s, "create:filter"),
                    "one that goes on hopping never waits"
                );
                (0..=LOOKED).for_each(|_| level_tick(&mut s.level()));
                assert!(HOPPED.with_borrow(HashMap::is_empty));
                assert!(asks(&s, "create:filter"));
            });
        });
    }
}
