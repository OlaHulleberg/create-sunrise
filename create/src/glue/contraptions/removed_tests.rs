//! Anchors that go while they move: their structures back at the level's next turn, or as the
//! world is saved before it.

use super::bearings::tick_gantries;
use super::{num, put_back_removed, save_removed};
use crate::glue::server::update_all;
use crate::glue::trains::test_server::{
    AIR, BEARING_UP, HEAD_EAST, PISTON_EAST_MOVING, ROPE_PULLEY_X, SLIME, STONE, TestServer,
    isolated_assembly,
};
use crate::glue::world::{note_level, with_test_world, with_world};
use crate::platform::prelude::BlockStatesHost as _;
use create_engine::bearing::Turn;
use create_engine::kinetics::{Axis, Dir};
use create_engine::lifts::RunningClock;
use create_engine::world::{BearingKind, Moving, Windmill};

const WINDMILL: &str = "create:windmill_bearing[facing=up]";
const CLOCK: &str = "create:clockwork_bearing[facing=up]";
const ELEVATOR: &str = "create:elevator_pulley[facing=south]";

const AT: [i32; 3] = [4, 64, 4];

fn run(test: &str, body: fn(&mut TestServer)) {
    isolated_assembly(
        &format!("glue::contraptions::removed_tests::{test}"),
        || {
            let extra = [(WINDMILL, 0), (CLOCK, 0), (ELEVATOR, 0)];
            let (mut s, world) = TestServer::with_create(&extra, &[]);
            with_test_world(world, || {
                note_level(s.level().level, 0);
                body(&mut s);
            });
        },
    );
}

fn set(s: &mut TestServer, pos: [i32; 3], name: &str) {
    let state = s.state(name);
    assert!(s.level().set_state(pos, state, update_all()));
}

fn block(s: &mut TestServer, pos: [i32; 3]) -> String {
    let state = s.level().block_state(pos).unwrap();
    s.block_state_string(state).unwrap()
}

/// `anchor` at `pos` with a stone out on it; where the stone goes back to.
fn moving(s: &mut TestServer, anchor: &str, pos: [i32; 3]) -> [i32; 3] {
    set(s, pos, anchor);
    let stone = num(s.state(STONE));
    let [x, y, z] = pos;
    let turning = |kind, o, angle| Windmill {
        blocks: vec![(o, stone)],
        sails: 8,
        clockwise: true,
        kind,
        turn: Turn {
            angle,
            ..Turn::default()
        },
        stalled: false,
        extras: Default::default(),
    };
    with_world(|w| {
        let d = &mut w.dims[0];
        match anchor {
            BEARING_UP => {
                let w = turning(BearingKind::Mechanical, [1, 1, 0], 88.0);
                d.windmills.insert(pos, w);
                let [a, b, c] = create_engine::contraption::rotate([1, 0, 0], 90, Axis::Y);
                [x + a, y + 1 + b, z + c]
            }
            WINDMILL => {
                let w = turning(BearingKind::Windmill, [0, 1, 0], 88.0);
                d.windmills.insert(pos, w);
                [x, y + 1, z]
            }
            CLOCK => {
                let clock = RunningClock {
                    clock: Default::default(),
                    facing: Dir::Up,
                    rpm: 4.0,
                    hour: vec![([0, 1, 0], stone)],
                    minute: None,
                };
                d.lifts.clocks.insert(pos, clock);
                [x, y + 1, z]
            }
            ROPE_PULLEY_X => {
                let blocks = vec![([0, 0, 0], stone)];
                let mut p = create_engine::pulley::Pulley::new([x, y - 1, z], 0, 9, blocks);
                p.offset = 2.4;
                d.lifts.pulleys.insert(pos, p);
                [x, y - 3, z]
            }
            ELEVATOR => {
                let column = create_engine::elevator::column_of([x + 1, 0, z], Dir::West);
                let blocks = vec![([0, 0, 0], stone)];
                let anchor = [x, y - 3, z];
                let e = create_engine::elevator::Elevator::new(y, anchor, 2, 9, column, 0, blocks);
                d.lifts.elevators.insert(pos, e);
                [x, y - 3, z]
            }
            _ => panic!("{anchor}"),
        }
    })
    .unwrap()
}

const ANCHORS: [&str; 5] = [BEARING_UP, WINDMILL, CLOCK, ROPE_PULLEY_X, ELEVATOR];

/// Each goes back at the level's next turn, with nothing of the game running (a frozen one), where
/// Create's `remove` puts it; once. A save from another level leaves it waiting for that turn.
#[test]
fn a_removed_anchor_s_structure_goes_back_at_the_next_turn() {
    run(
        "a_removed_anchor_s_structure_goes_back_at_the_next_turn",
        |s| {
            let mut back = Vec::new();
            for (i, anchor) in (0..).zip(ANCHORS) {
                back.push(moving(s, anchor, [16 * i, 64, 4]));
            }
            for i in 0..5 {
                set(s, [16 * i, 64, 4], AIR);
            }
            s.writes.clear();
            s.parked = true;
            save_removed(s);
            assert!(s.writes.is_empty());
            s.parked = false;
            for _ in 0..2 {
                put_back_removed(&mut s.level());
            }
            let written: Vec<_> = s.writes.iter().map(|w| w.0).collect();
            assert_eq!(written, back);
            for (p, anchor) in back.into_iter().zip(ANCHORS) {
                assert_eq!(block(s, p), STONE, "{anchor}");
            }
        },
    );
}

/// A landing breaks another moving bearing, and that one's a third: all land at once.
#[test]
fn a_landing_that_breaks_a_moving_anchor_lands_that_one_s_too() {
    run(
        "a_landing_that_breaks_a_moving_anchor_lands_that_one_s_too",
        |s| {
            let [x, y, z] = AT;
            for i in 0..3 {
                moving(s, WINDMILL, [x, y + i, z]);
            }
            set(s, AT, AIR);
            put_back_removed(&mut s.level());
            for i in 1..4 {
                assert_eq!(block(s, [x, y + i, z]), STONE, "{i}");
            }
            let broken: Vec<_> = (1..3).map(|i| ([x, y + i, z], true)).collect();
            assert_eq!(s.destroyed, broken);
        },
    );
}

/// A cell written since the anchor went stays as written, and the block that stood there drops.
#[test]
fn what_is_written_after_an_anchor_went_stays() {
    run("what_is_written_after_an_anchor_went_stays", |s| {
        for anchor in ANCHORS {
            let back = moving(s, anchor, AT);
            set(s, AT, AIR);
            set(s, back, SLIME);
            with_world(|w| w.removed_anchor_written(0, back));
            put_back_removed(&mut s.level());
            assert_eq!(block(s, back), SLIME, "{anchor}");
            assert!(s.destroyed.is_empty(), "{anchor}: {:?}", s.destroyed);
            set(s, back, AIR);
        }
    });
}

/// `Level.setBlock` loads the chunk it writes to.
#[test]
fn a_structure_goes_back_into_a_column_that_is_not_loaded() {
    run(
        "a_structure_goes_back_into_a_column_that_is_not_loaded",
        |s| {
            // At 270°, a block out to the east of a bearing at its column's edge is beyond it.
            let anchor = [4, 64, 0];
            let back = moving(s, BEARING_UP, anchor);
            assert_eq!(back, [4, 65, -1]);
            set(s, anchor, AIR);
            s.unloaded.insert([0, -1]);
            put_back_removed(&mut s.level());
            assert!(!s.unloaded.contains(&[0, -1]));
            assert_eq!(block(s, back), STONE);
        },
    );
}

/// A removed piston lands between two others as they went: the last one's stone takes the cell.
#[test]
fn anchors_go_back_in_the_order_they_went() {
    run("anchors_go_back_in_the_order_they_went", |s| {
        let [x, y, z] = AT;
        moving(s, CLOCK, AT);
        let piston = [x - 1, y + 1, z];
        set(s, piston, PISTON_EAST_MOVING);
        let (head, slime) = (num(s.state(HEAD_EAST)), num(s.state(SLIME)));
        with_world(|w| {
            let m = Moving {
                anchor: piston,
                blocks: vec![([0, 0, 0], head), ([1, 0, 0], slime)],
                facing: Some(Dir::East),
                range: 1,
                ..Moving::default()
            };
            w.dims[0].pistons.insert(piston, m);
        });
        set(s, AT, AIR);
        set(s, piston, AIR);
        put_back_removed(&mut s.level());
        assert_eq!(block(s, [x, y + 1, z]), SLIME);
        assert_eq!(s.destroyed, [([x, y + 1, z], true)]);
    });
}

/// A gantry comes apart where its column is loaded, its start's column with it, so that one no
/// longer holds it as saved.
#[test]
fn a_gantry_waits_for_its_column_and_lands_with_its_start_s() {
    run(
        "a_gantry_waits_for_its_column_and_lands_with_its_start_s",
        |s| {
            let stone = num(s.state(STONE));
            let gantry = create_engine::gantry::Moving {
                start: [15, 64, 4],
                carriage_facing: Dir::Up,
                shaft_facing: Dir::East,
                offset: 2.0,
                per_tick: 0.0,
                blocks: vec![([0, 1, 0], stone)],
                carried: Default::default(),
                limit: None,
            };
            with_world(|w| w.dims[0].gantries.push(gantry));
            s.unloaded.extend([[0, 0], [1, 0]]);
            tick_gantries(&mut s.level());
            assert!(s.writes.is_empty());
            s.unloaded.remove(&[1, 0]);
            tick_gantries(&mut s.level());
            assert!(s.unloaded.is_empty());
            assert_eq!(block(s, [17, 65, 4]), STONE);
            assert_eq!(with_world(|w| w.dims[0].gantries.len()), Some(0));
        },
    );
}
