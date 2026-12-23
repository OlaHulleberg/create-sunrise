//! Blocks that take a package's contents their own way (`UnpackingHandler.REGISTRY`): Create's
//! mechanical crafters, laid out as the ordered recipe, and addons' (`create::api::packages`).

use super::{Block, ServerLevel, behind, body};
use crate::api::packages::{Craft, OrderContext, Unpack, UnpackFn};
use crate::glue::addon_calls::Role;
use crate::glue::processing::crafter;
use crate::glue::states;
use crate::platform::ItemStack;
use create_engine::stock::Order;
use std::sync::RwLock;

static REGISTRY: RwLock<Vec<(String, UnpackFn)>> = RwLock::new(Vec::new());

pub(crate) fn register(block: &str, callback: UnpackFn) {
    let mut list = REGISTRY.write().unwrap_or_else(|e| e.into_inner());
    list.retain(|(id, _)| id != block);
    list.push((block.to_owned(), callback));
    Role::Unpacking.registered(block);
}

fn callback_of(block: &str) -> Option<UnpackFn> {
    let list = REGISTRY.read().unwrap_or_else(|e| e.into_inner());
    list.iter()
        .find(|(id, _)| id == block)
        .map(|&(_, callback)| callback)
}

fn context(order: Order<ItemStack>) -> OrderContext {
    OrderContext {
        stacks: order.stacks,
        crafts: order
            .crafts
            .into_iter()
            .map(|(pattern, count)| Craft { pattern, count })
            .collect(),
    }
}

/// What became of a package offered to a block that unpacks its own way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Own {
    /// Its items go in (when simulated), or went in.
    Unpacked,
    /// They don't, and nothing changed.
    Refused,
    /// The handler took the package and then said that not everything went in. Create has let go
    /// of the package by then (`PackagerItemHandler.insertItem`), so it is gone, and what the
    /// handler wrote stays.
    Lost,
}

/// What the block behind the packager at `pos` makes of package `stack` holding `items`, when it
/// unpacks its own way (`UnpackingHandler.REGISTRY`): Create's mechanical crafter for a package
/// packed for one recipe, or an addon's registered block. None when it doesn't, or its callback
/// was dropped: the items then go in as into any block.
pub(super) fn unpack(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    stack: &ItemStack,
    items: &[ItemStack],
    simulate: bool,
) -> Option<Own> {
    let (at, side) = behind(lv, pos)?;
    let state = lv.block_state(at)?;
    let crafters = state.block() == states::key(Block::MechanicalCrafter);
    let block = state.block().id(&*lv.host)?.to_owned();
    let callback = callback_of(&block);
    if !crafters && callback.is_none() {
        return None;
    }
    let order = body::order(&*lv.host, stack)
        .and_then(|data| data.context)
        .map(context);
    if crafters {
        let pattern = order.as_ref()?.crafting_information()?;
        // Up to 0.2.8 gauges kept a grid without its empty slots, so its places say nothing.
        if pattern.len() < create_engine::package::SLOTS {
            return None;
        }
        let went = crafter::unpack_order(lv, at, items, pattern, simulate);
        return Some(if went { Own::Unpacked } else { Own::Refused });
    }
    let callback = callback?;
    let unpack = Unpack {
        level: lv.level,
        pos: at,
        state,
        side,
        items,
        order: order.as_ref(),
    };
    let host = &mut *lv.host;
    let went = if simulate {
        Role::Unpacking.call(&*block, "unpack", || callback(host, &unpack, true))
    } else {
        Role::Unpacking.commit(host, &*block, "unpack", |host| {
            callback(host, &unpack, false)
        })
    };
    Some(match (went?, simulate) {
        (true, _) => Own::Unpacked,
        (false, true) => Own::Refused,
        (false, false) => Own::Lost,
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Inv, arm_insert, automation, inv, new_box, parcel, with};
    use super::*;
    use crate::api::packages::register_unpacking;
    use crate::glue::trains::test_server::{TestServer, game_kinds, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::{
        BlockSide, Compound, Direction, HostTransaction as _, ItemResource, ModEntry,
        RegistrationContext, ServerHost, Tag,
    };
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU8, Ordering};

    const PACKAGER: &str = "create:packager[facing=east,linked=false,powered=false]";
    const POT: &str = "mymod:pot";
    const AT: [i32; 3] = [6, 64, 5];
    const BEHIND: [i32; 3] = [5, 64, 5];
    const CARROT: &str = "minecraft:carrot";
    const BOWL: &str = "minecraft:bowl";

    /// Each time the pot was asked: simulated, and what was in the package.
    static ASKED: Mutex<Vec<(bool, Vec<u32>)>> = Mutex::new(Vec::new());
    /// What the pot does: 0 takes all, 1 says no, 2 says no after it said yes, 3 panics after it
    /// said yes, 4 panics at once.
    static DOES: AtomicU8 = AtomicU8::new(0);

    fn pot(host: &mut dyn ServerHost, u: &Unpack<'_>, simulate: bool) -> bool {
        let counts = u.items.iter().map(ItemStack::count).collect();
        ASKED.lock().unwrap().push((simulate, counts));
        assert_eq!((u.pos, u.side), (BEHIND, Direction::East));
        assert_eq!(u.state.block().id(&*host), Some(POT));
        let does = DOES.load(Ordering::Relaxed);
        if simulate {
            assert_ne!(does, 4, "at once");
            return does != 1;
        }
        let served = u.order.and_then(OrderContext::crafting_information);
        let entity = host.block_entity(u.level, u.pos).unwrap();
        let mut data = Compound::new();
        data.insert("Items".into(), Tag::Int(u.items.len() as i32));
        data.insert(
            "Slots".into(),
            Tag::Int(served.map_or(0, <[_]>::len) as i32),
        );
        entity.merge_data(host, data).unwrap();
        assert_ne!(does, 3, "the lid is stuck");
        does == 0
    }

    #[derive(Default)]
    struct Addon;

    #[crate::platform::sunrise_mod]
    impl crate::platform::Hooks for Addon {
        fn register(&self, r: &mut dyn crate::platform::Registrar, _: &RegistrationContext) {
            r.block_key(POT);
            game_kinds(r, &[POT]);
            register_unpacking(POT, pot).unwrap();
        }
    }

    fn asked() -> Vec<(bool, Vec<u32>)> {
        std::mem::take(&mut *ASKED.lock().unwrap())
    }

    /// What the pot holds, and the slots its recipe named.
    fn holds(s: &mut TestServer) -> Option<(i32, i32)> {
        let data = s.entity_data.get(&BEHIND)?;
        let int = |key: &str| match data.get(&key.into()) {
            Some(Tag::Int(n)) => Some(*n),
            _ => None,
        };
        Some((int("Items")?, int("Slots")?))
    }

    /// A packager with a pot behind it, and a package of a carrot stack and a bowl.
    fn with_pot(test: &str, does: u8, f: impl FnOnce(&mut TestServer, ItemStack)) {
        isolated_assembly(&format!("glue::packages::unpacking::tests::{test}"), || {
            let (mut s, mut world) = TestServer::with_create_and_addon(
                &[(PACKAGER, 0), (POT, 0)],
                &[CARROT, BOWL],
                Some(ModEntry::new("mymod", Box::new(Addon))),
            );
            s.whole_transactions = true;
            let state = crate::glue::states::id(s.state(PACKAGER)).unwrap();
            world.block_loaded(0, AT, state);
            s.place(AT, PACKAGER);
            s.game_entity(BEHIND, POT, POT, Compound::new());
            DOES.store(does, Ordering::Relaxed);
            with_test_world(world, || {
                let contents = [Some(s.stack(CARROT, 12)), None, Some(s.stack(BOWL, 1))];
                let lv = s.level();
                crate::glue::world::note_level(lv.level, 0);
                let package = new_box(&lv, AT, &contents).unwrap();
                f(&mut s, package);
            });
        });
    }

    #[test]
    fn a_registered_block_unpacks_its_own_way() {
        with_pot(
            "a_registered_block_unpacks_its_own_way",
            0,
            |s, mut package| {
                // Looked at: nothing changes.
                assert!(arm_insert(&mut s.level(), AT, &package, true));
                assert_eq!(asked(), [(true, vec![12, 1])]);
                assert_eq!(holds(s), None);
                // It has no `ITEMS` capability and takes the package all the same.
                assert!(arm_insert(&mut s.level(), AT, &package, false));
                assert_eq!(asked(), [(true, vec![12, 1]), (false, vec![12, 1])]);
                assert_eq!(holds(s), Some((2, 0)));
                assert!(with(0, |pk| pk.packager(AT).animation_ticks > 0));
                assert!(s.dropped_stacks.is_empty());
                // The tray is still moving: the pot isn't asked.
                assert!(!arm_insert(&mut s.level(), AT, &package, false));
                assert!(asked().is_empty());

                // An order's one craft reaches it, slot by slot.
                with(0, |pk| pk.packager(AT).animation_ticks = 0);
                let pattern = vec![Some(s.stack(CARROT, 1)), None, Some(s.stack(BOWL, 1))];
                let order = create_engine::stock::OrderData {
                    order_id: 7,
                    link_index: 0,
                    final_link: true,
                    fragment_index: 0,
                    is_final: true,
                    context: Some(Order::single_recipe(pattern)),
                };
                body::set_order(&*s, &mut package, &order);
                let mut lv = s.level();
                let left = inv::insert(&mut lv, 0, &Inv::Packager(AT), parcel(package));
                assert!(left.is_none());
                assert_eq!(asked().len(), 2);
                assert_eq!(holds(s), Some((2, 3)), "the empty slot is there");
            },
        );
    }

    /// Other blocks' automation puts the package in with a transaction: unpacked once it is
    /// settled, not when it is called off.
    #[test]
    fn a_package_automation_puts_in_is_unpacked_once_settled() {
        let test = "a_package_automation_puts_in_is_unpacked_once_settled";
        with_pot(test, 0, |s, package| {
            let package = ItemResource::of(&package);
            for (settled, does) in [(false, 0), (true, 0), (true, 2)] {
                DOES.store(does, Ordering::Relaxed);
                with(0, |pk| pk.packager(AT).animation_ticks = 0);
                s.entity_data.insert(BEHIND, Compound::new());
                let level = s.level().level;
                let side = BlockSide {
                    level,
                    pos: AT,
                    side: None,
                };
                let items = automation::provide(side, 0).unwrap();
                let host: &mut dyn ServerHost = s;
                let _ = host.transaction(|host, tx| {
                    assert_eq!(items.insert(host, tx, &package, 1).ok(), Some(1));
                    if settled { Ok(()) } else { Err(()) }
                });
                // Settled, it is asked again and then told, as Java does in one go.
                let calls: Vec<bool> = asked().into_iter().map(|(simulate, _)| simulate).collect();
                let committed = usize::from(settled);
                assert_eq!(calls.iter().filter(|s| !**s).count(), committed);
                assert_eq!(calls.last(), Some(&!settled), "{calls:?}");
                let wrote = settled.then_some((2, 0));
                assert_eq!(holds(s), wrote, "settled {settled}, does {does}");
                assert!(s.dropped_stacks.is_empty());
            }
        });
    }

    /// What was put in before it in the same transfer filled the pot: the package drops.
    #[test]
    fn a_package_that_no_longer_fits_once_settled_drops() {
        let test = "a_package_that_no_longer_fits_once_settled_drops";
        with_pot(test, 1, |s, package| {
            assert!(super::super::no_longer_fits(
                &mut s.level(),
                0,
                AT,
                &package
            ));
            assert_eq!(asked(), [(true, vec![12, 1])]);
            automation::unpack(&mut s.level(), 0, AT, package.clone());
            assert_eq!(asked(), [(true, vec![12, 1])]);
            assert_eq!(s.dropped_stacks, std::slice::from_ref(&package));
        });
    }

    #[test]
    fn a_block_that_says_no_leaves_the_package() {
        with_pot(
            "a_block_that_says_no_leaves_the_package",
            1,
            |s, package| {
                assert!(!arm_insert(&mut s.level(), AT, &package, false));
                assert_eq!(asked(), [(true, vec![12, 1])]);
                assert_eq!(holds(s), None);
                assert!(s.dropped_stacks.is_empty());
                // An empty package unpacks without asking.
                let empty = new_box(&s.level(), AT, &[]).unwrap();
                assert!(arm_insert(&mut s.level(), AT, &empty, false));
                assert!(asked().is_empty());
            },
        );
    }

    #[test]
    fn a_block_that_changes_its_mind_loses_the_package() {
        with_pot(
            "a_block_that_changes_its_mind_loses_the_package",
            2,
            |s, package| {
                assert!(arm_insert(&mut s.level(), AT, &package, false));
                assert_eq!(asked().len(), 2);
                assert_eq!(holds(s), Some((2, 0)), "what it wrote stays");
                assert!(s.dropped_stacks.is_empty());
                assert!(!Role::Unpacking.dropped(POT));
                // The tray doesn't slide in, so the packager is free.
                assert!(with(0, |pk| pk.packager(AT).can_unwrap()));
            },
        );
    }

    #[test]
    fn a_block_that_panics_loses_nothing_and_unpacks_as_any_other() {
        with_pot(
            "a_block_that_panics_loses_nothing_and_unpacks_as_any_other",
            3,
            |s, package| {
                assert!(arm_insert(&mut s.level(), AT, &package, false));
                assert_eq!(asked().len(), 2);
                assert_eq!(holds(s), None, "what it wrote is undone");
                assert_eq!(s.dropped_stacks, std::slice::from_ref(&package));
                assert!(Role::Unpacking.dropped(POT));
                // Without its registration it is a block with no inventory.
                assert!(!arm_insert(&mut s.level(), AT, &package, false));
                assert!(asked().is_empty());
                // Registered again, it panics as it is only looked at: the package stays put.
                register_unpacking(POT, pot).unwrap();
                DOES.store(4, Ordering::Relaxed);
                assert!(!arm_insert(&mut s.level(), AT, &package, false));
                assert_eq!(asked(), [(true, vec![12, 1])]);
                assert_eq!(s.dropped_stacks.len(), 1);
            },
        );
    }

    const CRAFTER: &str = "create:mechanical_crafter[facing=west,pointing=up]";
    const BASIN: &str = "create:basin[facing=down]";

    /// A packager with `block` behind it, and a package of `contents`, packed for `pattern`.
    fn with_create_block(
        test: &str,
        block: &'static str,
        contents: &[(&'static str, u32)],
        f: impl FnOnce(&mut TestServer, ItemStack),
    ) {
        isolated_assembly(&format!("glue::packages::unpacking::tests::{test}"), || {
            let (mut s, mut world) =
                TestServer::with_create(&[(PACKAGER, 0), (block, 0)], &[CARROT, BOWL]);
            s.whole_transactions = true;
            let state = crate::glue::states::id(s.state(PACKAGER)).unwrap();
            world.block_loaded(0, AT, state);
            s.place(AT, PACKAGER);
            with_test_world(world, || {
                let contents: Vec<_> = contents
                    .iter()
                    .map(|&(id, n)| Some(s.stack(id, n)))
                    .collect();
                let lv = s.level();
                crate::glue::world::note_level(lv.level, 0);
                let package = new_box(&lv, AT, &contents).unwrap();
                f(&mut s, package);
            });
        });
    }

    /// `CrafterUnpackingHandler`: a package packed for one recipe goes where the recipe has each
    /// item; any other goes from the first crafter on.
    #[test]
    fn crafters_take_an_ordered_recipe_as_it_is_laid_out() {
        with_create_block(
            "crafters_take_an_ordered_recipe_as_it_is_laid_out",
            CRAFTER,
            &[(BOWL, 1), (CARROT, 1)],
            |s, plain| {
                // Three crafters over each other, joined.
                let column = [2, 1, 0].map(|y| [BEHIND[0], BEHIND[1] + y, BEHIND[2]]);
                for p in column {
                    s.container(p, CRAFTER, 1);
                    s.set_entity_kind(p, crate::glue::kinetics::kind().unwrap());
                }
                crate::glue::world::with_world(|w| {
                    let inputs = &mut w.dims[0].crafter_inputs;
                    create_engine::crafter_input::toggle(inputs, column[0], column[1]);
                    create_engine::crafter_input::toggle(inputs, column[1], column[2]);
                });
                let held = |s: &mut TestServer| {
                    let lv = s.level();
                    column.map(|p| {
                        lv.slot(p, 0)
                            .map(|i| i.item().id(&*lv.host).unwrap().to_owned())
                    })
                };
                let empty = |s: &mut TestServer| {
                    let clear = column.map(|p| (p, 0, None));
                    assert!(s.level().set_slots_at(&clear));
                    with(0, |pk| pk.packager(AT).animation_ticks = 0);
                };
                let [carrot, bowl] = [CARROT, BOWL].map(|id| Some(id.to_owned()));

                assert!(arm_insert(&mut s.level(), AT, &plain, false));
                assert_eq!(held(s), [bowl.clone(), carrot.clone(), None]);
                empty(s);

                let order = |pattern: Vec<Option<ItemStack>>| create_engine::stock::OrderData {
                    order_id: 7,
                    link_index: 0,
                    final_link: true,
                    fragment_index: 0,
                    is_final: true,
                    context: Some(Order::single_recipe(pattern)),
                };
                let mut package = plain.clone();
                // A grid saved without its empty slots (up to 0.2.8) fills the crafters in order.
                let short = vec![Some(s.stack(BOWL, 1)), Some(s.stack(CARROT, 1))];
                body::set_order(&*s, &mut package, &order(short));
                assert!(arm_insert(&mut s.level(), AT, &package, false));
                assert_eq!(held(s), [bowl.clone(), carrot.clone(), None]);
                empty(s);
                let mut laid = vec![Some(s.stack(CARROT, 1)), None, Some(s.stack(BOWL, 1))];
                laid.resize(create_engine::package::SLOTS, None);
                body::set_order(&*s, &mut package, &order(laid));
                assert!(arm_insert(&mut s.level(), AT, &package, true));
                assert_eq!(held(s), [None, None, None]);
                assert!(arm_insert(&mut s.level(), AT, &package, false));
                assert_eq!(held(s), [carrot.clone(), None, bowl.clone()]);
                assert!(with(0, |pk| pk.packager(AT).animation_ticks > 0));

                // The bowl's crafter is taken: nothing goes in, though the middle one is free.
                empty(s);
                let stack = s.stack(CARROT, 1);
                assert!(s.level().set_slots(column[2], &[(0, Some(stack))]));
                assert!(!arm_insert(&mut s.level(), AT, &package, false));
                assert_eq!(held(s), [None, None, carrot]);
                assert!(s.dropped_stacks.is_empty());
            },
        );
    }

    /// `BasinUnpackingHandler`: a basin takes several stacks of one item from a packager alone.
    #[test]
    fn a_basin_takes_a_package_of_several_stacks_of_one_item() {
        with_create_block(
            "a_basin_takes_a_package_of_several_stacks_of_one_item",
            BASIN,
            &[(CARROT, 64), (CARROT, 40)],
            |s, package| {
                s.container(BEHIND, BASIN, 18);
                let held = |s: &mut TestServer| {
                    let lv = s.level();
                    let count = |i| lv.slot(BEHIND, i).map_or(0, |s| s.count());
                    [0, 1, 2].map(count)
                };
                let started = s.stack(CARROT, 10);
                assert!(s.level().set_slots(BEHIND, &[(1, Some(started))]));
                assert!(arm_insert(&mut s.level(), AT, &package, true));
                assert_eq!(held(s), [0, 10, 0]);
                assert!(arm_insert(&mut s.level(), AT, &package, false));
                // Onto the stack that is there first, then into free slots.
                assert_eq!(held(s), [50, 64, 0]);
                assert!(s.dropped_stacks.is_empty());
                // Anyone else still finds one slot an item.
                let more = s.stack(CARROT, 1);
                let slots: Vec<_> = (0..18).map(|i| s.level().slot(BEHIND, i)).collect();
                assert!(!crate::glue::processing::basin::admits(&slots, 2, &more));
            },
        );
    }
}
