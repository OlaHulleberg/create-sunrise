//! A stack's size is its own (`ItemStack.getMaxStackSize`: its `max_stack_size` component, else
//! its item's): stone kept to 16 and potions raised to 16, in every machine.

use super::*;
use crate::glue::contraptions::actors::{self, Fill};
use crate::glue::processing::{basin, deployer, millstone, stacks};
use crate::glue::redstone::{analog::analog_level, detectors};
use crate::glue::trains::test_server::{TestServer, isolated_assembly};
use crate::glue::world::{note_level, with_test_world};
use crate::platform::serde_json::json;
use crate::platform::{
    Direction, HostTransaction as _, ItemResource, ItemStack, ResourceHandler as _,
};
use create_engine::belt::Item;
use create_engine::filter::Filter;

const STONE: &str = "minecraft:stone";
const POTION: &str = "minecraft:potion";
const GRAVEL: &str = "minecraft:gravel";
const DEPOT: &str = "create:depot";
const CHUTE: &str = "create:chute[facing=down,shape=normal,waterlogged=false]";
const EJECTOR: &str = "create:weighted_ejector[facing=east]";
const BASIN: &str = "create:basin[facing=down]";
const MILL: &str = "create:millstone";
const SAW: &str = "create:mechanical_saw[axis_along_first=false,facing=up,flipped=false]";
const DEPLOYER: &str = "create:deployer[axis_along_first=false,facing=north]";
const VAULT: &str = "create:item_vault[axis=x,large=false]";
const BELT: &str = "create:belt[casing=false,facing=east,part=start,slope=horizontal]";
const CRATE: &str = "create:creative_crate";
const BLOCKS: [(&str, u16); 10] = [
    (DEPOT, 0),
    (CHUTE, 0),
    (EJECTOR, 0),
    (BASIN, 0),
    (MILL, 0),
    (SAW, 0),
    (DEPLOYER, 0),
    (VAULT, 0),
    (BELT, 0),
    (CRATE, 0),
];
const AT: [i32; 3] = [4, 64, 4];

fn sized(name: &str, run: fn(&mut TestServer)) {
    let test = format!("glue::logistics::stack_size_tests::{name}");
    isolated_assembly(&test, || {
        let items = [STONE, POTION, GRAVEL];
        let (mut s, world) = TestServer::with_create(&BLOCKS, &items);
        let size = |n| crate::platform::Tag::Int(n);
        s.fake
            .registries
            .item_component(POTION, "minecraft:max_stack_size", size(1));
        with_test_world(world, || {
            note_level(s.level().level, 0);
            stacks::publish_test_items(&s, &items);
            s.whole_transactions = true;
            run(&mut s);
        });
    });
}

fn of_size(s: &TestServer, id: &str, count: u32, size: i32) -> ItemStack {
    let mut stack = s.stack(id, count);
    let own = [("minecraft:max_stack_size".into(), Tag::Int(size))];
    stack.set_components(Compound::from(own)).unwrap();
    stack
}

/// Forty stone and forty potions that stack to 16.
fn both(s: &TestServer) -> [ItemStack; 2] {
    [STONE, POTION].map(|id| of_size(s, id, 40, 16))
}

fn block(s: &mut TestServer, name: &str, slots: usize) {
    s.place(AT, name);
    let state = crate::glue::states::id(s.state(name)).unwrap();
    with_world(|w| w.apply_block_change(0, AT, 0, state, false));
    if slots > 0 {
        s.container(AT, name, slots);
        s.set_entity_kind(AT, crate::glue::kinetics::kind().unwrap());
    }
}

/// How many lie in each filled slot of the first `n`.
fn counts(s: &mut TestServer, n: usize) -> Vec<u32> {
    let slots = s.level().slots(AT, n).unwrap();
    slots.iter().flatten().map(ItemStack::count).collect()
}

fn by_arm(s: &mut TestServer, stack: &ItemStack) -> u32 {
    let key = items::key_of(s, stack);
    let count = stack.count() as u8;
    u32::from(count - arms::put_for_test(&mut s.level(), AT, &key, count))
}

#[test]
fn a_stack_s_name_tells_its_size() {
    sized("a_stack_s_name_tells_its_size", |s| {
        for stack in both(s) {
            assert_eq!(items::max_stack(s, &stack), 16);
            assert_eq!(items::stack_limit(s, &items::key_of(s, &stack)), 16);
        }
        for (id, size) in [(STONE, 64), (POTION, 1)] {
            let plain = s.stack(id, 1);
            assert_eq!(items::max_stack(s, &plain), size);
            assert_eq!(u32::from(items::stack_limit(s, id)), size);
        }
        // Raised past a slot's 64, and taken off the stack.
        let high = of_size(s, STONE, 1, 99);
        assert_eq!(
            (items::max_stack(s, &high), items::slot_limit(s, &high)),
            (99, 64)
        );
        let mut none = s.stack(STONE, 1);
        let off = (
            "!minecraft:max_stack_size".into(),
            Tag::Compound(Compound::new()),
        );
        none.set_components(Compound::from([off])).unwrap();
        assert_eq!(items::max_stack(s, &none), 1);
    });
}

#[test]
fn a_depot_and_a_chute() {
    sized("a_depot_and_a_chute", |s| {
        for stack in both(s) {
            for (name, slots) in [(DEPOT, create_engine::depot::SLOTS), (CHUTE, 1)] {
                block(s, name, slots);
                if name == DEPOT {
                    with_world(|w| w.dims[0].depots.insert(AT, None));
                }
                assert_eq!(by_arm(s, &stack), 16, "{name}");
                assert_eq!(counts(s, slots), [16], "{name}");
                s.place(AT, "minecraft:air");
                with_world(|w| w.dims[0].depots.clear());
            }
        }
    });
}

#[test]
fn a_stack_thrown_on_a_depot() {
    sized("a_stack_thrown_on_a_depot", |s| {
        for (id, size, stays) in [(STONE, 16, 16), (POTION, 16, 16), (STONE, 99, 64)] {
            block(s, DEPOT, create_engine::depot::SLOTS);
            with_world(|w| w.dims[0].depots.insert(AT, None));
            let mut thrown = Some(of_size(s, id, 64, size));
            item_landed(&mut s.level(), AT, [4.5, 64.8, 4.5], &mut thrown);
            assert_eq!(counts(s, create_engine::depot::SLOTS), [stays], "{id}");
            assert_eq!(thrown.map_or(0, |t| t.count()), 64 - stays, "{id}");
            s.place(AT, "minecraft:air");
            with_world(|w| w.dims[0].depots.clear());
        }
    });
}

/// `DepotBehaviour.insert` where stacks merge: one onto nothing, then up to the held one's size.
#[test]
fn an_ejector() {
    sized("an_ejector", |s| {
        for stack in both(s) {
            block(s, EJECTOR, create_engine::depot::SLOTS);
            let charged = create_engine::ejector::Ejector {
                state: create_engine::ejector::State::Charged,
                ..Default::default()
            };
            with_world(|w| w.dims[0].ejectors.insert(AT, charged));
            let some = |n| items::with_count(&stack, n).unwrap();
            assert_eq!(by_arm(s, &some(20)), 1);
            assert_eq!(by_arm(s, &some(16)), 0);
            assert_eq!(by_arm(s, &some(15)), 15);
            with_world(|w| w.dims[0].depot_incoming.clear());
            s.place(AT, "minecraft:air");
        }
    });
}

#[test]
fn a_handler_fills_its_slots() {
    sized("a_handler_fills_its_slots", |s| {
        for stack in both(s) {
            block(s, VAULT, create_engine::vault::SLOTS);
            with_world(|w| w.tick_vaults(0));
            let room = items::insert_room(&mut s.level(), AT, Direction::Up, &stack);
            assert_eq!(room, Some(40));
            let left = items::insert_item(&mut s.level(), AT, Direction::Up, stack.clone());
            assert_eq!(left, None);
            assert_eq!(counts(s, create_engine::vault::SLOTS), [16, 16, 8]);
            let mut lv = s.level();
            let handler = items::items_at(&mut lv, AT, None).unwrap();
            let r = ItemResource::of(&stack);
            assert_eq!(handler.capacity(&mut *lv.host, 5, Some(&r)), 16);
            let offers = items::offers(&mut *lv.host, &*handler, |_, _| true);
            assert_eq!(
                offers.iter().flatten().map(|o| o.2).collect::<Vec<_>>(),
                [16; 3]
            );
            s.place(AT, "minecraft:air");
        }
    });
}

/// A package emptied into an inventory (`packages::inv::insert_items`).
#[test]
fn an_unpacked_stack() {
    sized("an_unpacked_stack", |s| {
        for stack in both(s) {
            block(s, VAULT, create_engine::vault::SLOTS);
            with_world(|w| w.tick_vaults(0));
            let mut lv = s.level();
            let vault = items::items_at(&mut lv, AT, None).unwrap();
            let left = crate::glue::packages::insert_items(&mut lv, &vault, stack.clone());
            assert_eq!(left, None);
            assert_eq!(counts(s, create_engine::vault::SLOTS), [16, 16, 8]);
            s.place(AT, "minecraft:air");
        }
    });
}

#[test]
fn a_belt_takes_one_stack() {
    sized("a_belt_takes_one_stack", |s| {
        block(s, BELT, 0);
        let belt = create_engine::world::Belt {
            chain: vec![AT, [AT[0] + 1, AT[1], AT[2]]],
            segment: create_engine::belt::Segment {
                facing: Dir::East,
                slope: create_engine::belt::Slope::Horizontal,
                part: create_engine::belt::Part::Start,
            },
            items: create_engine::belt::Inventory::fresh(vec![]),
            passengers: Default::default(),
        };
        with_world(|w| {
            w.dims[0].belt_of.insert(AT, AT);
            w.dims[0].belts.insert(AT, belt);
        });
        for stack in both(s) {
            let key = items::key_of(s, &stack);
            let put = belt::from_above(&s.level(), AT, &key, 40, None).unwrap();
            assert_eq!(put.item.count, 16);
            assert_eq!(belt::slot_part(s, &Item::new(key, 40, 0, false)).count, 16);
        }
    });
}

#[test]
fn a_basin_and_a_millstone() {
    sized("a_basin_and_a_millstone", |s| {
        let recipe = |id| json!({"ingredients": [{"item": id}], "results": [{"id": GRAVEL}], "processing_time": 50});
        let recipes = [
            ("create:milling/stone", recipe(STONE)),
            ("create:milling/potion", recipe(POTION)),
        ];
        s.set_recipes("create:milling", &recipes);
        crate::glue::processing::Processing.tags_updated(s);
        for stack in both(s) {
            for (name, slots) in [(BASIN, create_engine::basin::SLOTS), (MILL, 10)] {
                block(s, name, slots);
                let mut left = Some(stack.clone());
                match name {
                    BASIN => basin::basin_take(&mut s.level(), AT, &mut left),
                    _ => {
                        with_world(|w| w.dims[0].millstones.insert(AT, Default::default()));
                        millstone::millstone_take(&mut s.level(), AT, &mut left);
                    }
                }
                assert_eq!(counts(s, slots), [16], "{name}");
                assert_eq!(left.map(|l| l.count()), Some(24), "{name}");
                s.place(AT, "minecraft:air");
            }
        }
    });
}

#[test]
fn a_saw_and_a_deployer() {
    sized("a_saw_and_a_deployer", |s| {
        for stack in both(s) {
            let key = items::key_of(s, &stack);
            let bulk = crate::glue::config::rules().bulk_cutting;
            let one = crate::glue::processing::saw::takes(s, &key, 40);
            assert_eq!(one, if bulk { 16 } else { 1 });
            block(s, DEPLOYER, 0);
            with_world(|w| w.dims[0].deployers.insert(AT, Default::default()));
            assert_eq!(deployer::hand_insert(&mut s.level(), AT, &stack, false), 16);
            assert_eq!(deployer::hand_insert(&mut s.level(), AT, &stack, false), 0);
            with_world(|w| w.dims[0].deployers.clear());
        }
    });
}

#[test]
fn a_loose_stack_past_its_size_is_split() {
    sized("a_loose_stack_past_its_size_is_split", |s| {
        for stack in both(s) {
            let left = stacks::Remainder::of(s, Some(stack));
            let past: Vec<u32> = left.past.iter().map(ItemStack::count).collect();
            assert_eq!((left.kept.unwrap().count(), past), (16, vec![16, 8]));
        }
    });
}

#[test]
fn a_moving_structure_s_slots() {
    sized("a_moving_structure_s_slots", |s| {
        for stack in both(s) {
            let key = [3, 64, 3];
            let before = vec![([1, 0, 0], vec![None; 3].into())];
            actors::set_carried_storage(0, key, before);
            let left = actors::store_except(&mut s.level(), key, stack.clone(), Fill::Stacked, &[]);
            assert_eq!(left, None);
            let held = actors::carried_storage(0, key).unwrap();
            let held: Vec<u32> = held[0].1.iter().flatten().map(ItemStack::count).collect();
            assert_eq!(held, [16, 16, 8]);
        }
    });
}

#[test]
fn a_comparator_and_a_threshold_switch() {
    sized("a_comparator_and_a_threshold_switch", |s| {
        for id in [STONE, POTION] {
            let full = of_size(s, id, 16, 16);
            block(s, VAULT, create_engine::vault::SLOTS);
            with_world(|w| w.tick_vaults(0));
            for slot in 0..create_engine::vault::SLOTS {
                s.put_slot(AT, slot, Some(full.clone()));
            }
            assert_eq!(analog_level(&mut s.level(), AT, |_| true), Some(15));
            let (seen, _) = detectors::switch_seen(&mut s.level(), AT);
            let slots = seen.inventory.unwrap().0;
            let sums = slots.iter().map(|s| (s.count, s.max_stack));
            let sums = sums.reduce(|a, b| (a.0 + b.0, a.1 + b.1));
            assert_eq!(sums, Some((320, 320)));
            s.place(AT, "minecraft:air");
        }
    });
}

#[test]
fn the_most_a_filter_s_amount_can_be() {
    sized("the_most_a_filter_s_amount_can_be", |s| {
        for id in [STONE, POTION] {
            let filter = filters::filter_of(s, &of_size(s, id, 1, 16));
            assert_eq!(amount::filter_max(s, Some(&filter)), 16);
            let (shown, max) = filter_shown(s, Some(&filter));
            assert_eq!((shown.as_str(), max), (id, 16));
            let data = Compound::from([
                (FILTER_SHOWN.into(), Tag::String(shown.as_str().into())),
                (FILTER_MAX.into(), Tag::Int(max as i32)),
            ]);
            assert_eq!(amount::shown_max(s, &data), 16);
        }
        let plain = Filter::from(STONE);
        assert_eq!(filter_shown(s, Some(&plain)), (STONE.to_owned(), 0));
    });
}

#[test]
fn a_creative_crate_gives_a_stack() {
    sized("a_creative_crate_gives_a_stack", |s| {
        for stack in both(s) {
            block(s, CRATE, 0);
            s.stand_entity(AT);
            s.set_entity_kind(AT, crate::glue::kinetics::kind().unwrap());
            let supply = filters::filter_of(s, &stack);
            crate::glue::decor::set_crate_supply(0, AT, Some(supply));
            let mut lv = s.level();
            let handler = items::items_at(&mut lv, AT, None).unwrap();
            let r = ItemResource::of(&stack);
            assert_eq!(handler.amount(&mut *lv.host, 0), 16);
            assert_eq!(handler.capacity(&mut *lv.host, 0, Some(&r)), 16);
        }
    });
}

/// A slot that holds more than its stack's size (an older save, a data pack that lowered it)
/// takes no more, and gives what it holds away without a loss.
#[test]
fn a_slot_past_its_size_loses_nothing() {
    sized("a_slot_past_its_size_loses_nothing", |s| {
        block(s, VAULT, create_engine::vault::SLOTS);
        with_world(|w| w.tick_vaults(0));
        let stack = of_size(s, STONE, 40, 16);
        s.put_slot(AT, 0, Some(stack.clone()));
        let more = items::with_count(&stack, 5).unwrap();
        assert_eq!(
            items::insert_item(&mut s.level(), AT, Direction::Up, more),
            None
        );
        assert_eq!(counts(s, create_engine::vault::SLOTS), [40, 5]);
        let mut out = 0;
        let mut lv = s.level();
        let handler = items::items_at(&mut lv, AT, None).unwrap();
        let r = ItemResource::of(&stack);
        for _ in 0..10 {
            let went = lv
                .host
                .transaction(|host, tx| handler.extract_at(host, tx, 0, &r, 16));
            out += went.unwrap_or(0);
        }
        let left: u32 = counts(s, create_engine::vault::SLOTS).iter().sum();
        assert_eq!(out + left, 45);
    });
}
