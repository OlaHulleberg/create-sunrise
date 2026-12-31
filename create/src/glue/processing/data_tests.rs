//! Items with data of their own (a name, wear, enchantments, a container's contents) in and out
//! of the machines, whole.

use super::basin::use_basin;
use super::crusher::{CrusherItems, crusher_put, crusher_turn};
use super::millstone::{millstone_turn, use_millstone};
use super::saw::{SawItems, load_saw, save_saws, saw_turn};
use super::{Processing, belt_input_sim, landing_take, persist, stacks};
use crate::glue::entity_data::Entities;
use crate::glue::logistics::items::{key_of, with_count};
use crate::glue::logistics::names::testing;
use crate::glue::subsystem::Subsystem as _;
use crate::glue::trains::test_server::{TestServer, isolated_assembly};
use crate::glue::world::{with_test_world, with_world};
use crate::platform::serde_json::json;
use crate::platform::{Compound, Hand, HostTransaction as _, ItemResource, ItemStack, Tag};
use crate::platform::{ResourceHandler as _, TransactionError, prelude::ServicesServerHost as _};
use create_engine::kinetics::Dir;
use create_engine::{Block, belt};

const SAW: &str = "create:mechanical_saw[axis_along_first=false,facing=up,flipped=false]";
const SAW_ASIDE: &str = "create:mechanical_saw[axis_along_first=false,facing=north,flipped=false]";
const BASIN: &str = "create:basin[facing=down]";
const MILL: &str = "create:millstone";
const CRUSHER: &str = "create:crushing_wheel_controller[facing=down,valid=true]";
const SAW_AT: [i32; 3] = [2, 64, 2];
const BASIN_AT: [i32; 3] = [5, 64, 2];
const MILL_AT: [i32; 3] = [8, 64, 2];
const CRUSHER_AT: [i32; 3] = [11, 64, 2];

const IRON: &str = "minecraft:iron_ingot";
const WHEAT: &str = "minecraft:wheat";
const FLOUR: &str = "create:wheat_flour";
const LOG: &str = "minecraft:oak_log";
const PLANKS: &str = "minecraft:oak_planks";
const PACKAGE: &str = "create:cardboard_package_12x12";
const EJECTOR: &str = "create:weighted_ejector[facing=north]";
const TUNNEL: &str = "create:brass_tunnel[axis=x,shape=straight]";
const PLAYER: u128 = 7;

/// A turning saw, a basin, a turning millstone and a running crushing wheel controller, with a
/// recipe for the wheat (Create makes the log's).
fn machines(name: &str, run: fn(&mut TestServer)) {
    isolated_assembly(&format!("glue::processing::data_tests::{name}"), || {
        let blocks = [(SAW, 0), (BASIN, 0), (MILL, 0), (CRUSHER, 0)];
        let more = [(SAW_ASIDE, 1), (EJECTOR, 0), (TUNNEL, 0)];
        let all: Vec<_> = blocks.iter().chain(&more).copied().collect();
        let items = [
            IRON,
            WHEAT,
            FLOUR,
            LOG,
            PLANKS,
            "minecraft:shulker_box",
            "minecraft:written_book",
            "minecraft:leather_chestplate",
            "create:cardboard_package_12x12",
        ];
        let (mut s, mut world) = TestServer::with_create(&all, &items);
        let at = [SAW_AT, BASIN_AT, MILL_AT, CRUSHER_AT];
        for ((name, _), pos) in blocks.iter().zip(at) {
            let state = crate::glue::states::id(s.state(name)).unwrap();
            world.block_loaded(0, pos, state);
        }
        with_test_world(world, || {
            let kind = crate::glue::kinetics::kind().unwrap();
            for ((name, _), pos) in blocks.iter().zip(at) {
                s.with_entity(pos, name, kind, Compound::new());
            }
            s.container(BASIN_AT, BASIN, create_engine::basin::SLOTS);
            s.container(MILL_AT, MILL, 10);
            s.whole_transactions = true;
            let mill = json!({"ingredients": [{"item": WHEAT}], "results": [{"id": FLOUR}], "processing_time": 50});
            s.set_recipes("create:milling", &[("create:milling/wheat", mill)]);
            Processing.tags_updated(&s);
            stacks::publish_test_items(&s, &items);
            with_world(|w| {
                for pos in [SAW_AT, MILL_AT] {
                    let mut saved = w.dims[0].kinetics.saved_state(pos).unwrap();
                    saved.speed = 128.0;
                    assert!(w.dims[0].kinetics.restore_state(pos, saved));
                }
                w.dims[0].millstones.entry(MILL_AT).or_default();
                w.set_crusher_speed(0, CRUSHER_AT, 2.0);
            });
            run(&mut s);
        });
    });
}

/// `count` of `id` named `name`.
fn named(s: &TestServer, id: &str, name: &str, count: u32) -> ItemStack {
    let mut stack = s.stack(id, count);
    let patch = Compound::from([("minecraft:custom_name".into(), Tag::String(name.into()))]);
    stack.set_components(patch).unwrap();
    stack
}

/// A worn, dyed and enchanted chestplate with long data, a shulker box of long books and a
/// named ingot.
fn with_data(s: &TestServer) -> Vec<ItemStack> {
    let mut worn = testing::stack(s, &testing::chestplate());
    worn.set_damage(7);
    vec![
        worn,
        testing::stack(s, &testing::shulker()),
        named(s, IRON, "Ingot", 1),
    ]
}

/// What the machine at `pos` leaves of `stack` landing on it.
fn land(s: &mut TestServer, pos: [i32; 3], stack: &ItemStack) -> Option<ItemStack> {
    let mut left = Some(stack.clone());
    landing_take(&mut s.level(), pos, pos.map(f64::from), &mut left);
    left
}

fn slots(s: &mut TestServer, pos: [i32; 3], n: usize) -> Vec<ItemStack> {
    let all = s.level().slots(pos, n).unwrap();
    all.into_iter().flatten().collect()
}

/// What the saw throws out within three seconds.
fn sawn(s: &mut TestServer) -> Vec<ItemStack> {
    s.dropped_stacks.clear();
    for _ in 0..60 {
        s.game_time += 1;
        saw_turn(&mut s.level(), SAW_AT);
    }
    std::mem::take(&mut s.dropped_stacks)
}

/// What the wheels throw out within ten seconds.
fn crushed(s: &mut TestServer) -> Vec<ItemStack> {
    s.dropped_stacks.clear();
    for _ in 0..200 {
        s.game_time += 1;
        crusher_turn(&mut s.level(), CRUSHER_AT);
    }
    std::mem::take(&mut s.dropped_stacks)
}

fn belt_item(s: &TestServer, stack: &ItemStack) -> belt::Item {
    let (name, progress) = stacks::name_of(s, stack);
    belt::Item {
        progress,
        ..belt::Item::new(name, stack.count() as u8, 0, false)
    }
}

/// `BasinBlock.updateEntityAfterFallOn`: `BasinInventory` takes any item, each kind by its
/// components too.
#[test]
fn a_basin_takes_what_lands_in_it_whole() {
    machines("a_basin_takes_what_lands_in_it_whole", |s| {
        let mut put = with_data(s);
        for stack in &put {
            assert_eq!(land(s, BASIN_AT, stack), None);
        }
        assert_eq!(slots(s, BASIN_AT, 9), put);
        // Plain ingots lie beside the named one, and more of the same name on it.
        assert_eq!(land(s, BASIN_AT, &s.stack(IRON, 5)), None);
        assert_eq!(land(s, BASIN_AT, &named(s, IRON, "Ingot", 63)), None);
        assert_eq!(
            land(s, BASIN_AT, &named(s, IRON, "Ingot", 2))
                .unwrap()
                .count(),
            2
        );
        put[2] = named(s, IRON, "Ingot", 64);
        put.push(s.stack(IRON, 5));
        assert_eq!(slots(s, BASIN_AT, 9), put);
    });
}

/// `MillstoneBlock.updateEntityAfterFallOn`, and one of the stack milled.
#[test]
fn a_millstone_takes_named_wheat_and_mills_it() {
    machines("a_millstone_takes_named_wheat_and_mills_it", |s| {
        assert!(land(s, MILL_AT, &named(s, IRON, "Ingot", 1)).is_some());
        assert_eq!(land(s, MILL_AT, &named(s, WHEAT, "Mine", 3)), None);
        assert_eq!(land(s, MILL_AT, &s.stack(WHEAT, 2)).unwrap().count(), 2);
        assert_eq!(slots(s, MILL_AT, 10), [named(s, WHEAT, "Mine", 3)]);
        for _ in 0..20 {
            millstone_turn(&mut s.level(), MILL_AT);
            if slots(s, MILL_AT, 10).len() > 1 {
                break;
            }
        }
        assert_eq!(
            slots(s, MILL_AT, 10),
            [named(s, WHEAT, "Mine", 2), s.stack(FLOUR, 1)]
        );
    });
}

/// `Inventory.placeItemBackInInventory`: what a player neither got nor threw, as when a mod
/// cancels the toss, stays in the basin and the millstone.
#[test]
fn a_cancelled_toss_leaves_the_rest_where_it_was() {
    machines("a_cancelled_toss_leaves_the_rest_where_it_was", |s| {
        s.join(PLAYER);
        s.act(PLAYER, None);
        let player = s.players().acting_player().unwrap();
        let logs = |s: &TestServer, n| s.stack(LOG, n);
        for cancelled in [true, false] {
            // Room for ten ingots.
            for slot in 0..36 {
                let full = if slot == 5 {
                    s.stack(IRON, 54)
                } else {
                    logs(s, 64)
                };
                player.set_inventory_slot(s, slot, Some(full)).unwrap();
            }
            let (iron, wheat) = (s.stack(IRON, 30), s.stack(WHEAT, 7));
            assert_eq!(land(s, BASIN_AT, &iron), None);
            assert_eq!(land(s, BASIN_AT, &wheat), None);
            assert_eq!(land(s, MILL_AT, &wheat), None);
            s.tosses_cancelled = cancelled;
            s.dropped.clear();
            assert!(use_basin(
                &mut s.level(),
                BASIN_AT,
                player,
                Hand::Main,
                None
            ));
            assert!(use_millstone(&mut s.level(), MILL_AT, player, None));
            let tossed: Vec<u32> = s.dropped.iter().map(|d| d.1).collect();
            if cancelled {
                assert_eq!(slots(s, BASIN_AT, 9), [s.stack(IRON, 20), wheat.clone()]);
                assert_eq!(slots(s, MILL_AT, 10), [wheat]);
                assert!(tossed.is_empty());
                for (pos, n) in [(BASIN_AT, 9), (MILL_AT, 10)] {
                    let none: Vec<_> = (0..n).map(|i| (i, None)).collect();
                    assert!(s.level().set_slots(pos, &none));
                }
            } else {
                assert!(slots(s, BASIN_AT, 9).is_empty() && slots(s, MILL_AT, 10).is_empty());
                assert_eq!(tossed, [20, 7, 7]);
            }
            let held = s.carried(PLAYER);
            let iron = held.iter().filter(|(id, _)| id == IRON).map(|(_, n)| n);
            assert_eq!(iron.sum::<u32>(), 64);
        }
    });
}

/// `FluidHelper.tryEmptyItemIntoBE`: a hand holds one stack, so what is over of the last item's
/// leftover goes to the inventory.
#[test]
fn the_last_item_s_leftover_of_more_than_one_stack_is_all_kept() {
    machines(
        "the_last_item_s_leftover_of_more_than_one_stack_is_all_kept",
        |s| {
            s.join(PLAYER);
            let log = s.stack(LOG, 1);
            s.act(PLAYER, Some(&log));
            let player = s.players().acting_player().unwrap();
            let left = crate::glue::logistics::items::with_count(&log, 70);
            assert!(crate::glue::items::replace_held(
                s,
                player,
                Hand::Main,
                left
            ));
            let logs = |n| (LOG.to_owned(), n);
            assert_eq!(s.carried(PLAYER), [logs(64), logs(6)]);
            assert!(crate::glue::items::replace_held(
                s,
                player,
                Hand::Main,
                None
            ));
            assert_eq!(s.carried(PLAYER), [logs(6)]);
        },
    );
}

/// A stack with nowhere to go back to falls where the player stands when they can't throw it.
#[test]
fn a_cancelled_toss_of_a_taken_stack_falls_at_the_player() {
    machines(
        "a_cancelled_toss_of_a_taken_stack_falls_at_the_player",
        |s| {
            s.join(PLAYER);
            s.act(PLAYER, None);
            let player = s.players().acting_player().unwrap();
            for slot in 0..36 {
                let full = s.stack(LOG, 64);
                player.set_inventory_slot(s, slot, Some(full)).unwrap();
            }
            s.tosses_cancelled = true;
            s.item_entities = Some(Vec::new());
            let iron = s.stack(IRON, 30);
            crate::glue::items::give_back(s, player, iron.clone());
            assert_eq!(s.dropped_stacks, [iron]);
        },
    );
}

/// `SawBlockEntity.insertItem`: one item, thrown out as it was when nothing cuts it.
#[test]
fn a_saw_takes_what_lands_on_it_and_throws_it_out_whole() {
    machines(
        "a_saw_takes_what_lands_on_it_and_throws_it_out_whole",
        |s| {
            for stack in with_data(s) {
                assert_eq!(land(s, SAW_AT, &stack), None);
                assert_eq!(sawn(s), [stack]);
            }
            let logs = named(s, LOG, "Mine", 3);
            assert_eq!(land(s, SAW_AT, &logs), with_count(&logs, 2));
            assert_eq!(sawn(s), [s.stack(PLANKS, 6)]);
        },
    );
}

/// `SawBlockEntity.applyRecipe`: a package is cut open.
#[test]
fn a_saw_opens_a_package() {
    machines("a_saw_opens_a_package", |s| {
        let inside = [
            Some(named(s, IRON, "Ingot", 3)),
            Some(s.stack(IRON, 40)),
            None,
            Some(s.stack(IRON, 30)),
        ];
        let mut package = s.stack(PACKAGE, 1);
        crate::glue::packages::body::set_contents(s, &mut package, &inside);
        assert_eq!(land(s, SAW_AT, &package), None);
        assert_eq!(
            sawn(s),
            [
                named(s, IRON, "Ingot", 3),
                s.stack(IRON, 64),
                s.stack(IRON, 6)
            ]
        );
    });
}

/// The saw's and the controller's `ProcessingInventory` as saved, carried on a moving structure
/// and dropped with the block.
#[test]
fn saws_and_wheels_keep_items_with_data() {
    machines("saws_and_wheels_keep_items_with_data", |s| {
        for stack in with_data(s) {
            // Through the handlers, as a hopper puts them in.
            let one = ItemResource::of(&stack);
            let saw = SawItems {
                dimension: "minecraft:overworld".into(),
                dim: 0,
                pos: SAW_AT,
            };
            let crusher = CrusherItems {
                dim: 0,
                pos: CRUSHER_AT,
            };
            let took = s.transaction(|host, tx| {
                Ok::<_, TransactionError<_>>([
                    saw.insert_at(host, tx, 0, &one, 1)?,
                    crusher.insert_at(host, tx, 0, &one, 1)?,
                ])
            });
            assert_eq!(took.unwrap(), [1, 1]);
            assert_eq!(saw.resource(s, 0), Some(one.clone()));
            assert_eq!(crusher.resource(s, 0), Some(one.clone()));

            let mut saved = Entities::default();
            save_saws(0, [0, 0], &mut saved);
            persist::save_entities(0, [0, 0], &mut saved);
            // The game's own encoding, whose strings end at 65,535 bytes.
            let written = |pos| testing::written(&saved[&pos]);
            let (at_saw, at_crusher) = (written(SAW_AT), written(CRUSHER_AT));
            with_world(|w| {
                w.dims[0].saws.clear();
                w.dims[0].crushers.get_mut(&CRUSHER_AT).unwrap().0 = Default::default();
            });
            load_saw(0, SAW_AT, &at_saw);
            persist::load_entity(0, CRUSHER_AT, Block::CrushingWheelController, &at_crusher);
            assert_eq!(saw.resource(s, 0), Some(one.clone()));
            assert_eq!(crusher.resource(s, 0), Some(one.clone()));

            let mut carried = Compound::new();
            super::carried::carry_out(&s.level(), SAW_AT, Block::MechanicalSaw, &mut carried);
            assert_eq!(saw.resource(s, 0), None);
            let carried = testing::written(&carried);
            super::carried::carry_in(
                &s.level(),
                SAW_AT,
                Block::MechanicalSaw,
                &carried,
                create_engine::contraption::Transform::NONE,
            );
            assert_eq!(sawn(s), std::slice::from_ref(&stack));

            // `ItemHelper.dropContents`, which has no host to ask.
            let held = with_world(|w| w.dims[0].crushers[&CRUSHER_AT].0.slots.clone()).unwrap();
            let (key, n) = &held[0];
            assert_eq!(
                stacks::known_stack(key, u32::from(*n)).as_ref(),
                Some(&stack)
            );
            // Nothing crushes it: gone, as in Create.
            assert_eq!(crushed(s), []);
        }
        let wheat = key_of(s, &named(s, WHEAT, "Mine", 2));
        assert!(crusher_put(&mut s.level(), CRUSHER_AT, &wheat, 2));
        assert_eq!(crushed(s), [s.stack(FLOUR, 2)]);
    });
}

/// `DirectBeltInputBehaviour.handleInsertion` of the machines at a belt's end.
#[test]
fn a_belt_hands_items_with_data_to_the_machines() {
    machines("a_belt_hands_items_with_data_to_the_machines", |s| {
        let ingots = named(s, IRON, "Ingot", 3);
        let wheat = named(s, WHEAT, "Mine", 3);
        for (pos, stack, left) in [
            (BASIN_AT, &ingots, 0),
            (MILL_AT, &ingots, 3),
            (MILL_AT, &wheat, 0),
            (SAW_AT, &ingots, 2),
            (CRUSHER_AT, &wheat, 0),
        ] {
            let item = belt_item(s, stack);
            for simulate in [true, false] {
                let n = belt_input_sim(&mut s.level(), pos, Dir::East, &item, simulate);
                assert_eq!(n, Some(left), "{pos:?} {simulate}");
            }
        }
        assert_eq!(slots(s, BASIN_AT, 9), std::slice::from_ref(&ingots));
        assert_eq!(slots(s, MILL_AT, 1), [wheat]);
        assert_eq!(sawn(s), [with_count(&ingots, 1).unwrap()]);
        assert_eq!(crushed(s), [s.stack(FLOUR, 3)]);
        // Plain ones beside the named, not on them.
        let plain = belt_item(s, &s.stack(IRON, 4));
        let left = belt_input_sim(&mut s.level(), BASIN_AT, Dir::East, &plain, false);
        assert_eq!(left, Some(0));
        assert_eq!(slots(s, BASIN_AT, 9), [ingots, s.stack(IRON, 4)]);
    });
}

/// The arm's points (`ArmInteractionPoint.insert`) give the wheels and the saw the whole stack.
#[test]
fn an_arm_hands_items_with_data_to_the_machines() {
    machines("an_arm_hands_items_with_data_to_the_machines", |s| {
        let wheat = named(s, WHEAT, "Mine", 3);
        let ingots = named(s, IRON, "Ingot", 3);
        for (pos, stack, left) in [
            (BASIN_AT, &ingots, 0),
            (MILL_AT, &ingots, 3),
            (MILL_AT, &wheat, 0),
            (SAW_AT, &ingots, 2),
        ] {
            let key = key_of(s, stack);
            let n = crate::glue::logistics::arms::put_for_test(&mut s.level(), pos, &key, 3);
            assert_eq!(n, left, "{pos:?}");
        }
        assert_eq!(slots(s, BASIN_AT, 9), std::slice::from_ref(&ingots));
        assert_eq!(slots(s, MILL_AT, 1), [wheat]);
        assert_eq!(sawn(s), [with_count(&ingots, 1).unwrap()]);
    });
}

/// A sequenced assembly's progress on a named item, through a saw that is saved and carried.
#[test]
fn a_saw_keeps_a_named_item_s_progress() {
    machines("a_saw_keeps_a_named_item_s_progress", |s| {
        let mut part = named(s, IRON, "Ingot", 1);
        let plain = s.stack(IRON, 1);
        stacks::set_sequenced_progress(&mut part, "test:assembly", 2, 0.0);
        for stack in [part, plain] {
            assert_eq!(land(s, SAW_AT, &stack), None);
            let mut saved = Entities::default();
            save_saws(0, [0, 0], &mut saved);
            with_world(|w| w.dims[0].saws.clear());
            load_saw(0, SAW_AT, &testing::written(&saved[&SAW_AT]));
            let mut carried = Compound::new();
            super::carried::carry_out(&s.level(), SAW_AT, Block::MechanicalSaw, &mut carried);
            let turn = create_engine::contraption::Transform::NONE;
            super::carried::carry_in(&s.level(), SAW_AT, Block::MechanicalSaw, &carried, turn);
            assert_eq!(sawn(s), [stack]);
        }
    });
}

/// `count` of `id`, named, partway through a sequenced assembly.
fn partway(s: &TestServer, id: &str, name: &str, count: u32) -> ItemStack {
    let mut stack = named(s, id, name, count);
    stacks::set_sequenced_progress(&mut stack, "test:assembly", 2, 0.0);
    stack
}

/// `slots` as the saw at `SAW_AT` holds its results.
fn fill_saw(s: &TestServer, slots: &[ItemStack]) {
    let slots = slots.iter().map(|stack| {
        let (item, progress) = stacks::name_of(s, stack);
        create_engine::processing::Stack {
            item: item.into(),
            count: stack.count() as u8,
            progress,
        }
    });
    let saw = create_engine::saw::Saw {
        slots: slots.collect(),
        applied: true,
        remaining: 5.0,
        index: 3,
        ..Default::default()
    };
    with_world(|w| w.dims[0].saws.insert(SAW_AT, saw));
}

/// A saw that can't let its item out asks for its room each tick: that neither copies nor reads the
/// item's components, megabytes of them for a box of books.
#[test]
fn a_blocked_saw_leaves_a_big_item_alone() {
    machines("a_blocked_saw_leaves_a_big_item_alone", |s| {
        let next = [SAW_AT[0] + 1, SAW_AT[1], SAW_AT[2]];
        let basin = crate::glue::states::id(s.state(BASIN)).unwrap();
        with_world(|w| w.block_loaded(0, next, basin));
        let kind = crate::glue::kinetics::kind().unwrap();
        s.with_entity(next, BASIN, kind, Compound::new());
        s.container(next, BASIN, create_engine::basin::SLOTS);
        let big = testing::stack(s, &testing::shulker());
        let full: Vec<_> = (0..9).map(|i| (i, Some(s.stack(LOG, 64)))).collect();
        assert!(s.level().set_slots(next, &full));
        fill_saw(s, std::slice::from_ref(&big));
        let name = || with_world(|w| w.dims[0].saws.get(&SAW_AT).map(|s| s.slots[0].item.clone()));
        let held = name().flatten().unwrap();
        let same = || held.shares(&name().flatten().unwrap());
        assert_eq!(sawn(s), []);
        assert!(same());
        assert_eq!(testing::read(), 0);

        // Beside boxes like it, which take no more: read once, whatever the ticks.
        let mut alike: Vec<_> = (0..9).map(|i| (i, None)).collect();
        alike[0].1 = with_count(&big, 64);
        assert!(s.level().set_slots(next, &alike));
        assert_eq!(sawn(s), []);
        assert!(same());
        assert_eq!(testing::read(), 1);

        let logs = s.stack(LOG, 64);
        assert!(s.level().set_slots(next, &[(0, Some(logs))]));
        assert_eq!(sawn(s), []);
        assert!(name().flatten().is_none());
        assert_eq!(slots(s, next, 9), [s.stack(LOG, 64), big]);
    });
}

/// `SawBlockEntity.destroy`, by the game's side effects of the removal and when a moving
/// structure lands on the saw: each stack as it was, its progress on it.
#[test]
fn a_removed_saw_drops_its_items_with_their_progress() {
    machines("a_removed_saw_drops_its_items_with_their_progress", |s| {
        let held = [
            partway(s, IRON, "Ingot", 1),
            partway(s, IRON, "Ingot", 2),
            s.stack(IRON, 3),
        ];
        let old = s.level().block(SAW_AT);
        let remove = |s: &mut TestServer| {
            fill_saw(s, &held);
            with_world(|w| w.apply_block_change(0, SAW_AT, old, 0, false));
        };
        remove(s);
        let state = s.state(SAW);
        let Some(super::Spill::Slots(slots)) = super::machine_spill(state, Some(0), SAW_AT) else {
            panic!("no drops");
        };
        let fell: Vec<_> = slots
            .iter()
            .flatten()
            .map(|s| stacks::whole(s, stacks::known_stack))
            .collect();
        assert_eq!(fell, held.clone().map(Some));

        with_world(|w| w.apply_block_change(0, SAW_AT, 0, old, false));
        remove(s);
        s.dropped_stacks.clear();
        Processing.broken_for_landing(&mut s.level(), SAW_AT, old);
        assert_eq!(s.dropped_stacks, held);
    });
}

/// What player `PLAYER` answers for a click with `hand` on the block at `pos`.
fn click(s: &mut TestServer, pos: [i32; 3], hand: Hand, stack: Option<&ItemStack>) -> Option<bool> {
    let click = crate::platform::__private::parts_installation::block_click(
        crate::platform::LogicalSide::Server,
        crate::platform::LevelDimension::Overworld,
        pos,
        crate::platform::BlockHit::new(
            [0, 1, 2].map(|i| f64::from(pos[i]) + [0.5, 1.0, 0.5][i]),
            [0, 1, 0],
            false,
        ),
        hand,
        stack,
        (PLAYER, 0),
    );
    super::clicked(&mut s.level(), &click).map(|(_, used)| used)
}

fn has(s: &TestServer) -> Vec<ItemStack> {
    let slots = &s.fake.players.get(PLAYER).unwrap().slots;
    let mut slots: Vec<_> = slots.iter().collect();
    slots.sort_by_key(|(slot, _)| **slot);
    slots.into_iter().map(|(_, stack)| stack.clone()).collect()
}

/// `SawBlock.useItemOn`: an empty hand takes all a saw facing up holds.
#[test]
fn an_empty_hand_empties_a_saw() {
    machines("an_empty_hand_empties_a_saw", |s| {
        s.join(PLAYER);
        let held = [
            partway(s, IRON, "Ingot", 2),
            named(s, LOG, "Mine", 64),
            s.stack(PLANKS, 6),
        ];
        let kept = || with_world(|w| w.dims[0].saws.get(&SAW_AT).map(|s| s.slots.len())).flatten();
        fill_saw(s, &held);
        // A full hand, and a saw on its side, keep it.
        let log = s.stack(LOG, 1);
        s.act(PLAYER, Some(&log));
        assert_eq!(click(s, SAW_AT, Hand::Main, Some(&log)), Some(false));
        s.act(PLAYER, None);
        s.place(SAW_AT, SAW_ASIDE);
        assert_eq!(click(s, SAW_AT, Hand::Main, None), Some(false));
        s.place(SAW_AT, SAW);
        assert_eq!(kept(), Some(3));

        assert_eq!(click(s, SAW_AT, Hand::Main, None), Some(true));
        assert_eq!(kept(), None);
        assert_eq!(has(s), held);
        // Its next cut goes on from the recipe it was at.
        let mut saved = Entities::default();
        save_saws(0, [0, 0], &mut saved);
        assert_eq!(
            saved[&SAW_AT].get(&"RecipeIndex".into()),
            Some(&Tag::Int(3))
        );
        // An empty saw takes the click as well, and gives nothing twice.
        assert_eq!(click(s, SAW_AT, Hand::Main, None), Some(true));
        assert_eq!(has(s), held);

        // A sword in the main hand passes; the empty off hand after it takes the stacks.
        s.empty(PLAYER);
        s.act(PLAYER, Some(&log));
        fill_saw(s, &held);
        assert_eq!(click(s, SAW_AT, Hand::Main, Some(&log)), Some(false));
        assert_eq!(click(s, SAW_AT, Hand::Off, None), Some(true));
        assert_eq!((has(s).len(), kept()), (4, None));
    });
}

/// `Inventory.placeItemBackInInventory`: what has no room falls at the player, in creative too.
#[test]
fn a_full_inventory_leaves_the_rest_of_a_saw_on_the_ground() {
    use crate::platform::GameMode;
    use crate::platform::prelude::ServicesServerHost as _;
    machines(
        "a_full_inventory_leaves_the_rest_of_a_saw_on_the_ground",
        |s| {
            s.join(PLAYER);
            for mode in [GameMode::Survival, GameMode::Creative] {
                s.empty(PLAYER);
                s.act(PLAYER, None);
                s.set_game_mode(PLAYER, mode);
                let player = s.players().acting_player().unwrap();
                // The hand is empty, and one stack of planks has room for four.
                for slot in 1..36 {
                    let stack = match slot {
                        9 => s.stack(PLANKS, 60),
                        _ => s.stack(LOG, 64),
                    };
                    player.set_inventory_slot(s, slot, Some(stack)).unwrap();
                }
                fill_saw(
                    s,
                    &[
                        s.stack(PLANKS, 6),
                        s.stack(IRON, 5),
                        s.stack(IRON, 60),
                        s.stack(WHEAT, 1),
                    ],
                );
                s.dropped.clear();
                assert_eq!(click(s, SAW_AT, Hand::Main, None), Some(true));
                let count = |id: &str| -> u32 {
                    s.carried(PLAYER)
                        .iter()
                        .filter(|(i, _)| i == id)
                        .map(|(_, n)| n)
                        .sum()
                };
                let got = (count(PLANKS), count(IRON), count(WHEAT));
                // Two planks take the free slot, so no ingot finds one.
                assert_eq!(got, (66, 0, 0), "{mode:?}");
                let fell: Vec<u32> = s.dropped.iter().map(|d| d.1).collect();
                assert_eq!(fell, [5, 60, 1], "{mode:?}");
            }
        },
    );
}

/// `BasinBlock.useItemOn` looks at the hand it is asked for; a sneaking player's full hand uses no
/// block.
#[test]
fn an_empty_off_hand_empties_a_basin() {
    machines("an_empty_off_hand_empties_a_basin", |s| {
        s.join(PLAYER);
        let log = s.stack(LOG, 1);
        s.act(PLAYER, Some(&log));
        let ingots = named(s, IRON, "Ingot", 3);
        assert_eq!(land(s, BASIN_AT, &ingots), None);
        s.sneaking = true;
        for hand in [Hand::Main, Hand::Off] {
            let stack = (hand == Hand::Main).then_some(&log);
            assert_eq!(click(s, BASIN_AT, hand, stack), Some(false), "{hand:?}");
        }
        s.sneaking = false;
        assert_eq!(click(s, BASIN_AT, Hand::Off, None), Some(true));
        assert_eq!(slots(s, BASIN_AT, 9), []);
        assert_eq!(has(s), [log, ingots]);
    });
}

/// A belt's end keeps an item's progress beside it; a drain, an ejector and the wheels keep it on
/// the item, whether the machine is empty or merges onto its stack.
#[test]
fn a_belt_hands_on_an_item_with_its_progress() {
    machines("a_belt_hands_on_an_item_with_its_progress", |s| {
        use crate::glue::logistics::handle_insertion;
        let part = partway(s, IRON, "Ingot", 1);
        let (name, progress) = stacks::name_of(s, &part);
        assert!(progress.is_some());
        let item = belt::Item {
            progress,
            ..belt::Item::new(&name, 1, 0, false)
        };
        let key = key_of(s, &part);

        let drain = [20, 64, 2];
        with_world(|w| w.dims[0].drains.insert(drain, Default::default()));
        let left = handle_insertion(&mut s.level(), drain, Dir::East, &item, true, false);
        assert_eq!(left, Some(0));
        let held = with_world(|w| w.dims[0].drains[&drain].held.clone()).flatten();
        assert_eq!(held.unwrap().item, key);

        let ejector = [23, 64, 2];
        s.container(ejector, EJECTOR, create_engine::depot::SLOTS);
        with_world(|w| {
            w.dims[0].depots.insert(ejector, None);
            let e = create_engine::ejector::Ejector {
                max_stack: 5,
                state: create_engine::ejector::State::Charged,
                ..Default::default()
            };
            w.dims[0].ejectors.insert(ejector, e);
        });
        for _ in 0..2 {
            let left = handle_insertion(&mut s.level(), ejector, Dir::East, &item, true, false);
            assert_eq!(left, Some(0));
        }
        assert_eq!(slots(s, ejector, 1), [part]);
        let incoming = with_world(|w| w.depot_incoming(0, ejector).to_vec()).unwrap();
        assert_eq!(incoming.len(), 1);
        assert_eq!(incoming[0].item, key);

        assert_eq!(
            belt_input_sim(&mut s.level(), CRUSHER_AT, Dir::East, &item, false),
            Some(0)
        );
        let slots = with_world(|w| w.dims[0].crushers[&CRUSHER_AT].0.slots.clone()).unwrap();
        assert_eq!(slots, [(key, 1)]);
    });
}

/// A brass tunnel's stack taken by hand before the game's slot had it.
#[test]
fn a_brass_tunnel_gives_its_stack_with_its_progress() {
    machines("a_brass_tunnel_gives_its_stack_with_its_progress", |s| {
        s.join(PLAYER);
        s.act(PLAYER, None);
        let part = partway(s, IRON, "Ingot", 1);
        let (name, stack_progress) = stacks::name_of(s, &part);
        let at = [26, 64, 2];
        s.container(at, TUNNEL, 1);
        let brass = create_engine::tunnel::Brass {
            stack: Some((name, 1)),
            stack_progress,
            ..Default::default()
        };
        with_world(|w| w.dims[0].brass.insert(at, brass));
        assert!(crate::glue::logistics::tunnel::grab_stacks(
            &mut s.level(),
            at,
            PLAYER
        ));
        assert_eq!(has(s), [part]);
    });
}

/// What versions before stacks were kept whole saved: ids.
#[test]
fn older_saves_of_saws_and_wheels_still_read() {
    machines("older_saves_of_saws_and_wheels_still_read", |s| {
        let item = Compound::from([
            ("id".into(), Tag::String(LOG.into())),
            ("count".into(), Tag::Int(1)),
        ]);
        let carried = Compound::from([
            ("SawItems".into(), Tag::List(vec![Tag::Compound(item)])),
            (
                "SawState".into(),
                Tag::IntArray(vec![20f32.to_bits() as i32, 0, 0]),
            ),
        ]);
        let turn = create_engine::contraption::Transform::NONE;
        super::carried::carry_in(&s.level(), SAW_AT, Block::MechanicalSaw, &carried, turn);
        assert_eq!(sawn(s), [s.stack(PLANKS, 6)]);

        let item = Compound::from([
            ("id".into(), Tag::String(WHEAT.into())),
            ("count".into(), Tag::Int(2)),
        ]);
        let state = Compound::from([
            ("Remaining".into(), Tag::Float(50f32.to_bits())),
            ("Applied".into(), Tag::Byte(0)),
            ("Items".into(), Tag::List(vec![Tag::Compound(item)])),
        ]);
        let saved = Compound::from([("CrusherState".into(), Tag::Compound(state))]);
        persist::load_entity(0, CRUSHER_AT, Block::CrushingWheelController, &saved);
        assert_eq!(crushed(s), [s.stack(FLOUR, 2)]);
    });
}

/// `CrushingWheelControllerBlockEntity.tick`: an item the wheels take is gone from them, so its
/// clients are told what they crush.
#[test]
fn wheels_let_go_of_the_item_they_take() {
    machines("wheels_let_go_of_the_item_they_take", |s| {
        use crate::platform::prelude::EntitiesHost as _;
        let id = 7500;
        s.fake.level.entity(id, "minecraft:item");
        let entity = s.fake.entity(id).unwrap();
        let wheat = s.stack(WHEAT, 64);
        s.loose_items.push((entity, [11.5, 64.2, 2.5], wheat));
        with_world(|w| w.dims[0].crushers.get_mut(&CRUSHER_AT).unwrap().0.entity = Some(id));
        crusher_turn(&mut s.level(), CRUSHER_AT);
        let c = with_world(|w| w.dims[0].crushers[&CRUSHER_AT].0.clone()).unwrap();
        assert_eq!(c.slots, [(WHEAT.to_owned(), 64)]);
        assert_eq!(c.entity, None);
    });
}

const PRESS: &str = "create:mechanical_press[facing=north]";
const DEPLOYER: &str = "create:deployer[axis_along_first=false,facing=down]";
const BURNER: &str = "create:blaze_burner[blaze=smouldering,facing=north]";
const BELT_AT: [i32; 3] = [2, 64, 6];
const OVER: [i32; 3] = [2, 66, 6];
const COAL: &str = "minecraft:coal";
const POTION: &str = "minecraft:potion";
const PAPER: &str = "create:sand_paper";

/// The block `over` at `OVER`, turning, with recipes that make flour of an ingot and of a potion.
fn over_a_belt(name: &str, over: &'static str, run: fn(&mut TestServer)) {
    isolated_assembly(&format!("glue::processing::data_tests::{name}"), || {
        let items = [IRON, FLOUR, COAL, POTION, PAPER];
        let (mut s, mut world) = TestServer::with_create(&[(over, 0), ("create:depot", 0)], &items);
        let state = crate::glue::states::id(s.state(over)).unwrap();
        world.block_loaded(0, OVER, state);
        with_test_world(world, || {
            let kind = crate::glue::kinetics::kind().unwrap();
            s.with_entity(OVER, over, kind, Compound::new());
            s.whole_transactions = true;
            stacks::publish_test_items(&s, &items);
            let output = create_engine::processing::Output {
                item: FLOUR.to_owned(),
                count: 1,
                chance: 1.0,
            };
            let book = || {
                let recipes = [IRON, POTION].map(|item| create_engine::processing::Recipe {
                    id: format!("test:{item}"),
                    ingredients: vec![vec![item.to_owned()]],
                    results: vec![output.clone()],
                    time: 0,
                });
                create_engine::processing::Book::new(recipes.into())
            };
            super::recipes::set_test_recipes(super::recipes::Recipes {
                pressing: book(),
                polishing: book(),
                ..Default::default()
            });
            with_world(|w| {
                if let Some(mut saved) = w.dims[0].kinetics.saved_state(OVER) {
                    saved.speed = 128.0;
                    assert!(w.dims[0].kinetics.restore_state(OVER, saved));
                }
            });
            run(&mut s);
        });
    });
}

/// Three named ingots, and a potion of swiftness.
fn for_a_belt(s: &TestServer) -> [ItemStack; 2] {
    let key = create_engine::tank::potion_item(POTION, "minecraft:swiftness");
    let potion = crate::glue::logistics::items::stack_of(s, &key, 1).unwrap();
    [named(s, IRON, "Ingot", 3), potion]
}

/// What a machine made of one of `stack` on a belt, the rest as it was.
fn made(s: &mut TestServer, stack: &ItemStack, process: Option<belt::Process>) {
    let Some(belt::Process::Convert { held, outputs }) = process else {
        panic!("{process:?} for {stack:?}");
    };
    let lv = s.level();
    let back = |i: &belt::Item| crate::glue::logistics::belt_stack(&lv, i);
    let held: Vec<_> = held.iter().filter(|i| i.count > 0).map(back).collect();
    let rest = with_count(stack, stack.count() - 1);
    assert_eq!(held, rest.map(Some).into_iter().collect::<Vec<_>>());
    assert_eq!(outputs.len(), 1);
    assert_eq!((outputs[0].item.as_str(), outputs[0].count), (FLOUR, 1));
}

/// `BeltPressingCallbacks`: a recipe looks at the item alone.
#[test]
fn a_press_works_items_with_data_on_a_belt() {
    over_a_belt("a_press_works_items_with_data_on_a_belt", PRESS, |s| {
        for stack in for_a_belt(s) {
            with_world(|w| w.dims[0].presses.insert(OVER, Default::default()));
            let mut item = belt_item(s, &stack);
            let took = Processing.belt_process(&mut s.level(), BELT_AT, &mut item, false);
            assert_eq!(took, Some(belt::Process::Hold), "{stack:?}");
            with_world(|w| {
                let p = w.dims[0].presses.get_mut(&OVER).unwrap();
                p.ticks = create_engine::press::CYCLE / 2;
            });
            let done = Processing.belt_process(&mut s.level(), BELT_AT, &mut item, true);
            made(s, &stack, done);
        }
    });
}

/// An arm gives a deployer its tool whole (`DeployerItemHandler`), and the deployer works items
/// with data on a belt with it (`BeltDeployerCallbacks`).
#[test]
fn an_arm_gives_a_deployer_a_named_tool_it_works_with() {
    over_a_belt(
        "an_arm_gives_a_deployer_a_named_tool_it_works_with",
        DEPLOYER,
        |s| {
            use crate::glue::logistics::arms::{put_for_test, take_for_test};
            let paper = named(s, PAPER, "Mine", 1);
            let mut worn = s.stack(PAPER, 1);
            worn.set_damage(3);
            for tool in [paper, worn] {
                let d = create_engine::deployer::Deployer {
                    initialized: true,
                    ..Default::default()
                };
                with_world(|w| w.dims[0].deployers.insert(OVER, d));
                let key = key_of(s, &tool);
                assert_eq!(put_for_test(&mut s.level(), OVER, &key, 1), 0);
                let d = with_world(|w| w.dims[0].deployers[&OVER].clone()).unwrap();
                assert_eq!(d.held, Some((PAPER.to_owned(), 1)));
                assert_eq!(d.held_damage, tool.damage());
                for stack in for_a_belt(s) {
                    let mut item = belt_item(s, &stack);
                    let mut d = d.clone();
                    with_world(|w| w.dims[0].deployers.insert(OVER, d.clone()));
                    let took = Processing.belt_process(&mut s.level(), BELT_AT, &mut item, false);
                    assert_eq!(took, Some(belt::Process::Hold), "{stack:?}");
                    d.state = create_engine::deployer::State::Retracting;
                    d.timer = 1000;
                    with_world(|w| w.dims[0].deployers.insert(OVER, d));
                    let done = Processing.belt_process(&mut s.level(), BELT_AT, &mut item, true);
                    made(s, &stack, done);
                }
                with_world(|w| w.dims[0].deployers.insert(OVER, d));
                assert_eq!(take_for_test(&mut s.level(), OVER, 1), Some((key, 1)));
                assert_eq!(
                    with_world(|w| w.dims[0].deployers[&OVER].held.clone()),
                    Some(None)
                );
            }
        },
    );
}

/// `DeployerItemHandler.insertItem`: onto the same stack only, and the filter reads the stack.
#[test]
fn a_deployer_s_hand_tells_named_items_apart() {
    over_a_belt("a_deployer_s_hand_tells_named_items_apart", DEPLOYER, |s| {
        use crate::glue::logistics::arms::{put_for_test, take_for_test};
        use create_engine::filter::{ATTRIBUTE_FILTER, Filter, Spec};
        with_world(|w| w.dims[0].deployers.insert(OVER, Default::default()));
        let mine = key_of(s, &named(s, IRON, "Mine", 1));
        assert_eq!(put_for_test(&mut s.level(), OVER, &mine, 60), 0);
        assert_eq!(put_for_test(&mut s.level(), OVER, IRON, 2), 2);
        assert_eq!(put_for_test(&mut s.level(), OVER, &mine, 9), 5);
        let taken = take_for_test(&mut s.level(), OVER, 64);
        assert_eq!(taken, Some((mine.clone(), 64)));

        let renamed = Filter::compile(&Spec {
            item: ATTRIBUTE_FILTER.into(),
            typed: true,
            mode: Some("whitelist_disj".into()),
            attributes: Some(vec![("create:renamed".into(), None, false)]),
            ..Spec::item(ATTRIBUTE_FILTER)
        });
        with_world(|w| w.dims[0].chute_filters.insert(OVER, renamed));
        let handler = super::deployer::DeployerItems {
            level: s.level().level,
            dim: 0,
            pos: OVER,
        };
        for (stack, passes) in [(s.stack(IRON, 1), false), (named(s, IRON, "Mine", 1), true)] {
            assert_eq!(handler.is_valid(s, 0, &ItemResource::of(&stack)), passes);
            let key = key_of(s, &stack);
            let left = put_for_test(&mut s.level(), OVER, &key, 1);
            assert_eq!(left, u8::from(!passes));
        }
        assert_eq!(take_for_test(&mut s.level(), OVER, 1), None, "it keeps it");
    });
}

/// `DeployerItemHandler`'s slots: the overflow's, whatever the filter, then the hand.
#[test]
fn an_arm_takes_a_deployer_s_overflow_then_its_hand() {
    over_a_belt(
        "an_arm_takes_a_deployer_s_overflow_then_its_hand",
        DEPLOYER,
        |s| {
            use crate::glue::logistics::arms::{offers_for_test, put_for_test, take_for_test};
            use create_engine::filter::{Filter, Spec};
            s.container(OVER, DEPLOYER, super::deployer::OVERFLOW_SLOTS);
            with_world(|w| w.dims[0].deployers.insert(OVER, Default::default()));
            let mine = named(s, IRON, "Mine", 5);
            let over = [mine.clone(), s.stack(COAL, 64), s.stack(FLOUR, 1)];
            let changes: Vec<_> = over.iter().cloned().map(Some).enumerate().collect();
            assert!(s.level().set_slots(OVER, &changes));
            assert_eq!(put_for_test(&mut s.level(), OVER, IRON, 7), 0);
            let slots_of = |s: &mut TestServer| slots(s, OVER, super::deployer::OVERFLOW_SLOTS);
            assert_eq!(slots_of(s), over, "an arm puts into the hand");
            // An arm with no room for the first looks at the others.
            let offers = [
                Some((key_of(s, &mine), 5)),
                Some((COAL.to_owned(), 64)),
                Some((FLOUR.to_owned(), 1)),
                Some((IRON.to_owned(), 7)),
                None,
            ];
            assert_eq!(offers_for_test(&mut s.level(), OVER), offers);
            assert_eq!(slots_of(s), over, "simulated");
            let filter = Filter::compile(&Spec::item(IRON));
            with_world(|w| w.dims[0].chute_filters.insert(OVER, filter));

            let mine = key_of(s, &mine);
            let mut take = |n| take_for_test(&mut s.level(), OVER, n);
            assert_eq!(take(2), Some((mine.clone(), 2)));
            assert_eq!(take(64), Some((mine, 3)));
            assert_eq!(slots_of(s), over[1..], "it is out of the list");
            let mut take = |n| take_for_test(&mut s.level(), OVER, n);
            assert_eq!(take(64), Some((COAL.to_owned(), 64)));
            assert_eq!(take(64), Some((FLOUR.to_owned(), 1)));
            assert_eq!(take(64), None, "its filter keeps the hand");
            with_world(|w| w.dims[0].chute_filters.remove(&OVER));
            assert_eq!(take(64), Some((IRON.to_owned(), 7)));
            assert_eq!(take(64), None);
        },
    );
}

/// Takes everything out of the deployer at `OVER` as an arm does, or as a hopper does: what came.
fn emptied(s: &mut TestServer, arm: bool) -> Vec<(String, u32)> {
    use crate::platform::HostTransaction as _;
    let mut out = Vec::new();
    for _ in 0..20 {
        if arm {
            let took = crate::glue::logistics::arms::take_for_test(&mut s.level(), OVER, 64);
            out.extend(took.map(|(id, n)| (id, u32::from(n))));
            continue;
        }
        let level = s.level().level;
        let handler = super::deployer::DeployerItems {
            level,
            dim: 0,
            pos: OVER,
        };
        let Some(resource) = handler.resource(s, 0) else {
            continue;
        };
        let host: &mut dyn crate::platform::ServerHost = s;
        let n = host
            .transaction(|host, tx| handler.extract_at(host, tx, 0, &resource, 5))
            .unwrap();
        out.push((stacks::id(s, &resource.to_stack(1).unwrap()), n));
    }
    let mut sum = std::collections::BTreeMap::new();
    for (id, n) in out {
        *sum.entry(id).or_insert(0) += n;
    }
    sum.into_iter().collect()
}

/// A stack is taken from the slot it stands in, whatever is before it (#1340).
#[test]
fn a_deployer_s_overflow_with_gaps_is_taken_once() {
    over_a_belt(
        "a_deployer_s_overflow_with_gaps_is_taken_once",
        DEPLOYER,
        |s| {
            s.container(OVER, DEPLOYER, super::deployer::OVERFLOW_SLOTS);
            with_world(|w| w.dims[0].deployers.insert(OVER, Default::default()));
            for arm in [true, false] {
                for unknown in [None, Some(0), Some(1)] {
                    let stacks = [
                        (3, s.stack(COAL, 7)),
                        (5, s.stack(FLOUR, 11)),
                        (8, s.stack(IRON, 13)),
                    ];
                    for (slot, stack) in stacks {
                        s.put_slot(OVER, slot, Some(stack));
                    }
                    s.unknown_slots = unknown.map(|i| (OVER, i)).into_iter().collect();
                    let expected =
                        [(FLOUR, 11), (COAL, 7), (IRON, 13)].map(|(id, n)| (id.to_owned(), n));
                    assert_eq!(emptied(s, arm), expected, "arm {arm}, unknown {unknown:?}");
                    assert_eq!(emptied(s, arm), [], "arm {arm}, unknown {unknown:?}");
                    assert_eq!(s.unknown_slots.len(), usize::from(unknown.is_some()));
                }
            }
        },
    );
}

/// An item of a mod that is gone stays in its slot when more comes, and what finds no slot drops.
#[test]
fn a_deployer_s_overflow_grows_around_an_unknown_item() {
    over_a_belt(
        "a_deployer_s_overflow_grows_around_an_unknown_item",
        DEPLOYER,
        |s| {
            s.container(OVER, DEPLOYER, super::deployer::OVERFLOW_SLOTS);
            with_world(|w| w.dims[0].deployers.insert(OVER, Default::default()));
            s.unknown_slots.insert((OVER, 1));
            s.put_slot(OVER, 4, Some(s.stack(COAL, 7)));
            s.dropped_stacks.clear();
            let more = vec![s.stack(FLOUR, 2); 10];
            super::deployer::add_overflow(&mut s.level(), OVER, more);
            assert!(s.unknown_slots.contains(&(OVER, 1)));
            assert_eq!(s.dropped_stacks.len(), 1);
            let expected = [(FLOUR, 18), (COAL, 7)].map(|(id, n)| (id.to_owned(), n));
            assert_eq!(emptied(s, false), expected);
        },
    );
}

/// No machine writes over an item it can't read.
#[test]
fn nothing_is_written_over_an_unknown_item() {
    machines("nothing_is_written_over_an_unknown_item", |s| {
        s.unknown_slots.insert((BASIN_AT, 2));
        let ingots = s.stack(IRON, 3);
        let changes = [(0, Some(ingots.clone())), (2, None)];
        assert!(!s.level().set_slots(BASIN_AT, &changes));
        assert_eq!(s.barrel_slot(BASIN_AT), None, "all or nothing");
        assert!(s.unknown_slots.contains(&(BASIN_AT, 2)));
        assert!(s.level().set_slots(BASIN_AT, &changes[..1]));
        assert_eq!(s.barrel_slot(BASIN_AT), Some(&ingots));
    });
}

/// A depot's stack a step on in its assembly, and a depot emptied by hand, beside such an item.
#[test]
fn a_depot_with_an_unknown_item_loses_nothing() {
    machines("a_depot_with_an_unknown_item_loses_nothing", |s| {
        use create_engine::depot;
        use create_engine::sequenced::{Assembly, Step};
        const AT: [i32; 3] = [14, 64, 2];
        s.container(AT, EJECTOR, depot::SLOTS);
        let ingots = s.stack(IRON, 5);
        s.put_slot(AT, 0, Some(ingots.clone()));
        s.unknown_slots.insert((AT, 1));
        let step = Step {
            kind: "create:pressing".into(),
            with: None,
            fluid: None,
            keep_held: false,
            time: 0,
            made: None,
        };
        let assembly = Assembly {
            id: "test:sheet".into(),
            ingredient: vec![IRON.into()],
            transitional: FLOUR.into(),
            steps: vec![step.clone(), step],
            loops: 1,
            results: Vec::new(),
        };
        let held = depot::Held::put_by_player(0, false, depot::Side::North);
        let done = super::sequenced_step_on_depot(&mut s.level(), AT, 5, held, &assembly, None);
        assert!(done.is_some());
        let four = s.stack(IRON, 4);
        assert_eq!(s.barrel_slot(AT), Some(&four));
        let made = s.level().slot(AT, 2).unwrap();
        assert_eq!((stacks::id(s, &made).as_str(), made.count()), (FLOUR, 1));

        s.join(PLAYER);
        let up = crate::platform::Direction::Up;
        crate::glue::logistics::depot::use_depot(&mut s.level(), AT, up, PLAYER, true);
        assert_eq!(s.barrel_slot(AT), None);
        let mut carried = s.carried(PLAYER);
        carried.sort_unstable();
        assert_eq!(carried, [(FLOUR.to_owned(), 1), (IRON.to_owned(), 4)]);
        assert!(s.unknown_slots.contains(&(AT, 1)));
    });
}

/// A deployer's step on a depot, of a deploying recipe and of a sequenced assembly: it goes past an
/// unknown item in an output, and one the depot refuses uses nothing up.
#[test]
fn a_deployer_uses_its_item_up_only_for_a_step_done() {
    over_a_belt(
        "a_deployer_uses_its_item_up_only_for_a_step_done",
        DEPLOYER,
        |s| {
            use create_engine::deployer::{Deployer, Recipe, State};
            use create_engine::processing::Output;
            use create_engine::sequenced::{Assembly, Step};
            let deploying = Recipe {
                id: "test:deploying".into(),
                target: vec![IRON.into()],
                tool: vec![COAL.into()],
                results: vec![Output {
                    item: FLOUR.into(),
                    count: 1,
                    chance: 1.0,
                }],
                keep_held: false,
            };
            let step = Step {
                kind: "create:deploying".into(),
                with: Some(vec![COAL.into()]),
                fluid: None,
                keep_held: false,
                time: 0,
                made: None,
            };
            let assembly = Assembly {
                id: "test:assembly".into(),
                ingredient: vec![IRON.into()],
                transitional: FLOUR.into(),
                steps: vec![step.clone(), step],
                loops: 1,
                results: Vec::new(),
            };
            for sequenced in [false, true] {
                super::recipes::set_test_recipes(super::recipes::Recipes {
                    deploying: vec![deploying.clone()],
                    sequenced: sequenced.then(|| assembly.clone()).into_iter().collect(),
                    ..Default::default()
                });
                for refused in [false, true] {
                    let case = format!("sequenced {sequenced}, refused {refused}");
                    s.container(BELT_AT, "minecraft:barrel", create_engine::depot::SLOTS);
                    s.put_slot(BELT_AT, 0, Some(s.stack(IRON, 5)));
                    s.unknown_slots = [(BELT_AT, 1)].into();
                    s.refuse_slots = refused.then_some(BELT_AT).into_iter().collect();
                    let at_top = Deployer {
                        state: State::Retracting,
                        timer: 1000,
                        held: Some((COAL.into(), 5)),
                        initialized: true,
                        ..Default::default()
                    };
                    let mut held = create_engine::depot::Held::new(0, false);
                    held.locked = true;
                    with_world(|w| {
                        w.dims[0].deployers.insert(OVER, at_top);
                        w.dims[0].depots.insert(BELT_AT, Some(held));
                    });
                    super::deployer::deployer_on_depot(&mut s.level(), BELT_AT);
                    let tools =
                        with_world(|w| w.dims[0].deployers[&OVER].held.clone().map(|h| h.1));
                    let count = |s: &mut TestServer, slot| {
                        s.level().slot(BELT_AT, slot).map_or(0, |i| i.count())
                    };
                    let left = (tools.flatten(), count(s, 0), count(s, 2));
                    let done = if refused {
                        (Some(5), 5, 0)
                    } else {
                        (Some(4), 4, 1)
                    };
                    assert_eq!(left, done, "{case}");
                    assert!(s.unknown_slots.contains(&(BELT_AT, 1)), "{case}");
                }
            }
        },
    );
}

/// `DeployerBlockEntity.getRecipe`: sand paper polishes before it does a sequenced assembly's step,
/// on a depot too.
#[test]
fn sand_paper_polishes_before_it_does_an_assembly_s_step() {
    over_a_belt(
        "sand_paper_polishes_before_it_does_an_assembly_s_step",
        DEPLOYER,
        |s| {
            use create_engine::deployer::{Deployer, State};
            use create_engine::processing::{Book, Output, Recipe};
            use create_engine::sequenced::{Assembly, Step};
            let polishing = Recipe {
                id: "test:polishing".into(),
                ingredients: vec![vec![IRON.into()]],
                results: vec![Output {
                    item: COAL.into(),
                    count: 1,
                    chance: 1.0,
                }],
                time: 0,
            };
            let step = Step {
                kind: "create:deploying".into(),
                with: Some(vec![PAPER.into()]),
                fluid: None,
                keep_held: false,
                time: 0,
                made: None,
            };
            let assembly = Assembly {
                id: "test:assembly".into(),
                ingredient: vec![IRON.into()],
                transitional: FLOUR.into(),
                steps: vec![step.clone(), step],
                loops: 1,
                results: Vec::new(),
            };
            for (polished, expected) in [(true, COAL), (false, FLOUR)] {
                super::recipes::set_test_recipes(super::recipes::Recipes {
                    polishing: Book::new(polished.then(|| polishing.clone()).into_iter().collect()),
                    sequenced: vec![assembly.clone()],
                    ..Default::default()
                });
                s.container(BELT_AT, "minecraft:barrel", create_engine::depot::SLOTS);
                s.put_slot(BELT_AT, 0, Some(s.stack(IRON, 1)));
                let at_top = Deployer {
                    state: State::Retracting,
                    timer: 1000,
                    held: Some((PAPER.into(), 1)),
                    initialized: true,
                    ..Default::default()
                };
                let mut held = create_engine::depot::Held::new(0, false);
                held.locked = true;
                with_world(|w| {
                    w.dims[0].deployers.insert(OVER, at_top);
                    w.dims[0].depots.insert(BELT_AT, Some(held));
                });
                super::deployer::deployer_on_depot(&mut s.level(), BELT_AT);
                let made = (0..create_engine::depot::SLOTS)
                    .filter_map(|i| s.level().slot(BELT_AT, i))
                    .collect::<Vec<_>>();
                let made: Vec<_> = made.iter().map(|stack| stacks::id(&*s, stack)).collect();
                assert_eq!(made, [expected], "polished {polished}");
            }
        },
    );
}

/// Up to 0.2.6 a hand an arm had filled was saved under the arm's name for the stack.
#[test]
fn a_hand_saved_with_its_data_in_the_name_reads_as_the_stack() {
    over_a_belt(
        "a_hand_saved_with_its_data_in_the_name_reads_as_the_stack",
        DEPLOYER,
        |s| {
            use crate::glue::logistics::arms::{put_for_test, take_for_test};
            let named_paper = named(s, PAPER, "Mine", 1);
            let mut worn = s.stack(PAPER, 1);
            worn.set_damage(3);
            let mut both = named_paper.clone();
            both.set_damage(5);
            let [ingots, potion] = for_a_belt(s);
            let named_potion = named(s, POTION, "Mine", 1);
            let plain = s.stack(IRON, 3);
            for stack in [named_paper, worn, both, ingots, potion, named_potion, plain] {
                let hand = || with_world(|w| w.dims[0].deployers[&OVER].held_stack()).unwrap();
                let (key, count) = (key_of(s, &stack), stack.count() as u8);
                with_world(|w| w.dims[0].deployers.insert(OVER, Default::default()));
                assert_eq!(put_for_test(&mut s.level(), OVER, &key, count), 0);
                let given = hand();
                let state = Compound::from([
                    ("HeldItem".into(), Tag::String(key.as_str().into())),
                    (
                        "Values".into(),
                        Tag::IntArray(vec![0, 0, 0, i32::from(count), 0, 0, 0]),
                    ),
                ]);
                let saved = Compound::from([("DeployerState".into(), Tag::Compound(state))]);
                with_world(|w| w.dims[0].deployers.insert(OVER, Default::default()));
                persist::load_entity(0, OVER, Block::Deployer, &saved);
                assert_eq!(hand(), given, "{key}");
                assert_eq!(take_for_test(&mut s.level(), OVER, 64), Some((key, count)));
            }
        },
    );
}

/// `BeltDeployerCallbacks.activate`'s `hurtAndBreak(1)`: the game's wear, which an enchantment can
/// spare the tool.
#[test]
fn a_deployer_s_tool_wears_as_the_game_wears_it() {
    over_a_belt(
        "a_deployer_s_tool_wears_as_the_game_wears_it",
        DEPLOYER,
        |s| {
            let mut spared = named(s, PAPER, "Mine", 1);
            let levels = Compound::from([("minecraft:unbreaking".into(), Tag::Int(3))]);
            let patch = Compound::from([("minecraft:enchantments".into(), Tag::Compound(levels))]);
            spared.set_components(patch).unwrap();
            for (tool, uses) in [(s.stack(PAPER, 1), Some(8)), (spared, None)] {
                let mut d = create_engine::deployer::Deployer {
                    initialized: true,
                    ..Default::default()
                };
                super::deployer::set_held_stack(s, &mut d, Some(&tool));
                let before = d.held_stack();
                let mut broke = None;
                for n in 1..=20 {
                    d.state = create_engine::deployer::State::Retracting;
                    d.timer = 1000;
                    with_world(|w| w.dims[0].deployers.insert(OVER, d));
                    let ingot = s.stack(IRON, 1);
                    let mut item = belt_item(s, &ingot);
                    let done = Processing.belt_process(&mut s.level(), BELT_AT, &mut item, true);
                    made(s, &ingot, done);
                    d = with_world(|w| w.dims[0].deployers[&OVER].clone()).unwrap();
                    if d.held.is_none() {
                        broke = Some(n);
                        break;
                    }
                }
                assert_eq!(broke, uses);
                if uses.is_none() {
                    assert_eq!(d.held_stack(), before);
                }
            }
        },
    );
}

/// `BlazeBurnerBlockEntity.tryUpdateFuel` reads the item's burn time alone.
#[test]
fn a_burner_takes_named_coal() {
    over_a_belt("a_burner_takes_named_coal", BURNER, |s| {
        use crate::glue::logistics::arms::put_for_test;
        let coal = key_of(s, &named(s, COAL, "Mine", 1));
        assert_eq!(put_for_test(&mut s.level(), OVER, &coal, 2), 1);
        let burner = with_world(|w| w.dims[0].burners[&OVER]).unwrap();
        assert_eq!(burner.remaining, 1600);
    });
}

/// `bulkPressing`: `BeltPressingCallbacks.whenItemHeld` takes the whole stack, on a belt and on a
/// depot, a sequenced assembly's half-made items too.
#[test]
fn with_bulk_pressing_the_press_takes_the_whole_stack() {
    over_a_belt(
        "with_bulk_pressing_the_press_takes_the_whole_stack",
        PRESS,
        |s| {
            use create_engine::config::Server;
            use create_engine::sequenced::{Assembly, Outcome, Step};
            use create_engine::{depot, processing};
            let step = Step {
                kind: "create:pressing".into(),
                with: None,
                fluid: None,
                keep_held: false,
                time: 0,
                made: None,
            };
            let assembly = Assembly {
                id: "test:coal".into(),
                ingredient: vec![COAL.into()],
                transitional: PAPER.into(),
                steps: vec![step.clone(), step],
                loops: 1,
                results: vec![Outcome {
                    item: FLOUR.into(),
                    count: 3,
                    weight: 1.0,
                }],
            };
            let sheet = processing::Recipe {
                id: "test:sheet".into(),
                ingredients: vec![vec![IRON.into()]],
                results: vec![processing::Output {
                    item: FLOUR.into(),
                    count: 1,
                    chance: 1.0,
                }],
                time: 0,
            };
            super::recipes::set_test_recipes(super::recipes::Recipes {
                pressing: processing::Book::new(vec![sheet]),
                sequenced: vec![assembly],
                ..Default::default()
            });
            let down = || {
                let press = create_engine::press::Press {
                    running: true,
                    ticks: create_engine::press::CYCLE / 2,
                    mode: create_engine::press::Mode::Belt,
                    ..Default::default()
                };
                with_world(|w| w.dims[0].presses.insert(OVER, press));
            };
            let on_belt = |s: &mut TestServer, stack: &ItemStack| {
                down();
                let mut item = belt_item(s, stack);
                let done = Processing.belt_process(&mut s.level(), BELT_AT, &mut item, true);
                let Some(belt::Process::Convert { held, outputs }) = done else {
                    panic!("{done:?} for {stack:?}");
                };
                let lv = s.level();
                let back = |i: &belt::Item| crate::glue::logistics::belt_stack(&lv, i).unwrap();
                [held, outputs].map(|l| l.iter().map(back).collect::<Vec<_>>())
            };
            let count = |l: &[ItemStack]| l.iter().map(ItemStack::count).collect::<Vec<_>>();

            let iron = s.stack(IRON, 64);
            let [held, out] = on_belt(s, &iron);
            assert_eq!((count(&held), count(&out)), (vec![63], vec![1]));

            crate::glue::config::set_rules(Server {
                bulk_pressing: true,
                ..Server::default()
            });
            let flour = |s: &TestServer, n: &[u32]| {
                let stacks = n.iter().map(|n| s.stack(FLOUR, *n));
                stacks.collect::<Vec<_>>()
            };
            assert_eq!(on_belt(s, &iron), [vec![], flour(s, &[64])]);
            let one = s.stack(IRON, 1);
            assert_eq!(on_belt(s, &one), [vec![], flour(s, &[1])]);
            let coal = s.stack(COAL, 40);
            let [held, half] = on_belt(s, &coal);
            assert_eq!((held, count(&half)), (vec![], vec![40]));
            assert_eq!(stacks::id(s, &half[0]), PAPER);
            assert_eq!(stacks::sequenced_progress(&half[0]).unwrap().step, 1);
            assert_eq!(on_belt(s, &half[0]), [vec![], flour(s, &[64, 56])]);

            let on_depot = |s: &mut TestServer, stack: &ItemStack| {
                down();
                s.container(BELT_AT, "create:depot", depot::SLOTS);
                s.put_slot(BELT_AT, 0, Some(stack.clone()));
                let held = depot::Held {
                    locked: true,
                    ..depot::Held::new(0, false)
                };
                with_world(|w| w.dims[0].depots.insert(BELT_AT, Some(held)));
                super::press::depot_turn(&mut s.level(), BELT_AT);
                let slots = 0..depot::OUTPUTS.end;
                slots
                    .filter_map(|i| s.level().slot(BELT_AT, i))
                    .collect::<Vec<_>>()
            };
            assert_eq!(on_depot(s, &iron), flour(s, &[64]));
            assert_eq!(on_depot(s, &coal), half);
            assert_eq!(on_depot(s, &half[0]), flour(s, &[64, 56]));
        },
    );
}

/// `ProcessingInventory.withSlotLimit(!bulkCutting)`: a landing item, a hopper, a belt and an arm put
/// one item or a whole stack in, and as much comes out cut.
#[test]
fn with_bulk_cutting_the_saw_takes_the_whole_stack() {
    machines("with_bulk_cutting_the_saw_takes_the_whole_stack", |s| {
        use crate::glue::logistics::arms::{ask_for_test, put_for_test};
        use create_engine::config::Server;
        let iron = s.stack(IRON, 40);
        let empty = || with_world(|w| w.dims[0].saws.clear());
        for (bulk_cutting, took) in [(false, 1), (true, 40)] {
            crate::glue::config::set_rules(Server {
                bulk_cutting,
                ..Server::default()
            });
            let rest = with_count(&iron, 40 - took);
            empty();
            assert_eq!(land(s, SAW_AT, &iron), rest);
            assert_eq!(sawn(s), [s.stack(IRON, took)]);

            empty();
            let item = belt_item(s, &iron);
            let east = Dir::East;
            let mut feed =
                |simulate| super::belt_input_sim(&mut s.level(), SAW_AT, east, &item, simulate);
            let left = Some(40 - took as u8);
            assert_eq!([feed(true), feed(false)], [left, left]);
            assert_eq!(feed(false), Some(40), "it holds something");

            empty();
            let lv = &mut s.level();
            let arm = [ask_for_test, put_for_test].map(|give| give(lv, SAW_AT, IRON, 40));
            assert_eq!(arm, [40 - took as u8; 2]);
            assert_eq!(ask_for_test(lv, SAW_AT, IRON, 40), 40);

            empty();
            let resource = ItemResource::of(&iron);
            let saw = SawItems {
                dimension: "minecraft:overworld".into(),
                dim: 0,
                pos: SAW_AT,
            };
            let most = if bulk_cutting { 64 } else { 1 };
            assert_eq!(saw.capacity(s, 0, Some(&resource)), most);
            let put = s.transaction(|host, tx| saw.insert_at(host, tx, 0, &resource, 40));
            assert_eq!(put.unwrap(), took);
            assert_eq!(saw.amount(s, 0), took);
        }
    });
}
