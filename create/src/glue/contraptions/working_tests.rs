//! Working blocks on every kind of structure: when they work, wait and stop, and what a save keeps
//! of them.

use super::log_tests::{Kinds, OWN_KIND, came, dies, write};
use super::{bearings, lifts, log};
use crate::api::contraptions::{MovementEvent, register_movement_behaviour};
use crate::glue::persist;
use crate::glue::server::update_all;
use crate::glue::trains::test_server::{
    AIR, BEARING_UP, GANTRY_CARRIAGE, GANTRY_END, GANTRY_MIDDLE, GANTRY_START, MOTOR, MOTOR_UP,
    PISTON_EAST, POLE_EAST, ROPE_PULLEY_X, STONE, TestServer, isolated_assembly,
};
use crate::glue::world::{note_level, with_test_world, with_world};
use crate::platform::{Hooks, ModEntry, Registrar, RegistrationContext, dispatch_chunk_load};
use create_engine::glue::Glue;
use create_engine::world::Dimension;
use std::cell::RefCell;

const CLOCK_UP: &str = "create:clockwork_bearing[facing=up]";
/// Another mod's working block.
const BENCH: &str = "example:bench";
const DRILL_EAST: &str = "create:mechanical_drill[facing=east]";
const DRILL_DOWN: &str = "create:mechanical_drill[facing=down]";
const DRILL_UP: &str = "create:mechanical_drill[facing=up]";
const DRILL_WEST: &str = "create:mechanical_drill[facing=west]";
const DESK_BELL: &str = "create:desk_bell[facing=up,powered=false]";
const ELEVATOR: &str = "create:elevator_pulley[facing=south]";
const CONTACT: &str = "create:redstone_contact[facing=west,powered=false,powering=false]";
const CONTACT_EAST: &str = "create:redstone_contact[facing=east,powered=false,powering=false]";
const CONTACT_LIT: &str = "create:redstone_contact[facing=east,powered=true,powering=false]";
const OBSIDIAN: &str = "minecraft:obsidian";
const CRANK: &str = "create:hand_crank[facing=west]";
const COLUMNS: [[i32; 2]; 2] = [[0, 0], [1, 0]];

#[derive(Clone, Copy, Debug, PartialEq)]
struct Call {
    event: MovementEvent,
    local: [i32; 3],
    /// Whether the block stands where it was carried to.
    stands: bool,
}

thread_local! {
    static CALLS: RefCell<Vec<Call>> = const { RefCell::new(Vec::new()) };
}

fn calls() -> Vec<Call> {
    CALLS.take()
}

struct Bench;

#[crate::platform::__subscriptions]
impl Hooks for Bench {
    fn register(&self, r: &mut dyn Registrar, context: &RegistrationContext) {
        Kinds.register(r, context);
        r.block_key(BENCH);
        r.block_key(OBSIDIAN);
        register_movement_behaviour(r, BENCH, |host, at, event| {
            let cell = at.position.map(|v| v.floor() as i32);
            CALLS.with_borrow_mut(|c| {
                c.push(Call {
                    event,
                    local: at.local,
                    stands: at.level.block_state(&*host, cell) == Some(at.state),
                });
            });
        })
        .unwrap();
    }
}

fn run(test: &str, body: fn(&mut TestServer)) {
    isolated_assembly(
        &format!("glue::contraptions::working_tests::{test}"),
        || {
            let states = [
                (CLOCK_UP, 0),
                (BENCH, 0),
                (DRILL_EAST, 0),
                (DRILL_DOWN, 1),
                (DRILL_UP, 2),
                (DRILL_WEST, 3),
                (DESK_BELL, 0),
                (OBSIDIAN, 0),
                (ELEVATOR, 0),
                (CONTACT, 0),
                (CONTACT_EAST, 1),
                (CONTACT_LIT, 2),
                (CRANK, 0),
            ];
            let addon = ModEntry::new("example", Box::new(Bench));
            let (mut s, world) = TestServer::with_create_and_addon(&states, &[], Some(addon));
            with_test_world(world, || {
                note_level(s.level().level, 0);
                s.saves_apart = true;
                for name in [
                    BEARING_UP,
                    CLOCK_UP,
                    PISTON_EAST,
                    ROPE_PULLEY_X,
                    MOTOR,
                    MOTOR_UP,
                    GANTRY_START,
                    GANTRY_MIDDLE,
                    GANTRY_END,
                    GANTRY_CARRIAGE,
                    CRANK,
                ] {
                    s.entity_block(name, *OWN_KIND.get().unwrap());
                }
                log::world_opened(&s);
                for chunk in COLUMNS {
                    dispatch_chunk_load(&mut s, "minecraft:overworld", chunk, false);
                }
                persist::publish(&mut s.level());
                body(&mut s);
            });
        },
    );
}

fn set(s: &mut TestServer, pos: [i32; 3], name: &str) {
    let state = s.state(name);
    if s.level().block_state(pos) == Some(state) {
        return;
    }
    assert!(s.level().set_state(pos, state, update_all()), "{name}");
    came(s, pos);
}

fn motor(s: &mut TestServer, pos: [i32; 3], name: &str, rpm: i32) {
    set(s, pos, name);
    with_world(|w| w.read_motor_setting(0, pos, rpm));
}

fn tick(s: &mut TestServer) {
    s.server_tick(true, &["minecraft:overworld"]);
}

/// Ticks until `done`, at most `most`.
fn until(s: &mut TestServer, most: usize, done: impl Fn(&TestServer) -> bool) -> usize {
    for n in 0..most {
        if done(s) {
            return n;
        }
        tick(s);
    }
    panic!("not within {most} ticks");
}

fn dim<T>(f: impl FnOnce(&Dimension) -> T) -> T {
    with_world(|w| f(&w.dims[0])).unwrap()
}

/// The game saves every column and is killed; the world opens again.
fn killed(s: &mut TestServer) {
    let [a, b] = COLUMNS.map(|c| write(s, c));
    bearings::forget();
    lifts::forget();
    dies(s, COLUMNS, &[&a, &b]);
}

const POLE: [i32; 3] = [0, 64, 0];
const PISTON: [i32; 3] = [1, 64, 0];
const PUSHED: [i32; 3] = [2, 64, 0];
const PULLEY: [i32; 3] = [5, 80, 8];
const HUNG: [i32; 3] = [5, 79, 8];
const BEARING: [i32; 3] = [3, 64, 12];
const CLOCK: [i32; 3] = [10, 64, 12];
const CARRIAGE: [i32; 3] = [11, 71, 4];

fn below([x, y, z]: [i32; 3]) -> [i32; 3] {
    [x, y - 1, z]
}

fn above([x, y, z]: [i32; 3], n: i32) -> [i32; 3] {
    [x, y + n, z]
}

fn piston(s: &mut TestServer, rpm: i32) {
    set(s, POLE, POLE_EAST);
    motor(s, below(PISTON), MOTOR_UP, rpm);
    set(s, PISTON, PISTON_EAST);
}

fn pulley(s: &mut TestServer) {
    motor(s, [4, 80, 8], MOTOR, 16);
    set(s, PULLEY, ROPE_PULLEY_X);
}

fn upright(s: &mut TestServer, pos: [i32; 3], name: &str, rpm: i32) {
    motor(s, below(pos), MOTOR_UP, rpm);
    set(s, pos, name);
}

fn gantry(s: &mut TestServer, rpm: i32) {
    motor(s, [8, 70, 4], MOTOR, rpm);
    set(s, [9, 70, 4], GANTRY_START);
    for x in 10..14 {
        set(s, [x, 70, 4], GANTRY_MIDDLE);
    }
    set(s, [14, 70, 4], GANTRY_END);
    set(s, CARRIAGE, GANTRY_CARRIAGE);
}

/// `AbstractContraptionEntity.disassemble`: `Contraption.stop` comes before `addBlocksToWorld`.
#[test]
fn every_structure_stops_its_working_blocks_before_they_stand_again() {
    run(
        "every_structure_stops_its_working_blocks_before_they_stand_again",
        |s| {
            let benches = [
                PUSHED,
                HUNG,
                above(BEARING, 1),
                above(CLOCK, 1),
                above(CLOCK, 2),
                above(CARRIAGE, 1),
            ];
            for at in benches {
                set(s, at, BENCH);
            }
            piston(s, -16);
            pulley(s);
            upright(s, BEARING, BEARING_UP, 16);
            upright(s, CLOCK, CLOCK_UP, 16);
            gantry(s, 16);
            until(s, 10, |_| {
                dim(|d| {
                    let l = &d.lifts;
                    let two = l.clocks.get(&CLOCK).is_some_and(|c| c.minute.is_some());
                    d.pistons.len() + l.pulleys.len() + d.windmills.len() + d.gantries.len() == 4
                        && two
                })
            });
            for _ in 0..3 {
                tick(s);
            }
            for at in [
                below(PISTON),
                [4, 80, 8],
                below(BEARING),
                below(CLOCK),
                [8, 70, 4],
            ] {
                set(s, at, AIR);
            }
            let bench = s.state(BENCH);
            let standing = move |s: &TestServer| s.blocks.values().filter(|b| **b == bench).count();
            until(s, 100, |s| standing(s) == benches.len());
            let calls = calls();
            let count = |e| calls.iter().filter(|c| c.event == e).count();
            assert!(
                count(MovementEvent::StopMoving) >= benches.len(),
                "{calls:?}"
            );
            assert_eq!(
                count(MovementEvent::StartMoving),
                count(MovementEvent::StopMoving)
            );
            assert!(calls.iter().all(|c| !c.stands), "{calls:?}");
        },
    );
}

fn hands<T>(f: impl FnOnce(&create_engine::lifts::RunningClock) -> T) -> T {
    dim(|d| f(&d.lifts.clocks[&CLOCK]))
}

/// `ClockworkBearingBlockEntity`: each hand is a contraption of its own, whose working blocks tick,
/// and hold it alone.
#[test]
fn working_blocks_work_on_both_hands_of_a_clock() {
    run("working_blocks_work_on_both_hands_of_a_clock", |s| {
        set(s, above(CLOCK, 1), BENCH);
        set(s, above(CLOCK, 2), BENCH);
        upright(s, CLOCK, CLOCK_UP, 16);
        until(s, 10, |_| dim(|d| !d.lifts.clocks.is_empty()));
        calls();
        tick(s);
        let ticked: Vec<_> = calls().iter().map(|c| c.local).collect();
        assert!(
            ticked.contains(&[0, 1, 0]) && ticked.contains(&[0, 2, 0]),
            "{ticked:?}"
        );
    });
}

/// A drill on the minute hand against a stone holds that hand, breaks the stone, and goes on; the
/// stones' items are one each.
#[test]
fn a_drill_on_either_hand_holds_that_hand_and_breaks_its_stone() {
    run(
        "a_drill_on_either_hand_holds_that_hand_and_breaks_its_stone",
        |s| {
            for (hand, y) in [("hour", 1), ("minute", 2)] {
                set(s, above(CLOCK, 1), STONE);
                set(s, above(CLOCK, 2), STONE);
                set(s, above(CLOCK, y), DRILL_EAST);
                let [x, cy, z] = CLOCK;
                let stones = [[x, cy + y, z + 1], [x, cy + y, z - 1]];
                for at in stones {
                    set(s, at, STONE);
                }
                s.day_time = 9_500;
                upright(s, CLOCK, CLOCK_UP, 16);
                until(s, 10, |_| dim(|d| !d.lifts.clocks.is_empty()));
                until(s, 400, |_| {
                    let held = hands(|c| c.clock.stalled);
                    assert!(!held[usize::from(hand == "hour")], "only its own hand");
                    held.contains(&true)
                });
                let of = |c: &create_engine::clock::Clock| {
                    if hand == "hour" { c.hour } else { c.minute }
                };
                let at = hands(|c| of(&c.clock));
                tick(s);
                assert_eq!(hands(|c| of(&c.clock)), at, "the {hand} hand waits");
                assert!(!s.cracks.is_empty());
                until(s, 400, |_| hands(|c| c.clock.stalled) == [false; 2]);
                assert_eq!(s.destroyed.len(), 1, "{:?}", s.destroyed);
                set(s, below(CLOCK), AIR);
                until(s, 5, |_| dim(|d| d.lifts.clocks.is_empty()));
                for y in 0..3 {
                    set(s, above(CLOCK, y), AIR);
                }
                for at in stones {
                    set(s, at, AIR);
                }
                s.destroyed.clear();
                s.cracks.clear();
            }
        },
    );
}

/// `MovementContext.writeToNBT` saves `Progress` and `Stall`: a dig cut off by a crash goes on
/// where it was on every structure, and the block breaks once.
#[test]
fn a_dig_goes_on_where_a_save_left_it() {
    run("a_dig_goes_on_where_a_save_left_it", |s| {
        let obsidian = s.state(OBSIDIAN);
        s.destroy_speeds.insert(obsidian, 40.0);
        let digs = [
            (PUSHED, DRILL_EAST, [4, 64, 0]),
            (HUNG, DRILL_DOWN, [5, 77, 8]),
            (above(BEARING, 1), DRILL_EAST, [3, 65, 11]),
            (above(CLOCK, 1), DRILL_EAST, [10, 65, 13]),
            (above(CLOCK, 2), DRILL_EAST, [10, 66, 13]),
            (above(CARRIAGE, 1), DRILL_EAST, [13, 72, 4]),
        ];
        for (at, drill, stone) in digs {
            set(s, at, drill);
            set(s, stone, OBSIDIAN);
        }
        s.day_time = 9_500;
        piston(s, -16);
        pulley(s);
        upright(s, BEARING, BEARING_UP, 16);
        upright(s, CLOCK, CLOCK_UP, 16);
        gantry(s, -16);
        let deep = |s: &TestServer| {
            digs.iter()
                .all(|d| s.cracks.get(&d.2).is_some_and(|c| *c >= 3))
        };
        until(s, 1500, deep);
        let before = s.cracks.clone();
        killed(s);
        s.cracks.clear();
        let seen = |s: &TestServer| digs.iter().all(|d| s.cracks.contains_key(&d.2));
        until(s, 400, seen);
        for (_, _, stone) in digs {
            assert!(
                s.cracks[&stone] >= before[&stone],
                "{stone:?} {before:?} {:?}",
                s.cracks
            );
        }
        until(s, 3000, |s| {
            digs.iter().all(|d| s.blocks.get(&d.2) != Some(&obsidian))
        });
        for (_, _, stone) in digs {
            let times = s.destroyed.iter().filter(|d| d.0 == stone).count();
            assert_eq!(times, 1, "{stone:?}");
        }
    });
}

/// A piston whose own drill breaks it (`tickActors` finds its entity gone): the structure lands
/// whole, with its glue, and its working blocks stop once.
#[test]
fn a_piston_its_own_drill_breaks_lands_with_all_it_carried() {
    run(
        "a_piston_its_own_drill_breaks_lands_with_all_it_carried",
        |s| {
            let top = |x| [x, 65, 0];
            for x in -1..=2 {
                set(s, top(x), STONE);
            }
            let behind = [-1, 64, 0];
            set(s, behind, DRILL_EAST);
            set(s, PUSHED, STONE);
            set(s, [2, 66, 0], BENCH);
            let glue = [
                Glue::span(PUSHED, [2, 66, 0]),
                Glue::span(top(-1), top(2)),
                Glue::span(behind, top(-1)),
            ];
            with_world(|w| w.dims[0].glue.extend(glue));
            piston(s, -16);
            until(s, 10, |_| dim(|d| !d.pistons.is_empty()));
            assert_eq!(dim(|d| d.glue.len()), 0, "the piston carries its glue");
            let piston = s.state(PISTON_EAST).block();
            until(s, 200, |s| {
                s.blocks.get(&PISTON).is_none_or(|b| b.block() != piston)
                    && dim(|d| d.pistons.is_empty() && d.removed_anchors.is_empty())
            });
            assert_eq!(dim(|d| d.glue.len()), 3, "its glue lands with it");
            let of = |s: &TestServer, name| {
                let state = s.state(name);
                s.blocks.values().filter(|b| **b == state).count()
            };
            let left = [STONE, DRILL_EAST, BENCH].map(|n| of(s, n));
            assert_eq!(left, [5, 1, 1]);
            let stops = calls()
                .iter()
                .filter(|c| c.event == MovementEvent::StopMoving && !c.stands)
                .count();
            assert_eq!(stops, 1);
        },
    );
}

/// `LinearActuatorBlockEntity.onSpeedChanged` stops the working blocks at once: a pulley that
/// keeps its structure, its hand crank let go of as its drill digs, has left off digging in what is
/// saved in that very tick.
#[test]
fn a_pulley_let_go_of_is_saved_with_its_drill_stopped() {
    run("a_pulley_let_go_of_is_saved_with_its_drill_stopped", |s| {
        let stone = [5, 77, 8];
        let crank = [4, 80, 8];
        let obsidian = s.state(OBSIDIAN);
        s.destroy_speeds.insert(obsidian, 50.0);
        set(s, HUNG, DRILL_DOWN);
        set(s, stone, OBSIDIAN);
        set(s, crank, CRANK);
        set(s, PULLEY, ROPE_PULLEY_X);
        let kind = create_engine::Block::RopePulley;
        super::set_scroll_option(&mut s.level(), PULLEY, kind, 2);
        let speed = || with_world(|w| w.speed(0, PULLEY)).flatten();
        let offset = || dim(|d| d.lifts.pulleys[&PULLEY].offset);
        let turn = |s: &mut TestServer| {
            with_world(|w| w.turn_crank(0, crank, true));
            tick(s);
        };
        for _ in 0..60 {
            turn(s);
        }
        assert!(s.cracks.contains_key(&stone));
        until(s, 20, |_| speed() == Some(0.0));
        killed(s);
        s.cracks.clear();
        let at = offset();
        for _ in 0..20 {
            turn(s);
        }
        assert!(offset() > at, "{} {at}", offset());
    });
}

/// `ControlledContraptionEntity.shouldActorTrigger`: a drill on the bearing's axis facing along it
/// reaches no new block, and works all the same.
#[test]
fn a_drill_on_a_bearing_s_axis_works() {
    run("a_drill_on_a_bearing_s_axis_works", |s| {
        set(s, above(BEARING, 1), DRILL_UP);
        set(s, above(BEARING, 2), OBSIDIAN);
        upright(s, BEARING, BEARING_UP, 16);
        until(s, 10, |_| dim(|d| !d.windmills.is_empty()));
        until(s, 300, |s| {
            s.destroyed.iter().any(|d| d.0 == above(BEARING, 2))
        });
    });
}

/// `GantryContraptionEntity.tickContraption` stops its working blocks as its shaft turns round or
/// stops: a drill lets go of its stone, and the gantry moves off.
#[test]
fn a_gantry_turned_round_lets_go_of_what_it_was_digging() {
    run(
        "a_gantry_turned_round_lets_go_of_what_it_was_digging",
        |s| {
            let stone = [13, 72, 4];
            let obsidian = s.state(OBSIDIAN);
            s.destroy_speeds.insert(obsidian, 50.0);
            set(s, stone, OBSIDIAN);
            set(s, above(CARRIAGE, 1), DRILL_EAST);
            gantry(s, -16);
            until(s, 100, |s| s.cracks.contains_key(&stone));
            let at = dim(|d| d.gantries[0].offset);
            with_world(|w| w.scroll_motor(0, [8, 70, 4], 31));
            for _ in 0..6 {
                tick(s);
            }
            assert!(s.cracks.is_empty(), "{:?}", s.cracks);
            assert!(dim(|d| d
                .gantries
                .first()
                .is_none_or(|g| (g.offset - at).abs() > 0.1)));
            assert_eq!(s.blocks.get(&stone), Some(&obsidian));
        },
    );
}

/// A gantry and a clock are written as they are when the game writes their column.
#[test]
fn a_gantry_and_a_clock_are_saved_where_they_are() {
    run("a_gantry_and_a_clock_are_saved_where_they_are", |s| {
        set(s, above(CARRIAGE, 1), BENCH);
        set(s, above(CLOCK, 1), BENCH);
        set(s, above(CLOCK, 2), BENCH);
        s.day_time = 9_500;
        upright(s, CLOCK, CLOCK_UP, 16);
        gantry(s, 1);
        until(s, 10, |_| {
            dim(|d| !d.lifts.clocks.is_empty() && !d.gantries.is_empty())
        });
        for _ in 0..6 {
            s.set_changed.clear();
            tick(s);
            assert!(s.set_changed.contains(&CLOCK), "its chunk is to be saved");
        }
        let now = || {
            (
                dim(|d| d.gantries[0].offset),
                hands(|c| (c.clock.hour, c.clock.minute)),
            )
        };
        let before = now();
        assert!(before.0 != 0.0 && before.1.0 != 0.0, "{before:?}");
        killed(s);
        assert_eq!(now(), before);
        let blocks = hands(|c| (c.hour.len(), c.minute.as_ref().map(|m| m.1.len())));
        assert_eq!(blocks, (1, Some(1)));
        calls();
        tick(s);
        let ticked = calls()
            .iter()
            .filter(|c| c.event == MovementEvent::Tick)
            .count();
        assert_eq!(ticked, 3, "all three benches work on");
    });
}

/// `LinearActuatorBlockEntity.addBehaviours`: another movement mode has a piston that waits for a
/// change of speed go on at once (`waitingForSpeedChange`).
#[test]
fn another_movement_mode_ends_a_piston_s_wait() {
    run("another_movement_mode_ends_a_piston_s_wait", |s| {
        set(s, PUSHED, STONE);
        with_world(|w| w.dims[0].scroll_options.insert(PISTON, 2));
        piston(s, -16);
        with_world(|w| w.dims[0].scroll_options.insert(PISTON, 2));
        until(s, 200, |_| {
            dim(|d| d.pistons.get(&PISTON).is_some_and(|m| m.waiting))
        });
        super::set_scroll_option(
            &mut s.level(),
            PISTON,
            create_engine::Block::MechanicalPiston,
            0,
        );
        assert!(!dim(|d| d.pistons[&PISTON].waiting));
        until(s, 5, |_| dim(|d| d.pistons.is_empty()));
    });
}

/// `BellMovementBehaviour`: a bell on a structure tolls as it starts, and as it stops.
#[test]
fn a_bell_tolls_as_its_structure_starts_and_stops() {
    run("a_bell_tolls_as_its_structure_starts_and_stops", |s| {
        set(s, PUSHED, DESK_BELL);
        piston(s, -16);
        until(s, 10, |_| dim(|d| !d.pistons.is_empty()));
        let tolls = |s: &TestServer| s.sounds.iter().filter(|n| n.contains("bell")).count();
        for _ in 0..3 {
            tick(s);
        }
        assert_eq!(tolls(s), 1, "{:?}", s.sounds);
        until(s, 100, |_| dim(|d| d.pistons.is_empty()));
        assert!(tolls(s) >= 2, "{:?}", s.sounds);
    });
}

/// `AbstractContraptionEntity.tick`: the working blocks of an elevator standing at its floor tick,
/// and stop as it comes apart.
#[test]
fn working_blocks_tick_on_a_parked_elevator() {
    run("working_blocks_tick_on_a_parked_elevator", |s| {
        let at = [4, 90, 4];
        set(s, below(at), CONTACT);
        set(s, below(below(at)), BENCH);
        with_world(|w| {
            let glue = Glue::span(below(at), below(below(at)));
            w.dims[0].glue.push(glue);
        });
        motor(s, [3, 90, 4], MOTOR, 16);
        set(s, at, ELEVATOR);
        tick(s);
        with_world(|w| w.dims[0].request_assembly(create_engine::Block::ElevatorPulley, at));
        until(s, 10, |_| dim(|d| d.lifts.elevators.contains_key(&at)));
        until(s, 400, |_| dim(|d| d.lifts.travelling.is_empty()));
        for _ in 0..3 {
            calls();
            tick(s);
            assert!(calls().iter().any(|c| c.event == MovementEvent::Tick));
        }
        set(s, at, AIR);
        until(s, 5, |_| dim(|d| d.removed_anchors.is_empty()));
        let stops = calls();
        let stops = stops
            .iter()
            .filter(|c| c.event == MovementEvent::StopMoving);
        assert!(stops.clone().count() > 0 && stops.clone().all(|c| !c.stands));
    });
}

/// `LinearActuatorBlockEntity.onSpeedChanged` stops the working blocks in the tick of the change,
/// and `ContactMovementBehaviour.deactivateLastVisitedContact` has the contact look a tick later.
#[test]
fn a_contact_goes_out_the_tick_after_its_structure_stopped() {
    run(
        "a_contact_goes_out_the_tick_after_its_structure_stopped",
        |s| {
            const STANDING: [i32; 3] = [4, 77, 8];
            set(s, HUNG, CONTACT);
            set(s, STANDING, CONTACT_EAST);
            pulley(s);
            let lit = |s: &TestServer| s.blocks.get(&STANDING) == Some(&s.state(CONTACT_LIT));
            until(s, 200, lit);
            motor(s, [4, 80, 8], MOTOR, 0);
            assert_eq!(until(s, 10, |s| !lit(s)), 2);
        },
    );
}
