//! Structures on structures: windmills that ride along (`disassembleForMovement`), cart assemblers
//! under a structure, and what a carried bearing holds upright (`StabilizedContraption`).

use super::log;
use super::log_tests::{Kinds, OWN_KIND, came};
use crate::glue::persist;
use crate::glue::server::update_all;
use crate::glue::trains::test_server::{
    AIR, ASSEMBLER_EAST_WEST, BEARING_UP, BlockUse, MOTOR_UP, SLIME, STONE, TestServer,
    isolated_assembly,
};
use crate::glue::world::{note_level, with_test_world, with_world};
use crate::platform::{ModEntry, dispatch_chunk_load};
use create_engine::glue::Glue;
use create_engine::kinetics::Dir;
use create_engine::world::BearingKind;

const WINDMILL: &str = "create:windmill_bearing[facing=up]";
const SAIL: &str = "create:white_sail[facing=up]";
const PLAYER: u128 = 7;
const MOTOR_AT: [i32; 3] = [8, 63, 8];
const BEARING: [i32; 3] = [8, 64, 8];
const HUB: [i32; 3] = [8, 65, 8];
const MILL: [i32; 3] = [9, 65, 8];
/// The sails are a row along z over the windmill, with a stone at its end.
const SAILS: std::ops::Range<i32> = 8..17;

fn run(test: &str, body: fn(&mut TestServer)) {
    let test = format!("glue::contraptions::stacked_tests::{test}");
    isolated_assembly(&test, || {
        let addon = ModEntry::new("mymod", Box::new(Kinds));
        let states = [(WINDMILL, 0), (SAIL, 0)];
        let (mut s, world) = TestServer::with_create_and_addon(&states, &[], Some(addon));
        with_test_world(world, || {
            note_level(s.level().level, 0);
            s.saves_apart = true;
            for name in [BEARING_UP, MOTOR_UP, WINDMILL] {
                s.entity_block(name, *OWN_KIND.get().unwrap());
            }
            s.tag_block("create:windmill_sails", SAIL);
            log::world_opened(&s);
            for chunk in [[0, 0], [0, 1]] {
                dispatch_chunk_load(&mut s, "minecraft:overworld", chunk, false);
            }
            persist::publish(&mut s.level());
            s.join(PLAYER);
            body(&mut s);
        });
    });
}

fn set(s: &mut TestServer, pos: [i32; 3], name: &str) {
    let state = s.state(name);
    if s.level().block_state(pos) == Some(state) {
        return;
    }
    assert!(s.level().set_state(pos, state, update_all()), "{name}");
    came(s, pos);
}

fn ticks(s: &mut TestServer, n: usize) {
    for _ in 0..n {
        s.server_tick(true, &["minecraft:overworld"]);
    }
}

/// How many blocks `name` stand in the world.
fn standing(s: &TestServer, name: &str) -> usize {
    let state = s.state(name);
    s.blocks.values().filter(|b| **b == state).count()
}

/// How many the structure of the bearing at `pos` has.
fn riding(s: &TestServer, pos: [i32; 3], name: &str) -> usize {
    let state = super::num(s.state(name));
    let blocks = with_world(|w| w.dims[0].windmills.get(&pos).map(|m| m.blocks.clone()));
    let blocks = blocks.flatten().unwrap_or_default();
    blocks.iter().filter(|(_, b)| *b == state).count()
}

fn sails_turning(pos: [i32; 3]) -> Option<u32> {
    with_world(|w| {
        let mill = w.dims[0].windmills.get(&pos)?;
        (mill.kind == BearingKind::Windmill).then_some(mill.sails)
    })
    .flatten()
}

fn mill(s: &mut TestServer) {
    set(s, BEARING, BEARING_UP);
    set(s, HUB, SLIME);
    set(s, MILL, WINDMILL);
    for z in SAILS {
        set(s, [MILL[0], MILL[1] + 1, z], SAIL);
    }
    let uses: &[BlockUse] = &[|h, _, c| super::bearings::use_windmill(h, c)];
    let hit = (MILL, Dir::East, [10.0, 65.05, 8.05]);
    s.click(PLAYER, None, hit, uses);
    ticks(s, 2);
    assert_eq!(sails_turning(MILL), Some(9));
    assert_eq!(standing(s, SAIL), 0);
}

#[test]
fn a_windmill_on_a_structure_takes_its_sails_along_and_turns_on_where_it_lands() {
    run(
        "a_windmill_on_a_structure_takes_its_sails_along_and_turns_on_where_it_lands",
        |s| {
            mill(s);
            set(s, MOTOR_AT, MOTOR_UP);
            ticks(s, 3);
            assert_eq!(sails_turning(MILL), None);
            assert_eq!([SAIL, WINDMILL].map(|b| riding(s, BEARING, b)), [9, 1]);
            assert_eq!([SAIL, WINDMILL].map(|b| standing(s, b)), [0, 0]);
            set(s, MOTOR_AT, AIR);
            ticks(s, 4);
            let at = with_world(|w| w.dims[0].windmills.keys().copied().collect::<Vec<_>>());
            let at = at.unwrap_or_default();
            assert_eq!(at.len(), 1, "{at:?}");
            assert_eq!(sails_turning(at[0]), Some(9));
            assert_eq!([SAIL, WINDMILL].map(|b| standing(s, b)), [0, 1]);
        },
    );
}

#[test]
fn a_windmill_on_what_refuses_to_go_turns_on_with_all_its_sails() {
    run(
        "a_windmill_on_what_refuses_to_go_turns_on_with_all_its_sails",
        |s| {
            mill(s);
            // Enough for the sails, not for what carries them too.
            crate::glue::config::set_rules(create_engine::config::Server {
                max_blocks_moved: 10,
                ..Default::default()
            });
            set(s, MOTOR_AT, MOTOR_UP);
            ticks(s, 5);
            assert_eq!(riding(s, BEARING, SLIME), 0);
            assert_eq!(sails_turning(MILL), Some(9));
            assert_eq!([SAIL, WINDMILL].map(|b| standing(s, b)), [0, 1]);
        },
    );
}

/// It is one of its blocks then, which only a cart's structure may take along
/// (`MountedContraption.movementAllowed`), and only where a cart stands in it.
#[test]
fn a_structure_on_a_cart_assembler_stays_where_it_is() {
    run("a_structure_on_a_cart_assembler_stays_where_it_is", |s| {
        let block = crate::platform::PushReaction::Immoveable;
        s.push_reactions.insert(s.state(ASSEMBLER_EAST_WEST), block);
        set(s, BEARING, BEARING_UP);
        set(s, HUB, SLIME);
        set(s, [9, 65, 8], STONE);
        set(s, [9, 64, 8], ASSEMBLER_EAST_WEST);
        set(s, MOTOR_AT, MOTOR_UP);
        ticks(s, 3);
        let blocks = [SLIME, STONE, ASSEMBLER_EAST_WEST];
        assert_eq!(blocks.map(|b| standing(s, b)), [1; 3]);
        for (at, name) in [([9, 64, 8], AIR), (MOTOR_AT, AIR), (MOTOR_AT, MOTOR_UP)] {
            set(s, at, name);
            ticks(s, 3);
        }
        assert_eq!(riding(s, BEARING, STONE), 1, "it goes without");
    });
}

/// The cells `name` stands at.
fn cells(s: &TestServer, name: &str) -> Vec<[i32; 3]> {
    let state = s.state(name);
    let all = s.blocks.iter().filter(|(_, b)| **b == state);
    let mut all: Vec<_> = all.map(|(p, _)| *p).collect();
    all.sort_unstable();
    all
}

const CARRIED: [i32; 3] = [9, 65, 8];

fn wheel(s: &mut TestServer) {
    set(s, BEARING, BEARING_UP);
    set(s, HUB, SLIME);
    set(s, CARRIED, BEARING_UP);
    set(s, [9, 66, 8], STONE);
    set(s, [10, 66, 8], SAIL);
    with_world(|w| w.dims[0].glue.push(Glue::span([9, 66, 8], [10, 66, 8])));
}

#[test]
fn what_a_carried_bearing_holds_rides_round_without_turning() {
    run(
        "what_a_carried_bearing_holds_rides_round_without_turning",
        |s| {
            wheel(s);
            set(s, MOTOR_AT, MOTOR_UP);
            ticks(s, 3);
            let blocks = |s: &TestServer| [STONE, SAIL].map(|b| standing(s, b));
            assert_eq!(blocks(s), [0, 0]);
            assert_eq!(riding(s, BEARING, STONE), 0);
            let held = with_world(|w| w.dims[0].cabins[0].blocks.clone()).unwrap();
            assert_eq!(held.len(), 2);
            let turned = |s: &TestServer| {
                let now = s.game_time;
                let angle = with_world(|w| {
                    w.dims[0]
                        .windmills
                        .get(&BEARING)
                        .map(|m| m.turn.angle_at(now))
                });
                f64::from(angle.flatten().unwrap()).abs()
            };
            while turned(s) < 88.0 {
                ticks(s, 1);
            }
            set(s, MOTOR_AT, AIR);
            ticks(s, 3);
            assert_eq!(blocks(s), [1, 1]);
            let bearing = cells(s, BEARING_UP).into_iter().find(|p| *p != BEARING);
            let [x, y, z] = bearing.unwrap();
            assert_eq!((x, (z - 8).abs()), (8, 1), "a quarter round");
            assert_eq!(cells(s, STONE), [[x, y + 1, z]]);
            assert_eq!(cells(s, SAIL), [[x + 1, y + 1, z]], "it still points east");
        },
    );
}

#[test]
fn a_cabin_whose_structure_is_gone_comes_down_where_it_is() {
    run(
        "a_cabin_whose_structure_is_gone_comes_down_where_it_is",
        |s| {
            wheel(s);
            set(s, MOTOR_AT, MOTOR_UP);
            ticks(s, 3);
            with_world(|w| w.dims[0].windmills.remove(&BEARING));
            ticks(s, 2);
            assert_eq!([STONE, SAIL].map(|b| standing(s, b)), [1, 1]);
            assert_eq!(with_world(|w| w.dims[0].cabins.len()), Some(0));
        },
    );
}

/// `StabilizedBearingMovementBehaviour`: a saw at work in a cabin holds the wheel.
#[test]
fn a_cabin_whose_actors_stall_holds_what_it_rides_on() {
    run("a_cabin_whose_actors_stall_holds_what_it_rides_on", |s| {
        wheel(s);
        set(s, MOTOR_AT, MOTOR_UP);
        ticks(s, 3);
        let stalled = || with_world(|w| w.dims[0].windmills[&BEARING].stalled);
        for held in [true, false] {
            with_world(|w| w.dims[0].cabins[0].carried.stalled = held);
            ticks(s, 2);
            assert_eq!(stalled(), Some(held));
        }
    });
}

/// `Stalled` in `AbstractContraptionEntity.writeAdditional`: what it rides on doesn't move off as
/// the world opens.
#[test]
fn a_cabin_whose_actors_stall_does_so_as_it_is_read_back() {
    run(
        "a_cabin_whose_actors_stall_does_so_as_it_is_read_back",
        |s| {
            wheel(s);
            set(s, MOTOR_AT, MOTOR_UP);
            while with_world(|w| w.dims[0].cabins.is_empty()) == Some(true) {
                ticks(s, 1);
            }
            let spare = || with_world(|w| w.dims[0].cabins[0].carried.spare_ticks);
            assert!(spare().is_some_and(|t| t > 1), "it hurts nobody at first");
            ticks(s, 2);
            for held in [true, false] {
                with_world(|w| w.dims[0].cabins[0].carried.stalled = held);
                let saved = super::cabins::to_nbt(&s.level(), BEARING);
                with_world(|w| w.dims[0].cabins.clear());
                super::cabins::from_nbt(&s.level(), BEARING, saved.as_ref());
                assert_eq!(super::cabins::stall(0, BEARING), held);
                assert_eq!(spare(), Some(create_engine::actors::SPARE_TICKS));
            }
        },
    );
}

/// A cart's cabin lands turned as the cart is, but not one under a bearing that stands upright.
#[test]
fn a_cart_s_cabin_lands_turned_if_its_bearing_lies_on_its_side() {
    use super::cabins;
    use create_engine::cabin::{Cabin, Mount};
    run(
        "a_cart_s_cabin_lands_turned_if_its_bearing_lies_on_its_side",
        |s| {
            let states = [STONE, SAIL].map(|b| super::num(s.state(b)));
            for (facing, sail) in [(Dir::Up, [9, 70, 8]), (Dir::South, [8, 70, 7])] {
                let on = Mount {
                    parent: [i32::MIN + 2, 0, 1],
                    hand: 0,
                    front: [0; 3],
                    facing,
                };
                let cabin = Cabin {
                    key: create_engine::cabin::fresh_key(on, 0, |_| false),
                    on,
                    blocks: vec![([0; 3], states[0]), ([1, 0, 0], states[1])],
                    carried: Default::default(),
                };
                with_world(|w| w.dims[0].cabins.push(cabin));
                cabins::land_later(0, on.parent, 90, |_| [8, 70, 8]);
                cabins::land_waiting(&mut s.level());
                assert_eq!(cells(s, STONE), [[8, 70, 8]]);
                assert_eq!(cells(s, SAIL), [sail], "{facing:?}");
                for at in [[8, 70, 8], sail] {
                    set(s, at, AIR);
                }
            }
        },
    );
}

/// `isPassengerOfSameVehicle` holds for a cabin's actors, but it rides no vehicle itself
/// (`onMinecartContraption`).
#[test]
fn a_cabin_s_actors_leave_the_cart_alone_and_ride_none() {
    use super::actors::{leaves_alone, on_minecart, on_vehicle, sparing};
    let carrier = create_engine::deployer::Carrier::Controlled;
    assert!(on_vehicle(&[5], carrier, || on_minecart() && leaves_alone(5)));
    sparing(Some(5), || {
        assert!(leaves_alone(5));
        assert!(!on_minecart());
    });
    sparing(None, || assert!(!leaves_alone(5)));
    assert!(!leaves_alone(5));
}
