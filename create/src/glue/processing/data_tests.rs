//! Items with data of their own (a name, wear, enchantments, a container's contents) in and out
//! of the machines, whole.

use super::crusher::{CrusherItems, crusher_put, crusher_turn};
use super::millstone::millstone_turn;
use super::saw::{SawItems, load_saw, save_saws, saw_turn};
use super::{Processing, belt_input_sim, landing_take, persist, stacks};
use crate::glue::entity_data::Entities;
use crate::glue::logistics::items::{key_of, with_count};
use crate::glue::logistics::names::testing;
use crate::glue::subsystem::Subsystem as _;
use crate::glue::trains::test_server::{TestServer, isolated_assembly};
use crate::glue::world::{with_test_world, with_world};
use crate::platform::serde_json::json;
use crate::platform::{Compound, HostTransaction as _, ItemResource, ItemStack, Tag};
use crate::platform::{ResourceHandler as _, TransactionError};
use create_engine::kinetics::Dir;
use create_engine::{Block, belt};

const SAW: &str = "create:mechanical_saw[axis_along_first=false,facing=up,flipped=false]";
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

/// A turning saw, a basin, a turning millstone and a running crushing wheel controller, with a
/// recipe for the wheat (Create makes the log's).
fn machines(name: &str, run: fn(&mut TestServer)) {
    isolated_assembly(&format!("glue::processing::data_tests::{name}"), || {
        let blocks = [(SAW, 0), (BASIN, 0), (MILL, 0), (CRUSHER, 0)];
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
        let (mut s, mut world) = TestServer::with_create(&blocks, &items);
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
    belt::Item::new(key_of(s, stack), stack.count() as u8, 0, false)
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
