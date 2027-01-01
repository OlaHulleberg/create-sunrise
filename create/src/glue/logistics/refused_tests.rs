//! What a block refuses stays where it came from: its slot holds an item of a mod that is gone,
//! or reads free and refuses the write.

use super::*;
use crate::glue::deployer_clicks;
use crate::glue::processing::stacks;
use crate::glue::trains::test_server::{TestServer, isolated_assembly};
use crate::glue::world::{note_level, with_test_world};
use crate::platform::{
    ItemResource, Overanswered, ResourceHandler, ServerHost, TransactionContext, TransactionError,
};
use create_engine::belt::Item;
use create_engine::kinetics::SavedKineticState;

const COAL: &str = "minecraft:coal";
const STONE: &str = "minecraft:stone";
const DEPOT: &str = "create:depot";
const CHUTE: &str = "create:chute[facing=down,shape=normal,waterlogged=false]";
const FUNNEL: &str = "create:andesite_belt_funnel[facing=east,powered=false,shape=pushing]";
const BRASS: &str = "create:brass_belt_funnel[facing=east,powered=false,shape=pushing]";
const PULLING: &str = "create:brass_belt_funnel[facing=west,powered=false,shape=pulling]";
const TUNNEL: &str = "create:brass_tunnel[axis=x,shape=cross]";
const FAN: &str = "create:encased_fan[facing=up]";
const FAN_DOWN: &str = "create:encased_fan[facing=down]";
const CRAFTER: &str = "create:mechanical_crafter[facing=south,pointing=up]";
const EJECTOR: &str = "create:weighted_ejector[facing=east]";
const BELT: &str = "create:belt[casing=false,facing=east,part=start,slope=horizontal]";
const BLOCKS: [(&str, u16); 11] = [
    (DEPOT, 0),
    (CHUTE, 0),
    (FUNNEL, 0),
    (PULLING, 0),
    (BRASS, 1),
    (TUNNEL, 0),
    (FAN, 0),
    (FAN_DOWN, 1),
    (CRAFTER, 0),
    (EJECTOR, 0),
    (BELT, 0),
];
const PLAYER: u128 = deployer_clicks::PLAYER;
/// Where the block that refuses stands.
const AT: [i32; 3] = [0, 64, 0];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Shut {
    Unknown,
    Refused,
}

/// `run` for a block at [`AT`] shut in each way.
fn shut(name: &str, run: fn(&mut TestServer, Shut)) {
    let test = format!("glue::logistics::refused_tests::{name}");
    isolated_assembly(&test, || {
        let (mut s, world) = TestServer::with_create(&BLOCKS, &[COAL]);
        with_test_world(world, || {
            note_level(s.level().level, 0);
            stacks::publish_test_items(&s, &[COAL]);
            s.join(PLAYER);
            s.whole_transactions = true;
            for how in [Shut::Unknown, Shut::Refused] {
                with_world(|w| w.dims[0] = Default::default());
                s.unknown_slots.clear();
                run(&mut s, how);
                assert_eq!(s.unknown_slots.len(), usize::from(how == Shut::Unknown));
                s.refuse_slots.clear();
                s.dropped_stacks.clear();
                s.loose_items.clear();
            }
        });
    });
}

fn block(s: &mut TestServer, pos: [i32; 3], name: &str, slots: usize) {
    s.place(pos, name);
    let state = crate::glue::states::id(s.state(name)).unwrap();
    with_world(|w| w.apply_block_change(0, pos, 0, state, false));
    if slots > 0 {
        s.container(pos, name, slots);
        s.set_entity_kind(pos, crate::glue::kinetics::kind().unwrap());
    }
}

fn close(s: &mut TestServer, slot: u32, how: Shut) {
    match how {
        Shut::Unknown => drop(s.unknown_slots.insert((AT, slot))),
        Shut::Refused => drop(s.refuse_slots.insert(AT)),
    }
}

/// Every block entity's first turn: a funnel knows the inventory behind it from then on.
fn first_turns() {
    with_world(|w| {
        let mut turns = w.block_entity_ticks(0, 0);
        while turns.next(w).is_some() {}
    });
}

fn spin(pos: [i32; 3], speed: f32) {
    let saved = SavedKineticState {
        speed,
        sequence: None,
        source: None,
        network: None,
        needs_speed_update: false,
        through: None,
    };
    let set = with_world(|w| w.restore_kinetic_state(0, pos, saved));
    assert_eq!(set, Some(true));
}

/// The coal in the first `slots` slots at `pos`.
fn coal(s: &mut TestServer, pos: [i32; 3], slots: usize) -> u32 {
    let lv = s.level();
    let held = (0..slots).filter_map(|i| lv.slot(pos, i));
    held.map(|s| s.count()).sum()
}

fn fallen(s: &TestServer) -> u32 {
    s.dropped_stacks.iter().map(|s| s.count()).sum()
}

fn above(pos: [i32; 3], n: i32) -> [i32; 3] {
    [pos[0], pos[1] + n, pos[2]]
}

const SLOTS: usize = create_engine::depot::SLOTS;

fn depot(s: &mut TestServer, pos: [i32; 3], count: u32) {
    block(s, pos, DEPOT, SLOTS);
    with_world(|w| w.dims[0].depots.insert(pos, None));
    if count > 0 {
        s.put_slot(pos, 0, Some(s.stack(COAL, count)));
        let held = create_engine::depot::Held::new(0, false);
        with_world(|w| w.dims[0].depots.insert(pos, Some(held)));
    }
}

#[test]
fn a_funnel_keeps_what_the_depot_under_it_refuses() {
    shut(
        "a_funnel_keeps_what_the_depot_under_it_refuses",
        |s, how| {
            let (over, behind) = (above(AT, 1), [-1, 65, 0]);
            depot(s, AT, 0);
            depot(s, behind, 40);
            block(s, over, FUNNEL, 0);
            close(s, 0, how);
            for _ in 0..20 {
                s.game_time += 1;
                funnel::tick_funnel(&mut s.level(), over);
            }
            assert_eq!((coal(s, behind, SLOTS), fallen(s)), (40, 0), "{how:?}");
            // Free again, it takes one (`AndesiteFunnelBlock`).
            s.unknown_slots.clear();
            s.refuse_slots.clear();
            funnel::tick_funnel(&mut s.level(), over);
            assert_eq!((coal(s, behind, SLOTS), coal(s, AT, SLOTS)), (39, 1));
            if how == Shut::Unknown {
                s.unknown_slots.insert((AT, 0));
            }
        },
    );
}

/// The other way: a depot that does not let go of what its funnel put away.
#[test]
fn a_depot_that_refuses_to_let_go_gives_nothing_twice() {
    shut(
        "a_depot_that_refuses_to_let_go_gives_nothing_twice",
        |s, how| {
            let (over, behind) = (above(AT, 1), [1, 65, 0]);
            depot(s, AT, 9);
            depot(s, behind, 0);
            block(s, over, PULLING, 0);
            first_turns();
            // The unknown item lies in an output: the held stack goes past it.
            close(s, 3, how);
            for _ in 0..3 {
                funnel::depot_output(&mut s.level(), AT, true);
            }
            assert_eq!(coal(s, AT, SLOTS) + coal(s, behind, SLOTS), 9, "{how:?}");
            // It does let go once it can.
            s.refuse_slots.clear();
            funnel::depot_output(&mut s.level(), AT, true);
            assert_eq!((coal(s, AT, SLOTS), coal(s, behind, SLOTS)), (0, 9));
        },
    );
}

#[test]
fn a_shut_chute_leaves_the_container_above_alone() {
    shut("a_shut_chute_leaves_the_container_above_alone", |s, how| {
        depot(s, above(AT, 1), 40);
        block(s, AT, CHUTE, 1);
        close(s, 0, how);
        for _ in 0..20 {
            s.game_time += 1;
            with_world(|w| w.dims[0].chute_pulls.wake(AT));
            chute::tick_chutes(&mut s.level());
        }
        assert_eq!(coal(s, above(AT, 1), SLOTS), 40, "{how:?}");
    });
}

#[test]
fn a_chute_keeps_what_the_next_refuses() {
    shut("a_chute_keeps_what_the_next_refuses", |s, how| {
        // Down, then up over a fan.
        for from in [above(AT, 1), above(AT, -1)] {
            block(s, AT, CHUTE, 1);
            block(s, from, CHUTE, 1);
            s.put_slot(from, 0, Some(s.stack(COAL, 16)));
            if from[1] < AT[1] {
                block(s, above(from, -1), FAN, 0);
                spin(above(from, -1), 128.0);
                assert!(chute::chute_motion(&s.level(), from) > 0.0);
            }
            close(s, 0, how);
            with_world(|w| w.set_chute_position(0, from, 0.5));
            for _ in 0..40 {
                chute::tick_chutes(&mut s.level());
            }
            assert_eq!((coal(s, from, 1), fallen(s)), (16, 0), "{how:?} {from:?}");
            let left = with_world(|w| w.dims[0].chutes.contains_key(&from));
            assert_eq!(left, Some(true), "it waits: {how:?} {from:?}");
            s.place(from, "minecraft:air");
            s.refuse_slots.clear();
            s.unknown_slots.clear();
        }
        if how == Shut::Unknown {
            close(s, 0, how);
        }
    });
}

/// The belt of one segment at `pos`, holding `count` coal at its middle.
fn belt_with(s: &mut TestServer, pos: [i32; 3], count: u8) {
    block(s, pos, BELT, 0);
    let mut item = Item::new(COAL, count, 0, false);
    item.position = 0.5;
    let items = if count > 0 { vec![item] } else { vec![] };
    let belt = create_engine::world::Belt {
        chain: vec![pos, [pos[0] + 1, pos[1], pos[2]]],
        segment: create_engine::belt::Segment {
            facing: Dir::East,
            slope: create_engine::belt::Slope::Horizontal,
            part: create_engine::belt::Part::Start,
        },
        items: create_engine::belt::Inventory::fresh(items),
        passengers: Default::default(),
    };
    with_world(|w| {
        w.dims[0].belt_of.insert(pos, pos);
        w.dims[0].belts.insert(pos, belt);
    });
}

fn on_belt(pos: [i32; 3]) -> u32 {
    let items = with_world(|w| w.dims[0].belts[&pos].items.to_save().items).unwrap();
    items.iter().map(|i| u32::from(i.count)).sum()
}

/// A chute that does not let go of what the depot or belt under it, or the depot over it, took.
#[test]
fn a_chute_that_refuses_to_let_go_gives_nothing_twice() {
    shut(
        "a_chute_that_refuses_to_let_go_gives_nothing_twice",
        |s, how| {
            if how == Shut::Unknown {
                // The unknown item lies in the depot: the chute over it keeps its stack.
                depot(s, AT, 0);
                block(s, above(AT, 1), CHUTE, 1);
                s.put_slot(above(AT, 1), 0, Some(s.stack(COAL, 9)));
                close(s, 0, how);
                with_world(|w| w.set_chute_position(0, above(AT, 1), 0.5));
                for _ in 0..20 {
                    chute::tick_chutes(&mut s.level());
                }
                assert_eq!((coal(s, above(AT, 1), 1), fallen(s)), (9, 0));
                return;
            }
            for (at, on_a_belt) in [(-1, false), (-1, true), (1, false)] {
                let to = above(AT, at);
                block(s, AT, CHUTE, 1);
                s.put_slot(AT, 0, Some(s.stack(COAL, 9)));
                if on_a_belt {
                    belt_with(s, to, 0);
                } else {
                    depot(s, to, 0);
                }
                if at > 0 {
                    block(s, above(AT, -1), FAN, 0);
                    spin(above(AT, -1), 128.0);
                }
                for refused in [true, false] {
                    s.refuse_slots = refused.then_some(AT).into_iter().collect();
                    with_world(|w| w.set_chute_position(0, AT, 0.5));
                    for _ in 0..20 {
                        chute::tick_chutes(&mut s.level());
                    }
                    let there = if on_a_belt {
                        on_belt(to)
                    } else {
                        coal(s, to, SLOTS)
                    };
                    let want = if refused { (9, 0) } else { (0, 9) };
                    let case = format!("{at} belt {on_a_belt} refused {refused}");
                    assert_eq!((coal(s, AT, 1), there), want, "{case}");
                    assert_eq!(fallen(s), 0, "{case}");
                }
                with_world(|w| w.dims[0].belts.clear());
                with_world(|w| w.dims[0].belt_of.clear());
                s.place(to, "minecraft:air");
            }
        },
    );
}

/// `extractFromBelt` into a chute that does not take it.
#[test]
fn a_shut_chute_lifts_nothing_off_a_belt() {
    shut("a_shut_chute_lifts_nothing_off_a_belt", |s, how| {
        let below = above(AT, -1);
        belt_with(s, below, 5);
        block(s, AT, CHUTE, 1);
        block(s, above(AT, 1), FAN_DOWN, 0);
        spin(above(AT, 1), 128.0);
        close(s, 0, how);
        let turns = |s: &mut TestServer| {
            for _ in 0..5 {
                s.game_time += 1;
                with_world(|w| w.dims[0].chute_pulls.wake(AT));
                chute::tick_chutes(&mut s.level());
            }
        };
        turns(s);
        assert_eq!(on_belt(below), 5, "{how:?}");
        s.unknown_slots.clear();
        s.refuse_slots.clear();
        turns(s);
        assert_eq!((on_belt(below), coal(s, AT, 1)), (0, 5), "{how:?}");
        if how == Shut::Unknown {
            close(s, 0, how);
        }
    });
}

#[test]
fn a_shut_chute_lifts_nothing() {
    shut("a_shut_chute_lifts_nothing", |s, how| {
        use crate::platform::prelude::EntitiesHost as _;
        let id = 7500;
        s.fake.level.entity(id, "minecraft:item");
        let entity = s.fake.entity(id).unwrap();
        let stack = s.stack(COAL, 5);
        s.loose_items.push((entity, [0.5, 63.4, 0.5], stack));
        s.item_entities = Some(vec![entity]);
        block(s, AT, CHUTE, 1);
        let fan = above(AT, 1);
        block(s, fan, FAN_DOWN, 0);
        spin(fan, 128.0);
        close(s, 0, how);
        for _ in 0..5 {
            s.game_time += 1;
            with_world(|w| w.dims[0].chute_pulls.wake(AT));
            chute::tick_chutes(&mut s.level());
        }
        assert_eq!(s.loose_items.len(), 1, "{how:?}");
        assert_eq!(s.loose_items[0].2.count(), 5, "{how:?}");
        // Free, it does.
        s.unknown_slots.clear();
        s.refuse_slots.clear();
        with_world(|w| w.dims[0].chute_pulls.wake(AT));
        s.game_time += 1;
        chute::tick_chutes(&mut s.level());
        assert_eq!((s.loose_items.len(), coal(s, AT, 1)), (0, 5), "{how:?}");
        if how == Shut::Unknown {
            close(s, 0, how);
        }
    });
}

/// `DirectBeltInputBehaviour` and the arm: what a simulated insert says fits, the real one takes.
#[test]
fn asked_and_given_agree() {
    shut("asked_and_given_agree", |s, how| {
        let item = Item::new(COAL, 5, 0, false);
        for (name, slots) in [(CHUTE, 1), (DEPOT, SLOTS), (CRAFTER, 1)] {
            block(s, AT, name, slots);
            if name == DEPOT {
                with_world(|w| w.dims[0].depots.insert(AT, None));
            }
            close(s, 0, how);
            let asked = arms::ask_for_test(&mut s.level(), AT, COAL, 5);
            let given = arms::put_for_test(&mut s.level(), AT, COAL, 5);
            assert_eq!(given, 5, "{name} {how:?}");
            if how == Shut::Unknown {
                assert_eq!(asked, 5, "{name}");
                if name != CRAFTER {
                    let lv = &mut s.level();
                    let left = belt::handle_insertion(lv, AT, Dir::East, &item, true, true);
                    assert_eq!(left, Some(5), "{name}");
                }
                let stack = s.stack(COAL, 5);
                let lv = &mut s.level();
                let room = items::insert_room(lv, AT, crate::platform::Direction::Up, &stack);
                assert_eq!(room, Some(0), "{name}");
            }
            s.unknown_slots.clear();
            s.refuse_slots.clear();
        }
        block(s, AT, DEPOT, SLOTS);
        close(s, 0, how);
    });
}

/// The stack of a brass tunnel, which its slot mirrors.
#[test]
fn a_tunnel_takes_nothing_its_slot_refuses() {
    shut("a_tunnel_takes_nothing_its_slot_refuses", |s, how| {
        block(s, AT, TUNNEL, 1);
        with_world(|w| {
            w.dims[0].brass.entry(AT).or_default();
        });
        close(s, 0, how);
        let item = Item::new(COAL, 5, 0, false);
        let left = tunnel::take_stack(&mut s.level(), AT, &item, Dir::West);
        assert_eq!(left, 5, "{how:?}");
        let held = |_: &TestServer| with_world(|w| w.dims[0].brass[&AT].stack.clone()).flatten();
        assert_eq!(held(s), None, "{how:?}");
        if how == Shut::Refused {
            return;
        }
        assert!(!tunnel::can_take(&s.level(), AT));
        assert!(!tunnel::holds_nothing(&s.level(), AT));
        assert!(!tunnel::can_insert(&s.level(), AT, Dir::West, COAL));
        // Its own state names the item its slot can't show; it is still there once the mod is.
        let gone = Some(("nosuchmod:gear".to_owned(), 3));
        with_world(|w| w.dims[0].brass.get_mut(&AT).unwrap().stack = gone.clone());
        tunnel::slot_changed(&s.level(), AT);
        assert_eq!(held(s), gone);
        assert!(!tunnel::grab_stacks(&mut s.level(), AT, PLAYER));
        assert_eq!(held(s), gone);
    });
}

/// `FunnelPoint.insert`: a funnel an arm puts something in flaps; one that takes nothing doesn't.
#[test]
fn a_funnel_flaps_as_an_arm_fills_it() {
    isolated_assembly(
        "glue::logistics::refused_tests::a_funnel_flaps_as_an_arm_fills_it",
        || {
            let (mut s, world) = TestServer::with_create(&BLOCKS, &[COAL]);
            with_test_world(world, || {
                note_level(s.level().level, 0);
                stacks::publish_test_items(&s, &[COAL]);
                s.whole_transactions = true;
                block(&mut s, AT, PULLING, 1);
                depot(&mut s, [1, 64, 0], 0);
                first_turns();
                for (left, flaps) in [(0, true), (5, false)] {
                    s.entity_data.insert(AT, Compound::default());
                    assert_eq!(arms::put_for_test(&mut s.level(), AT, COAL, 5), left);
                    flaps::send(&mut s.level());
                    assert_eq!(s.entity_data[&AT].contains_key(&flaps::KEY.into()), flaps);
                }
            });
        },
    );
}

/// `EjectorBlockEntity.launchItems` into a belt funnel on top.
#[test]
fn an_ejector_that_refuses_to_let_go_gives_nothing_twice() {
    shut(
        "an_ejector_that_refuses_to_let_go_gives_nothing_twice",
        |s, how| {
            let behind = [1, 65, 0];
            block(s, AT, EJECTOR, SLOTS);
            block(s, above(AT, 1), PULLING, 0);
            depot(s, behind, 0);
            first_turns();
            s.put_slot(AT, 0, Some(s.stack(COAL, 9)));
            with_world(|w| {
                w.dims[0]
                    .depots
                    .insert(AT, Some(create_engine::depot::Held::new(0, false)))
            });
            close(s, 3, how);
            let taken = arms::launch_for_test(&mut s.level(), AT);
            assert_eq!(taken, [], "{how:?}");
            assert_eq!(coal(s, AT, SLOTS) + coal(s, behind, SLOTS), 9, "{how:?}");
            s.refuse_slots.clear();
            arms::launch_for_test(&mut s.level(), AT);
            assert_eq!((coal(s, AT, SLOTS), coal(s, behind, SLOTS)), (0, 9));
        },
    );
}

/// The ejector at [`AT`] stands ready and holds nothing, set to `max_stack`.
fn charge(max_stack: u8) {
    with_world(|w| {
        w.dims[0].depots.insert(AT, None);
        let charged = create_engine::ejector::Ejector {
            max_stack,
            state: create_engine::ejector::State::Charged,
            ..Default::default()
        };
        w.dims[0].ejectors.insert(AT, charged);
    });
}

/// A funnel asks the ejector under it before it takes anything, as what is behind it may not take
/// it back (`activateExtractingBeltFunnel`): a shut one, and one that is full.
#[test]
fn a_funnel_keeps_what_the_ejector_under_it_refuses() {
    shut(
        "a_funnel_keeps_what_the_ejector_under_it_refuses",
        |s, how| {
            let (over, behind) = (above(AT, 1), [-1, 65, 0]);
            block(s, AT, EJECTOR, SLOTS);
            charge(3);
            depot(s, behind, 40);
            block(s, over, FUNNEL, 0);
            close(s, 0, how);
            let turns = |s: &mut TestServer| {
                for _ in 0..80 {
                    s.game_time += 1;
                    funnel::tick_funnel(&mut s.level(), over);
                }
                (coal(s, behind, SLOTS), fallen(s))
            };
            assert_eq!(turns(s), (40, 0), "{how:?}");
            // Open again, it takes until it is full.
            s.unknown_slots.clear();
            s.refuse_slots.clear();
            assert_eq!(turns(s), (37, 0), "{how:?}");
            if how == Shut::Unknown {
                s.unknown_slots.insert((AT, 0));
            }
        },
    );
}

/// What is behind a funnel, what the ejector under it (set to 16) holds, and what each has after.
/// One kind the ejector refuses holds nothing up, and a stack that fits in part goes in part.
#[test]
fn a_funnel_passes_over_what_the_ejector_refuses() {
    isolated_assembly(
        "glue::logistics::refused_tests::a_funnel_passes_over_what_the_ejector_refuses",
        || {
            let (mut s, world) = TestServer::with_create(&BLOCKS, &[COAL, STONE]);
            with_test_world(world, || {
                note_level(s.level().level, 0);
                stacks::publish_test_items(&s, &[COAL, STONE]);
                s.whole_transactions = true;
                let (over, behind) = (above(AT, 1), [-1, 65, 0]);
                for (funnel, has, holds, after) in [
                    (FUNNEL, [(STONE, 3), (COAL, 5)], 4, ([3, 0], 9)),
                    (BRASS, [(STONE, 3), (COAL, 5)], 4, ([3, 0], 9)),
                    (BRASS, [(COAL, 40), (COAL, 10)], 1, ([25, 10], 16)),
                    (BRASS, [(COAL, 6), (COAL, 6)], 5, ([0, 1], 16)),
                    (BRASS, [(STONE, 3), (STONE, 5)], 4, ([3, 5], 4)),
                    (BRASS, [(COAL, 64), (COAL, 64)], 1, ([49, 64], 16)),
                    (BRASS, [(STONE, 64), (COAL, 40)], 0, ([48, 40], 16)),
                ] {
                    with_world(|w| w.dims[0] = Default::default());
                    s.dropped_stacks.clear();
                    block(&mut s, AT, EJECTOR, SLOTS);
                    charge(16);
                    if holds > 0 {
                        s.put_slot(AT, 0, Some(s.stack(COAL, holds)));
                        let held = create_engine::depot::Held::new(0, false);
                        with_world(|w| w.dims[0].depots.insert(AT, Some(held)));
                    }
                    depot(&mut s, behind, 0);
                    for (i, (item, n)) in has.into_iter().enumerate() {
                        s.put_slot(behind, i, Some(s.stack(item, n)));
                    }
                    block(&mut s, over, funnel, 0);
                    for _ in 0..200 {
                        s.game_time += 1;
                        funnel::tick_funnel(&mut s.level(), over);
                    }
                    let lv = s.level();
                    let left = [0, 1].map(|i| lv.slot(behind, i).map_or(0, |s| s.count()));
                    let coming = with_world(|w| {
                        let coming = w.depot_incoming(0, AT).iter();
                        coming.map(|i| u32::from(i.count)).sum::<u32>()
                    });
                    let coming = coming.unwrap();
                    let on = lv.slot(AT, 0).unwrap().count() + coming;
                    assert_eq!((left, on), after, "{funnel} {has:?} {holds}");
                    assert_eq!(fallen(&s), 0);
                }
            });
        },
    );
}

/// An ejector merges only onto what it can read.
#[test]
fn an_ejector_takes_nothing_beside_an_unknown_item() {
    shut(
        "an_ejector_takes_nothing_beside_an_unknown_item",
        |s, how| {
            block(s, AT, EJECTOR, SLOTS);
            charge(64);
            close(s, 0, how);
            let above = create_engine::depot::Held::new(0, false);
            for simulate in [true, false] {
                if simulate && how == Shut::Refused {
                    continue;
                }
                let left = arms::depot_insert(&mut s.level(), AT, COAL, 5, above, simulate);
                assert_eq!(left, 5, "{how:?} {simulate}");
            }
            assert_eq!(with_world(|w| w.depot_incoming(0, AT).len()), Some(0));
        },
    );
}

/// A millstone's slots, as the game hands them out: the input shows 5 and gives none, the first
/// output holds 20.
struct Mill([ItemResource; 2]);

impl ResourceHandler<ItemResource> for Mill {
    fn size(&self, _: &mut dyn ServerHost) -> usize {
        2
    }
    fn resource(&self, _: &mut dyn ServerHost, i: usize) -> Option<ItemResource> {
        Some(self.0[i].clone())
    }
    fn amount(&self, _: &mut dyn ServerHost, i: usize) -> u32 {
        [5, 20][i]
    }
    fn capacity(&self, _: &mut dyn ServerHost, _: usize, _: Option<&ItemResource>) -> u32 {
        64
    }
    fn insert_at(
        &self,
        _: &mut dyn ServerHost,
        _: &TransactionContext,
        _: usize,
        _: &ItemResource,
        _: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        Ok(0)
    }
    fn extract_at(
        &self,
        _: &mut dyn ServerHost,
        _: &TransactionContext,
        i: usize,
        _: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        Ok(amount.min([0, 20][i]))
    }
}

/// `ItemHelper.extract` passes over a slot that gives nothing.
#[test]
fn a_slot_that_gives_nothing_holds_nothing_up() {
    isolated_assembly(
        "glue::logistics::refused_tests::a_slot_that_gives_nothing_holds_nothing_up",
        || {
            let (mut s, _world) = TestServer::with_create(&BLOCKS, &[COAL, STONE]);
            for (input, most, exact, gives) in [
                (STONE, 64, false, 20),
                (STONE, 3, false, 3),
                (STONE, 5, true, 5),
                (STONE, 21, true, 0),
                (COAL, 64, false, 20),
                (COAL, 25, true, 0),
            ] {
                let mill = Mill([input, COAL].map(|i| ItemResource::of(&s.stack(i, 1))));
                let got = items::extract_matching(&mut s.level(), &mill, |_, _| true, most, exact);
                let got = got.map(|g| (items::id_of(&s, &g), g.count()));
                let want = (gives > 0).then(|| (COAL.to_owned(), gives));
                assert_eq!(got, want, "{input} {most} {exact}");
            }
        },
    );
}

/// Several blocks' slots in one write: all of them, or none.
#[test]
fn a_write_of_several_blocks_is_whole() {
    shut("a_write_of_several_blocks_is_whole", |s, how| {
        let near = [2, 64, 0];
        block(s, near, CHUTE, 1);
        block(s, AT, CHUTE, 1);
        close(s, 0, how);
        let one = Some(s.stack(COAL, 1));
        let writes = [(near, 0, one.clone()), (AT, 0, one)];
        assert!(!s.level().set_slots_at(&writes), "{how:?}");
        assert_eq!(coal(s, near, 1), 0, "{how:?}");
        assert!(s.level().set_slots_at(&writes[..1]));
    });
}
