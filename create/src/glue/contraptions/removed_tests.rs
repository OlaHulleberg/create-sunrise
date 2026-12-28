//! Anchors that go while they move: their structures back at the level's next turn, or as the
//! world is saved before it. And data saved of a structure that is there, read again.

use super::actors::{self, Stored};
use super::bearings::tick_gantries;
use super::{kept, num, put_back_removed, save_moving};
use crate::glue::persist;
use crate::glue::server::update_all;
use crate::glue::trains::test_server::{
    AIR, BEARING_UP, HEAD_EAST, PISTON_EAST_MOVING, ROPE_PULLEY_X, SLIME, STONE, TestServer,
    isolated_assembly,
};
use crate::glue::world::{note_level, with_test_world, with_world};
use crate::platform::prelude::BlockStatesHost as _;
use crate::platform::{
    BlockPos, BlockUpdateFlags, Compound, LevelDimension, Tag, dispatch_block_changed,
    dispatch_chunk_load, dispatch_server_stopping, dispatch_world_save_start,
};
use create_engine::bearing::Turn;
use create_engine::gantry::key;
use create_engine::kinetics::{Axis, Dir};
use create_engine::lifts::RunningClock;
use create_engine::world::{BearingKind, Moving, Windmill};

/// What is on disk once the game writes column `chunk`, but the change of the log it names
/// (`contraptions::log`).
fn written(s: &mut TestServer, chunk: [i32; 2], live: &Compound) -> Compound {
    let mut disk = persist::test_disk::written(s, chunk, live);
    disk.remove(&"changed".into());
    disk
}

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
        hinge: None,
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
                let e =
                    create_engine::elevator::Elevator::new(y, anchor, 2, 9, column, 0, blocks, 384);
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
            save_moving(s);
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

/// The end of the level's tick has the structure back, and leaves what the game told of writing
/// where it lands.
#[test]
fn the_level_s_turn_puts_a_structure_back_beside_what_the_game_wrote() {
    run(
        "the_level_s_turn_puts_a_structure_back_beside_what_the_game_wrote",
        |s| {
            let (there, free) = (AT, [AT[0], AT[1], AT[2] + 4]);
            let [taken, back] = [there, free].map(|p| moving(s, WINDMILL, p));
            set(s, there, AIR);
            set(s, free, AIR);
            set(s, taken, SLIME);
            let [air, slime] = [AIR, SLIME].map(|n| s.state(n));
            let [x, y, z] = taken;
            let flags = update_all();
            let at = BlockPos::new(x, y, z);
            let told = &s.level_view();
            dispatch_block_changed(told, LevelDimension::Overworld, at, air, slime, flags);
            s.server_tick(false, &["minecraft:overworld"]);
            assert_eq!([taken, back].map(|p| block(s, p)), [SLIME, STONE]);
        },
    );
}

/// The game's save has the structure back first, and its column written with it.
#[test]
fn a_save_puts_a_structure_back_and_writes_its_column() {
    run("a_save_puts_a_structure_back_and_writes_its_column", |s| {
        let back = moving(s, BEARING_UP, AT);
        with_world(|w| {
            let w = w.dims[0].windmills.get_mut(&AT).unwrap();
            w.extras.glue = vec![create_engine::glue::Glue::span([0, 1, 0], [1, 1, 0])];
        });
        set(s, AT, AIR);
        s.whole_transactions = true;
        dispatch_world_save_start(s, true);
        assert_eq!(block(s, back), STONE);
        let saved = persist::read(&mut s.level(), [0, 0]);
        assert!(saved.contains_key(&"create_glue".into()), "{saved:?}");
    });
}

const START: [i32; 3] = [15, 64, 4];
const ITEMS: [&str; 3] = [
    "minecraft:slime_ball",
    "minecraft:diamond",
    "minecraft:coal",
];

/// A gantry with a stone, `offset` blocks east of `start`.
pub(super) fn gantry(s: &TestServer, start: [i32; 3], offset: f32) {
    let nth = with_world(|w| w.dims[0].next_gantry(start)).unwrap();
    let gantry = create_engine::gantry::Moving {
        start,
        nth,
        carriage_facing: Dir::Up,
        shaft_facing: Dir::East,
        offset,
        per_tick: None,
        axis_motion: 0.0,
        blocks: vec![([0, 1, 0], num(s.state(STONE)))],
        carried: Default::default(),
        limit: None,
    };
    with_world(|w| w.dims[0].gantries.push(gantry));
}

/// What the only gantry from `start` goes by.
fn only(start: [i32; 3]) -> [i32; 3] {
    key(start, 1)
}

/// The structure keyed at `key` carries the first `n` of [`ITEMS`].
fn hold(s: &TestServer, key: [i32; 3], n: usize) {
    let mut slots = vec![None; ITEMS.len()];
    for (slot, item) in slots.iter_mut().zip(&ITEMS[..n]) {
        *slot = Some(s.stack_of(item, 1));
    }
    let stored = Stored {
        slots,
        internal: false,
        ..Stored::default()
    };
    actors::set_carried_storage(0, key, vec![([0, 1, 0], stored)]);
}

fn held(key: [i32; 3]) -> usize {
    actors::own_stacks(0, key).len()
}

/// Column 0 is written as it is now and let go.
fn column_goes(s: &mut TestServer) {
    persist::mark_unsaved(0, [0, 0]);
    persist::publish(&mut s.level());
    crate::glue::forget_column(0, [0, 0]);
    s.unloaded.insert([0, 0]);
}

/// Picked up (or unloaded) since its start's column went: a gantry lands with what it carries
/// then, and the column holds no second one, read by the landing or by the game after it.
#[test]
fn a_gantry_lands_with_what_it_carries_and_not_what_its_start_s_column_saved() {
    run(
        "a_gantry_lands_with_what_it_carries_and_not_what_its_start_s_column_saved",
        |s| {
            for (saved, live) in [(1, 3), (3, 0)] {
                gantry(s, START, 2.0);
                hold(s, only(START), saved);
                column_goes(s);
                hold(s, only(START), live);
                s.dropped_items.clear();
                tick_gantries(&mut s.level());
                dispatch_chunk_load(s, "minecraft:overworld", [0, 0], false);
                assert!(!s.unloaded.contains(&[0, 0]));
                assert_eq!(block(s, [17, 65, 4]), STONE);
                let dropped: Vec<_> = s.dropped_items.iter().map(|d| d.1.as_str()).collect();
                assert_eq!(dropped, ITEMS[..live], "its stone holds nothing");
                assert_eq!(with_world(|w| w.dims[0].gantries.len()), Some(0));
                persist::publish(&mut s.level());
                assert!(persist::read(&mut s.level(), [0, 0]).is_empty());
                set(s, [17, 65, 4], AIR);
            }
        },
    );
}

/// Another that started in that column, and waits elsewhere, stays as it is.
#[test]
fn a_gantry_s_landing_brings_back_nothing_of_one_that_still_moves() {
    run(
        "a_gantry_s_landing_brings_back_nothing_of_one_that_still_moves",
        |s| {
            let other = [15, 64, 8];
            for first in [START, other] {
                let last = if first == START { other } else { START };
                for start in [first, last] {
                    gantry(s, start, if start == START { 2.0 } else { 80.0 });
                    hold(s, only(start), 1);
                }
                column_goes(s);
                s.unloaded.insert([5, 0]);
                hold(s, only(other), 3);
                tick_gantries(&mut s.level());
                assert_eq!(block(s, [17, 65, 4]), STONE);
                let left = with_world(|w| std::mem::take(&mut w.dims[0].gantries)).unwrap();
                let left: Vec<_> = left.iter().map(|g| (g.start, g.offset)).collect();
                assert_eq!(left, [(other, 80.0)]);
                assert_eq!(held(only(other)), 3);
                set(s, [17, 65, 4], AIR);
            }
        },
    );
}

/// The start's column comes back while the gantry runs, then after the game was closed.
#[test]
fn a_gantry_s_start_s_column_restores_it_only_where_it_is_not_there() {
    run(
        "a_gantry_s_start_s_column_restores_it_only_where_it_is_not_there",
        |s| {
            gantry(s, START, 2.0);
            hold(s, only(START), 1);
            column_goes(s);
            hold(s, only(START), 3);
            with_world(|w| w.dims[0].gantries[0].offset = 40.0);
            let gantries = || {
                let all = with_world(|w| w.dims[0].gantries.clone()).unwrap();
                all.iter().map(|g| (g.start, g.offset)).collect::<Vec<_>>()
            };
            dispatch_chunk_load(s, "minecraft:overworld", [0, 0], false);
            assert_eq!((gantries(), held(only(START))), (vec![(START, 40.0)], 3));

            with_world(|w| w.dims[0].gantries.clear());
            actors::retain_storage(0, |_| false);
            crate::glue::forget_column(0, [0, 0]);
            dispatch_chunk_load(s, "minecraft:overworld", [0, 0], false);
            assert_eq!((gantries(), held(only(START))), (vec![(START, 2.0)], 1));
        },
    );
}

/// The game's save writes a gantry with its start's column as it is then, though the column went
/// long before; so does a stop, whose own save loads no column.
#[test]
fn a_save_and_a_stop_write_a_gantry_whose_start_s_column_is_gone_as_it_is_now() {
    run(
        "a_save_and_a_stop_write_a_gantry_whose_start_s_column_is_gone_as_it_is_now",
        |s| {
            for stops in [false, true] {
                gantry(s, START, 2.0);
                hold(s, only(START), 1);
                column_goes(s);
                hold(s, only(START), 3);
                with_world(|w| w.dims[0].gantries[0].offset = 40.0);
                s.whole_transactions = true;
                if stops {
                    dispatch_server_stopping(s, true);
                    s.loads = false;
                }
                dispatch_world_save_start(s, true);

                let back = comes_back(s);
                assert_eq!((back, held(only(START))), (Some(40.0), 3), "stops: {stops}");
                with_world(|w| w.dims[0].gantries.clear());
                s.whole_transactions = false;
            }
        },
    );
}

/// A column that couldn't be loaded isn't taken for an empty one: it is read once it is there.
#[test]
fn a_start_s_column_that_did_not_load_is_read_when_it_does() {
    run(
        "a_start_s_column_that_did_not_load_is_read_when_it_does",
        |s| {
            gantry(s, START, 2.0);
            column_goes(s);
            s.whole_transactions = true;
            s.loads = false;
            dispatch_world_save_start(s, true);

            with_world(|w| w.dims[0].gantries.clear());
            s.unloaded.clear();
            dispatch_chunk_load(s, "minecraft:overworld", [0, 0], false);
            assert_eq!(with_world(|w| w.dims[0].gantries.len()), Some(1));
        },
    );
}

/// The gantries there are: which from [`START`] each is, how far it went and how much it holds.
fn all_gantries() -> Vec<(i32, f32, usize)> {
    let all = with_world(|w| w.dims[0].gantries.clone()).unwrap();
    assert!(all.iter().all(|g| g.start == START));
    all.iter()
        .map(|g| (g.nth, g.offset, held(g.key())))
        .collect()
}

/// Three that started from one block each keep their own: through a save, as the column comes
/// back while they run, and as the first of them lands.
#[test]
fn gantries_from_one_block_keep_what_each_carries() {
    run("gantries_from_one_block_keep_what_each_carries", |s| {
        for (offset, n) in [(2.0, 1), (80.0, 2), (90.0, 3)] {
            gantry(s, START, offset);
            let nth = with_world(|w| w.dims[0].gantries.last().unwrap().nth).unwrap();
            hold(s, key(START, nth), n);
        }
        let three = vec![(1, 2.0, 1), (2, 80.0, 2), (3, 90.0, 3)];
        assert_eq!(all_gantries(), three);
        column_goes(s);
        dispatch_chunk_load(s, "minecraft:overworld", [0, 0], false);
        assert_eq!(all_gantries(), three, "none of them twice");
        comes_back(s);
        assert_eq!(all_gantries(), three);

        s.unloaded.extend([[5, 0], [6, 0]]);
        s.dropped_items.clear();
        tick_gantries(&mut s.level());
        assert_eq!(block(s, [17, 65, 4]), STONE);
        assert_eq!(s.dropped_items.len(), 1, "its stone holds nothing");
        assert_eq!(all_gantries(), three[1..]);
        gantry(s, START, 85.0);
        assert_eq!(
            all_gantries()[2],
            (1, 85.0, 0),
            "nothing of the one before it"
        );
    });
}

/// A save up to 0.2.4 told gantries by their start alone: every one it has comes back, and what
/// it has of the last one's items under each is the last one's.
#[test]
fn an_older_save_s_gantries_all_come_back_and_double_nothing() {
    use crate::platform::Tag;
    run(
        "an_older_save_s_gantries_all_come_back_and_double_nothing",
        |s| {
            for offset in [2.0, 80.0] {
                gantry(s, START, offset);
            }
            for nth in [1, 2] {
                hold(s, key(START, nth), 3);
            }
            let mut saved = Compound::new();
            super::bearings::gantries_save(&s.level(), [0, 0], &mut saved);
            let Some(Tag::List(list)) = saved.get_mut(&"gantries".into()) else {
                panic!("no gantries");
            };
            for g in list {
                let Tag::Compound(g) = g else { panic!() };
                assert!(g.remove(&"nth".into()).is_some());
            }
            with_world(|w| w.dims[0].gantries.clear());
            actors::retain_storage(0, |_| false);
            super::bearings::chunk_load(&mut s.level(), &saved);
            let both = vec![(1, 2.0, 0), (2, 80.0, 3)];
            assert_eq!(all_gantries(), both);
            super::bearings::chunk_load(&mut s.level(), &saved);
            assert_eq!(all_gantries(), both, "none of them twice");
        },
    );
}

/// The world opened again, as far as [`START`]'s column goes: where its gantry is then.
fn comes_back(s: &mut TestServer) -> Option<f32> {
    with_world(|w| w.dims[0].gantries.clear());
    actors::retain_storage(0, |_| false);
    crate::glue::forget_column(0, [0, 0]);
    dispatch_chunk_load(s, "minecraft:overworld", [0, 0], false);
    with_world(|w| w.dims[0].gantries.first().map(|g| g.offset)).flatten()
}

/// `read` of a block entity given data (`/data`) reaches its block entity, not the entity that
/// moves; one whose column was away has its structure back as saved.
#[test]
fn data_given_to_a_moving_anchor_brings_back_nothing_it_carried() {
    run(
        "data_given_to_a_moving_anchor_brings_back_nothing_it_carried",
        |s| {
            let load = |s: &mut TestServer, data: &Compound| {
                super::bearings::chunk_load(&mut s.level(), data);
                super::lifts::chunk_load(&mut s.level(), data);
            };
            let anchors = ANCHORS.into_iter().chain([PISTON_EAST_MOVING]);
            for anchor in anchors {
                if anchor == PISTON_EAST_MOVING {
                    set(s, AT, anchor);
                    let m = Moving {
                        anchor: AT,
                        blocks: vec![([1, 0, 0], num(s.state(STONE)))],
                        facing: Some(Dir::East),
                        range: 1,
                        ..Moving::default()
                    };
                    with_world(|w| w.dims[0].pistons.insert(AT, m));
                } else {
                    moving(s, anchor, AT);
                }
                hold(s, AT, 1);
                let mut saved = Compound::new();
                super::bearings::chunk_save(&s.level(), [0, 0], &mut saved);
                super::lifts::chunk_save(&s.level(), [0, 0], &mut saved);
                hold(s, AT, 3);
                load(s, &saved);
                assert_eq!(held(AT), 3, "{anchor}");
                let again = with_world(|w| w.dims[0].lifts.column(0, 0).len()).unwrap();
                assert!(again < 2, "{anchor}");

                with_world(|w| w.column_unloaded(0, 0, 0));
                actors::retain_storage(0, |_| false);
                load(s, &saved);
                assert_eq!(held(AT), 1, "{anchor}");
                with_world(|w| w.column_unloaded(0, 0, 0));
                set(s, AT, AIR);
            }
        },
    );
}

/// A gantry comes apart where its column is loaded, its start's column with it, so that one no
/// longer holds it as saved.
#[test]
fn a_gantry_waits_for_its_column_and_lands_with_its_start_s() {
    run(
        "a_gantry_waits_for_its_column_and_lands_with_its_start_s",
        |s| {
            gantry(s, START, 2.0);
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

/// Anchor `name` at `pos`, taken by the game.
fn goes(s: &mut TestServer, name: &str, pos: [i32; 3]) {
    let [was, air] = [name, AIR].map(|n| s.state(n));
    set(s, pos, AIR);
    let at = BlockPos::new(pos[0], pos[1], pos[2]);
    let told = &s.level_view();
    dispatch_block_changed(told, LevelDimension::Overworld, at, was, air, update_all());
}

/// The game dies, and the world is opened again with `columns` as they are on disk.
fn dies(s: &mut TestServer, columns: &[([i32; 2], &Compound)]) {
    with_world(|w| w.dims[0] = Default::default());
    actors::retain_storage(0, |_| false);
    kept::forget();
    s.dropped_items.clear();
    for (chunk, data) in columns {
        crate::glue::forget_column(0, *chunk);
        kept::chunk_load(&mut s.level(), *chunk, data);
    }
}

/// [`ANCHORS`] and a piston: the anchor, and where its block is in its structure.
const ALL: [(&str, [i32; 3]); 6] = [
    (BEARING_UP, [1, 1, 0]),
    (WINDMILL, [0, 1, 0]),
    (CLOCK, [0, 1, 0]),
    (ROPE_PULLEY_X, [0, 0, 0]),
    (ELEVATOR, [0, 0, 0]),
    (PISTON_EAST_MOVING, [1, 0, 0]),
];

/// `name` at [`AT`] moving a stone that holds two items; where the stone goes back to.
fn loaded(s: &mut TestServer, name: &str, offset: [i32; 3]) -> [i32; 3] {
    let back = if name == PISTON_EAST_MOVING {
        set(s, AT, name);
        let m = Moving {
            anchor: AT,
            blocks: vec![(offset, num(s.state(STONE)))],
            facing: Some(Dir::East),
            range: 1,
            ..Moving::default()
        };
        with_world(|w| w.dims[0].pistons.insert(AT, m));
        [AT[0] + 1, AT[1], AT[2]]
    } else {
        moving(s, name, AT)
    };
    hold_at(s, AT, &[offset], 2);
    back
}

/// The structure keyed at `key` carries the first `n` of [`ITEMS`] in each block at `offsets`.
fn hold_at(s: &TestServer, key: [i32; 3], offsets: &[[i32; 3]], n: usize) {
    let full = |o: &[i32; 3]| {
        let slots = ITEMS[..n].iter().map(|i| Some(s.stack_of(i, 1))).collect();
        let internal = false;
        (
            *o,
            Stored {
                slots,
                internal,
                ..Stored::default()
            },
        )
    };
    actors::set_carried_storage(0, key, offsets.iter().map(full).collect());
}

/// A column written between an anchor's going and the landing has the structure with it: a game
/// that died then puts it back as it was, once, and past what was written since.
#[test]
fn a_column_written_before_the_landing_has_the_structure() {
    run(
        "a_column_written_before_the_landing_has_the_structure",
        |s| {
            let none = Compound::new();
            for (name, offset) in ALL {
                let back = loaded(s, name, offset);
                assert_eq!(written(s, [0, 0], &none), none, "{name} moves");
                goes(s, name, AT);
                assert_eq!(written(s, [1, 0], &none), none, "{name}: another's column");
                let disk = written(s, [0, 0], &none);

                dies(s, &[([0, 0], &disk)]);
                // Its column goes and comes before the landing.
                crate::glue::forget_column(0, [0, 0]);
                kept::chunk_load(&mut s.level(), [0, 0], &disk);
                assert_eq!(written(s, [0, 0], &none), disk, "{name} still waits");
                persist::clear();
                put_back_removed(&mut s.level());
                assert_eq!(block(s, back), STONE, "{name}");
                let dropped: Vec<_> = s.dropped_items.iter().map(|d| d.1.as_str()).collect();
                assert_eq!(dropped, ITEMS[..2], "{name}: its stone holds nothing");
                assert!(persist::marked(0, AT), "{name}");
                persist::publish(&mut s.level());
                kept::chunk_load(&mut s.level(), [0, 0], &disk);
                assert_eq!(with_world(|w| w.dims[0].removed_anchors.len()), Some(0));
                assert!(persist::marked(0, AT), "{name}: not read again");
                assert_eq!(written(s, [0, 0], &disk), none, "{name} landed");

                set(s, back, AIR);
                loaded(s, name, offset);
                goes(s, name, AT);
                set(s, back, SLIME);
                with_world(|w| w.removed_anchor_written(0, back));
                let disk = written(s, [0, 0], &none);
                dies(s, &[([0, 0], &disk)]);
                put_back_removed(&mut s.level());
                assert_eq!(block(s, back), SLIME, "{name}");
                set(s, back, AIR);
            }
        },
    );
}

/// One that lands before its column is written leaves nothing in it.
#[test]
fn a_structure_that_landed_is_in_no_column() {
    run("a_structure_that_landed_is_in_no_column", |s| {
        for (name, offset) in ALL {
            let back = loaded(s, name, offset);
            goes(s, name, AT);
            put_back_removed(&mut s.level());
            assert_eq!(written(s, [0, 0], &Compound::new()), Compound::new());
            assert_eq!(block(s, back), STONE, "{name}");
            set(s, back, AIR);
        }
    });
}

/// A structure over two columns, its anchor's written before the landing and the other after it:
/// the other names it as landed there, and only the rest goes back.
#[test]
fn a_column_written_after_the_landing_gets_nothing_twice() {
    run(
        "a_column_written_after_the_landing_gets_nothing_twice",
        |s| {
            let none = Compound::new();
            let (here, there) = ([15, 65, 4], [16, 65, 4]);
            set(s, START, WINDMILL);
            let stone = num(s.state(STONE));
            let glue = |o| create_engine::glue::Glue::span(o, o);
            let w = Windmill {
                blocks: vec![([0, 1, 0], stone), ([1, 1, 0], stone)],
                sails: 8,
                clockwise: true,
                kind: BearingKind::Windmill,
                turn: Turn::default(),
                stalled: false,
                extras: create_engine::actors::Carried {
                    glue: vec![glue([0, 1, 0]), glue([1, 1, 0])],
                    ..Default::default()
                },
                hinge: None,
            };
            with_world(|d| d.dims[0].windmills.insert(START, w));
            hold_at(s, START, &[[0, 1, 0], [1, 1, 0]], 1);
            goes(s, WINDMILL, START);
            let first = written(s, [0, 0], &none);
            assert!(!first.is_empty());
            put_back_removed(&mut s.level());
            assert_eq!([here, there].map(|p| block(s, p)), [STONE, STONE]);
            let second = written(s, [1, 0], &none);
            assert!(!second.is_empty());

            set(s, here, AIR);
            set(s, there, SLIME);
            dies(s, &[([1, 0], &second), ([0, 0], &first)]);
            s.destroyed.clear();
            persist::mark_unsaved(0, [1, 0]);
            persist::publish(&mut s.level());
            let live = persist::read(&mut s.level(), [1, 0]);
            assert_eq!(live, second, "until it lands");
            put_back_removed(&mut s.level());
            assert_eq!([here, there].map(|p| block(s, p)), [STONE, SLIME]);
            assert_eq!(s.destroyed, []);
            assert_eq!(s.dropped_items.len(), 1, "the other's lies there already");
            let glued = with_world(|w| w.dims[0].glue.clone()).unwrap();
            assert_eq!(glued, [create_engine::glue::Glue::span(here, here)]);
            assert!(persist::marked(0, here) && persist::marked(0, there));
            persist::publish(&mut s.level());
            let live = persist::read(&mut s.level(), [1, 0]);
            assert_eq!(
                written(s, [1, 0], &live),
                second,
                "until the first is written"
            );
            let live = persist::read(&mut s.level(), [0, 0]);
            assert_eq!(written(s, [0, 0], &live), live);
            let live = persist::read(&mut s.level(), [1, 0]);
            assert_eq!(written(s, [1, 0], &live), none);
        },
    );
}

/// The same of what a bearing on the structure held upright: here all in the anchor's column but a
/// block, a storage and a glue area.
#[test]
fn a_cabin_whose_other_column_was_written_after_the_landing_gets_nothing_twice() {
    use create_engine::cabin::{Cabin, Mount};
    run(
        "a_cabin_whose_other_column_was_written_after_the_landing_gets_nothing_twice",
        |s| {
            let none = Compound::new();
            let glue = |o| create_engine::glue::Glue::span(o, o);
            let cells = [[15, 65, 4], [15, 66, 4], [16, 66, 4]];
            set(s, START, WINDMILL);
            let stone = num(s.state(STONE));
            let w = Windmill {
                blocks: vec![([0, 1, 0], stone)],
                sails: 8,
                clockwise: true,
                kind: BearingKind::Windmill,
                turn: Turn::default(),
                stalled: false,
                extras: Default::default(),
                hinge: None,
            };
            let on = Mount {
                parent: START,
                hand: 0,
                front: [0, 2, 0],
                facing: Dir::Up,
            };
            let cabin = Cabin {
                key: create_engine::cabin::fresh_key(on, 0, |_| false),
                on,
                blocks: vec![([0; 3], stone), ([1, 0, 0], stone)],
                carried: create_engine::actors::Carried {
                    glue: vec![glue([0; 3]), glue([1, 0, 0])],
                    ..Default::default()
                },
            };
            hold_at(s, START, &[[0, 1, 0]], 1);
            hold_at(s, cabin.key, &[[0; 3], [1, 0, 0]], 1);
            with_world(|d| {
                d.dims[0].windmills.insert(START, w);
                d.dims[0].cabins.push(cabin);
            });
            goes(s, WINDMILL, START);
            let first = written(s, [0, 0], &none);
            put_back_removed(&mut s.level());
            assert_eq!(cells.map(|p| block(s, p)), [STONE; 3]);
            let second = written(s, [1, 0], &none);

            for (p, name) in cells.into_iter().zip([AIR, AIR, SLIME]) {
                set(s, p, name);
            }
            dies(s, &[([1, 0], &second), ([0, 0], &first)]);
            s.destroyed.clear();
            put_back_removed(&mut s.level());
            assert_eq!(cells.map(|p| block(s, p)), [STONE, STONE, SLIME]);
            assert_eq!(s.destroyed, []);
            assert_eq!(s.dropped_items.len(), 2, "the other's lies there already");
            let glued = with_world(|w| w.dims[0].glue.clone()).unwrap();
            assert_eq!(glued, [glue(cells[1])]);
        },
    );
}

/// `name` at [`AT`] with its stone in its saved data, as its column has just come in with it and
/// the mod is yet to be told of its blocks, and of the column too unless `told`.
fn untold(s: &mut TestServer, name: &str, offset: [i32; 3], told: bool) -> [i32; 3] {
    let back = loaded(s, name, offset);
    // A bearing lands as saved, not a third of a turn on: it stood while its column was away.
    with_world(|w| {
        for m in w.dims[0].windmills.values_mut() {
            (m.turn.since, m.turn.rpm) = (-1000, 16.0);
        }
    });
    let mut lists = Compound::new();
    super::bearings::chunk_save(&s.level(), [0, 0], &mut lists);
    super::lifts::chunk_save(&s.level(), [0, 0], &mut lists);
    let mut saved = crate::glue::entity_data::Entities::new();
    crate::glue::entity_data::split(&lists, "pos", &super::STRUCTURES, &mut saved);
    let mut fields = saved.remove(&AT).unwrap();
    fields.insert("create:fields".into(), Tag::Byte(1));
    with_world(|w| w.dims[0] = Default::default());
    actors::retain_storage(0, |_| false);
    s.dropped_items.clear();
    crate::glue::forget_column(0, [0, 0]);
    if told {
        let block = with_world(|w| w.table.get(s.level().block(AT)).unwrap().0).unwrap();
        crate::glue::entity_data::note_loaded(s.level().level, AT, block, fields);
        crate::glue::load_entities(&mut s.level());
        return back;
    }
    s.set_entity_kind(AT, crate::glue::kinetics::kind().unwrap());
    s.set_entity_data(AT, fields);
    crate::glue::entity_data::arrive_at(&s.level_view(), 0, AT);
    back
}

/// #1270: an anchor gone as its column comes in, before the mod reads what it moves.
#[test]
fn an_anchor_gone_before_its_data_was_read_leaves_its_structure_once() {
    run(
        "an_anchor_gone_before_its_data_was_read_leaves_its_structure_once",
        |s| {
            let none = Compound::new();
            let items = |s: &TestServer| {
                let dropped = s.dropped_items.iter().map(|d| d.1.clone());
                dropped.collect::<Vec<_>>()
            };
            for (name, offset) in ALL {
                // It lands in the save of that tick, or in the tick.
                for (told, saves) in [(false, false), (false, true), (true, false), (true, true)] {
                    let back = untold(s, name, offset, told);
                    goes(s, name, AT);
                    if saves {
                        s.whole_transactions = true;
                        dispatch_world_save_start(s, true);
                        s.whole_transactions = false;
                    }
                    for _ in 0..2 {
                        crate::glue::load_entities(&mut s.level());
                        put_back_removed(&mut s.level());
                    }
                    assert_eq!(block(s, back), STONE, "{name}");
                    assert_eq!(items(s), ITEMS[..2], "{name}: its stone holds nothing");
                    assert_eq!(written(s, [0, 0], &none), none, "{name} landed");
                    set(s, back, AIR);
                }

                // The game writes the column first, and dies.
                let back = untold(s, name, offset, false);
                goes(s, name, AT);
                let disk = written(s, [0, 0], &none);
                dies(s, &[([0, 0], &disk)]);
                put_back_removed(&mut s.level());
                assert_eq!(block(s, back), STONE, "{name}");
                assert_eq!(items(s), ITEMS[..2], "{name}");
                set(s, back, AIR);

                // The next command writes where it lands.
                let back = untold(s, name, offset, false);
                goes(s, name, AT);
                set(s, back, SLIME);
                with_world(|w| w.removed_anchor_written(0, back));
                put_back_removed(&mut s.level());
                assert_eq!(block(s, back), SLIME, "{name}");
                set(s, back, AIR);
            }
        },
    );
}

/// #1296: another of the same state is cloned over an anchor as its column comes in, which the game
/// tells no change of. `/data` on the anchor itself takes nothing away.
#[test]
fn an_anchor_copied_over_as_its_column_comes_in_leaves_its_structure_once() {
    use crate::glue::entity_data::copied_over;
    const SOURCE: [i32; 3] = [9, 64, 9];
    run(
        "an_anchor_copied_over_as_its_column_comes_in_leaves_its_structure_once",
        |s| {
            let none = Compound::new();
            s.set_entity_kind(SOURCE, crate::glue::kinetics::kind().unwrap());
            for (name, offset) in ALL {
                let back = untold(s, name, offset, false);
                copied_over(&s.level(), AT, AT);
                assert_eq!(with_world(|w| w.dims[0].removed_anchors.len()), Some(0));
                copied_over(&s.level(), AT, SOURCE);
                let disk = written(s, [0, 0], &none);
                assert!(!disk.is_empty(), "{name}: written before it lands");
                for _ in 0..2 {
                    crate::glue::load_entities(&mut s.level());
                    put_back_removed(&mut s.level());
                }
                assert_eq!(block(s, back), STONE, "{name}");
                assert_eq!(s.dropped_items.len(), 2, "{name}: its stone holds nothing");
                assert_ne!(block(s, AT), AIR, "{name}: the copy stands");
                assert_eq!(written(s, [0, 0], &none), none, "{name} landed");
                set(s, back, AIR);
                set(s, AT, AIR);
            }
        },
    );
}

/// The structure saved for a bearing that turns has the angle of the save, whatever was published.
#[test]
fn a_bearing_is_saved_at_the_angle_it_has_turned_to() {
    run("a_bearing_is_saved_at_the_angle_it_has_turned_to", |s| {
        use crate::glue::subsystem::Subsystem as _;
        moving(s, BEARING_UP, AT);
        let mut lists = Compound::new();
        super::bearings::chunk_save(&s.level(), [0, 0], &mut lists);
        let mut saved = crate::glue::entity_data::Entities::new();
        crate::glue::entity_data::split(&lists, "pos", &super::STRUCTURES, &mut saved);
        let mut fields = saved.remove(&AT).unwrap();
        let turn = Turn {
            angle: 200.0,
            since: (1 << 40) + 7,
            rpm: 4.0,
            limit: Some(30.0),
        };
        with_world(|w| w.dims[0].windmills.get_mut(&AT).unwrap().turn = turn);
        let block = create_engine::Block::MechanicalBearing;
        super::Contraptions.live_fields(0, 0, AT, block, &mut fields);
        let data = crate::glue::entity_data::join(&fields, AT, "pos", &super::STRUCTURES);
        let mut read = super::bearings::windmills_from_nbt(&s.level(), &data);
        let was = Turn { since: 0, ..turn };
        assert_eq!(read.pop().map(|(_, w)| w.turn), Some(was));
    });
}

/// #1270: a save in the tick a deployer goes finds its filter in the level, and what it held where
/// a command took it; once.
#[test]
fn what_a_deployer_leaves_is_dropped_before_a_save() {
    use crate::glue::entity_data::note_loaded;
    use crate::glue::subsystem::Subsystem as _;
    const DEPLOYER: &str = "create:deployer[facing=down,axis_along_first=false]";
    const FILTER: &str = "create:filter";
    const COAL: &str = "minecraft:coal";
    isolated_assembly(
        "glue::contraptions::removed_tests::what_a_deployer_leaves_is_dropped_before_a_save",
        || {
            let (mut s, world) = TestServer::with_create(&[(DEPLOYER, 0)], &[FILTER, COAL]);
            with_test_world(world, || {
                note_level(s.level().level, 0);
                let s = &mut s;
                crate::glue::processing::stacks::publish_test_items(s, &[COAL]);
                let coal = Tag::compound([
                    ("Values", Tag::IntArray(vec![1, 3, 0])),
                    ("Item", Tag::String(COAL.into())),
                ]);
                let state = Tag::compound([
                    ("Values", Tag::IntArray(vec![0; 7])),
                    ("Inventory", Tag::List(vec![coal])),
                ]);
                let filter = s.stack_of(FILTER, 1).to_nbt(s).unwrap();
                let set_only = BlockUpdateFlags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS;
                for read in [true, false] {
                    // Nothing here runs the block's removal effects, which drop the coal in game.
                    let broken: &[&str] = &[COAL, FILTER];
                    for (flags, left) in [(update_all(), broken), (set_only, &[COAL])] {
                        set(s, AT, DEPLOYER);
                        crate::glue::load_entities(&mut s.level());
                        let fields = Compound::from([
                            ("Filter".into(), Tag::Compound(filter.clone())),
                            ("DeployerState".into(), state.clone()),
                        ]);
                        let block = create_engine::Block::Deployer;
                        note_loaded(s.level().level, AT, block, fields);
                        if read {
                            crate::glue::load_entities(&mut s.level());
                        }
                        s.dropped_items.clear();
                        let [was, air] = [DEPLOYER, AIR].map(|n| s.state(n));
                        s.place(AT, AIR);
                        let at = BlockPos::new(AT[0], AT[1], AT[2]);
                        let told = &s.level_view();
                        dispatch_block_changed(
                            told,
                            LevelDimension::Overworld,
                            at,
                            was,
                            air,
                            flags,
                        );
                        s.whole_transactions = true;
                        dispatch_world_save_start(s, true);
                        s.whole_transactions = false;
                        let fell = |s: &mut TestServer| {
                            let fell = s.dropped_items.drain(..).map(|d| d.1);
                            fell.collect::<Vec<_>>()
                        };
                        assert_eq!(fell(s), left, "read: {read}");
                        crate::glue::load_entities(&mut s.level());
                        crate::glue::processing::Processing.level_tick(&mut s.level());
                        crate::glue::items::filters::drop_gone(&mut s.level());
                        assert_eq!(fell(s), [""; 0], "read: {read}, once");
                    }
                }
            });
        },
    );
}
