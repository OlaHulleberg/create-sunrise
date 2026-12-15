//! A belt a moving structure carries, through the glue's assembly, landing and level tick: its
//! cells leave with `removeBlocksFromWorld`, its segments land as moved block entities whose
//! carried data loads, and `BeltBlock.initBelt` runs at each one's first turn. A deployer and a
//! tank landing the same way keep what they held.

use super::{actors, num, put_back_blocks_with_flags, remove_cells};
use crate::glue::server::update_all;
use crate::glue::subsystem::Subsystem as _;
use crate::glue::trains::test_server::{
    AIR, BASIN, BELT, BELT_EAST, BELT_END, BELT_END_EAST, BELT_MIDDLE, DEPLOYER, FLUID_TANK,
    SHAFT_X, TestServer, isolated_assembly,
};
use crate::glue::world::{with_test_world, with_world};
use crate::platform::BlockUpdateFlags;
use crate::platform::prelude::BlockStatesHost as _;
use create_engine::belt::{Inventory, Item};
use std::collections::HashSet;

fn diamonds() -> Item {
    Item::new("minecraft:diamond", 2, 0, false)
}

/// Puts `name` at `pos` as a player or a command does (`Level.setBlock`).
fn place(s: &mut TestServer, pos: [i32; 3], name: &str) {
    let state = s.state(name);
    assert!(s.level().set_state(pos, state, update_all()));
}

/// One level tick of logistics: the break cascade, then the block entities' turns.
fn tick(s: &mut TestServer) {
    crate::glue::logistics::Logistics.level_tick(&mut s.level());
}

/// The belts at `cells` after a tick: each controller with its chain and its item count.
fn belts(cells: &[[i32; 3]]) -> Vec<([i32; 3], Vec<[i32; 3]>, usize)> {
    with_world(|w| {
        let d = &w.dims[0];
        let mut controllers: Vec<_> = cells.iter().filter_map(|p| d.belt_of.get(p)).collect();
        controllers.sort();
        controllers.dedup();
        controllers
            .into_iter()
            .map(|c| (*c, d.belts[c].chain.clone(), d.belts[c].items.items.len()))
            .collect()
    })
    .unwrap()
}

/// Structure `key` takes `cells` (`(position, state)`, the first its anchor) out of the world,
/// and lands each at `to(position)` as the state `landed` names for it, the host refusing the
/// writes at `refused`. Returns the cells written.
fn carry_and_land(
    s: &mut TestServer,
    cells: &[([i32; 3], &str)],
    to: impl Fn([i32; 3]) -> [i32; 3],
    landed: impl Fn(&str) -> &'static str,
    refused: &[[i32; 3]],
) -> HashSet<[i32; 3]> {
    let key = [40, 64, 40];
    let origin = cells[0].0;
    let local: Vec<([i32; 3], u32)> = cells
        .iter()
        .map(|(p, name)| ([0, 1, 2].map(|i| p[i] - origin[i]), num(s.state(name))))
        .collect();
    let world_cells: Vec<([i32; 3], u32)> = cells
        .iter()
        .map(|(p, name)| (*p, num(s.state(name))))
        .collect();
    let air = s.state(AIR);
    {
        let mut lv = s.level();
        let (_, rollback) = actors::carry(&mut lv, key, origin, &local, |_| false);
        assert!(remove_cells(&mut lv, &world_cells, air, &rollback.failed_storage).is_empty());
    }
    tick(s);
    s.refuse.extend(refused.iter().copied());
    let place = |o: [i32; 3]| to([0, 1, 2].map(|i| origin[i] + o[i]));
    let landing: Vec<([i32; 3], u32)> = cells
        .iter()
        .zip(&local)
        .map(|((_, name), (o, _))| (place(*o), num(s.state(landed(name)))))
        .collect();
    let planned: HashSet<_> = landing.iter().map(|(p, _)| *p).collect();
    let mut lv = s.level();
    actors::expect_back(&mut lv, key, place, |p| planned.contains(&p));
    let written = put_back_blocks_with_flags(
        &mut lv,
        &landing,
        update_all() | BlockUpdateFlags::MOVE_BY_PISTON,
    );
    actors::release_storage(&mut lv, key, place, |p| written.contains(&p));
    written
}

/// The ids of what dropped at the middle of `p`, but the belt's items.
fn dropped_at(s: &TestServer, p: [i32; 3]) -> Vec<&str> {
    let at = p.map(|v| f64::from(v) + 0.5);
    s.dropped_items
        .iter()
        .filter(|(q, id)| *q == at && id != "minecraft:diamond")
        .map(|(_, id)| id.as_str())
        .collect()
}

fn same(name: &str) -> &'static str {
    [BELT, BELT_MIDDLE, BELT_END, BELT_EAST, BELT_END_EAST]
        .into_iter()
        .find(|n| *n == name)
        .unwrap()
}

/// A south belt of `cells` formed by its first tick, holding diamonds on its controller.
fn standing_belt(s: &mut TestServer, cells: &[([i32; 3], &str)], items: bool) {
    for (p, name) in cells {
        place(s, *p, name);
    }
    tick(s);
    if items {
        with_world(|w| w.read_belt_items(0, cells[0].0, Inventory::fresh(vec![diamonds()])));
    }
    tick(s);
}

macro_rules! isolated {
    ($name:ident, $body:expr) => {
        #[test]
        fn $name() {
            isolated_assembly(
                concat!("glue::contraptions::belt_landing::", stringify!($name)),
                || {
                    let (s, world) = TestServer::with_carts(&[], |_| {});
                    with_test_world(world, || ($body)(s));
                },
            );
        }
    };
}

// #641: a piston pushes a whole belt one block; its items land with it.
isolated!(
    a_whole_belt_pushed_one_block_keeps_its_items,
    |mut s: TestServer| {
        let from = [[2, 64, 0], [2, 64, 1], [2, 64, 2]];
        let cells = [(from[0], BELT), (from[1], BELT_MIDDLE), (from[2], BELT_END)];
        standing_belt(&mut s, &cells, true);
        let east = |p: [i32; 3]| [p[0] + 1, p[1], p[2]];
        let written = carry_and_land(&mut s, &cells, east, same, &[]);
        assert_eq!(written.len(), 3);
        tick(&mut s);
        let to = from.map(east);
        assert_eq!(belts(&to), [(to[0], to.to_vec(), 1)]);
        assert!(belts(&from).is_empty());
        assert!(s.destroyed.is_empty() && s.dropped.is_empty());
        // What the belt writes again is its new chain.
        let saved = s.entity_data[&to[1]].get(&crate::glue::kinetics::BELT_STATE.into());
        assert!(
            matches!(saved, Some(crate::platform::Tag::Compound(c)) if c.get(&"Controller".into()) == Some(&crate::platform::Tag::IntArray(to[0].to_vec())))
        );
    }
);

// #641: a bearing turns the belt 90°; it forms again along its new direction.
isolated!(
    a_belt_turned_a_quarter_forms_in_its_new_direction,
    |mut s: TestServer| {
        let cells = [([0, 64, 0], BELT), ([0, 64, 1], BELT_END)];
        standing_belt(&mut s, &cells, true);
        // South turns to east about the START.
        let turn = |p: [i32; 3]| [p[2], p[1], -p[0]];
        let turned = |name: &str| {
            if name == BELT {
                BELT_EAST
            } else {
                BELT_END_EAST
            }
        };
        carry_and_land(&mut s, &cells, turn, turned, &[]);
        tick(&mut s);
        let (start, end) = ([0, 64, 0], [1, 64, 0]);
        assert_eq!(belts(&[start, end]), [(start, vec![start, end], 1)]);
    }
);

// #640, #642: a lone segment is destroyed with its drops; a START or END has its shaft.
isolated!(
    a_lone_segment_lands_and_is_destroyed_with_its_drops,
    |mut s: TestServer| {
        for (z, name) in [(0, BELT), (4, BELT_MIDDLE), (8, BELT_END)] {
            let at = [0, 64, z];
            place(&mut s, at, name);
            let to = [1, 64, z];
            // A segment standing alone is destroyed at its first tick as well.
            tick(&mut s);
            assert_eq!(s.destroyed.pop(), Some((at, true)));
            place(&mut s, at, name);
            let landed = |_: &str| same(name);
            carry_and_land(
                &mut s,
                &[(at, name)],
                |p| [p[0] + 1, p[1], p[2]],
                landed,
                &[],
            );
            tick(&mut s);
            assert_eq!(s.destroyed.pop(), Some((to, true)));
            assert_eq!(s.block_state_string(s.blocks[&to]).as_deref(), Some(AIR));
            assert_eq!(dropped_at(&s, to), ["create:belt_connector"]);
            let shaft = crate::glue::logistics::pulley_drop(s.state(name), to);
            assert_eq!(shaft.is_some(), name != BELT_MIDDLE);
        }
    }
);

// #641: a lone START set down in front of a standing belt joins it.
isolated!(
    a_lone_start_landing_in_front_of_a_belt_joins_it,
    |mut s: TestServer| {
        let standing = [([1, 64, 1], BELT), ([1, 64, 2], BELT_END)];
        standing_belt(&mut s, &standing, true);
        let at = [0, 64, 0];
        place(&mut s, at, BELT);
        // Placed beside nothing, it would go at its first tick: carried at once.
        let east = |p: [i32; 3]| [p[0] + 1, p[1], p[2]];
        carry_and_land(&mut s, &[(at, BELT)], east, same, &[]);
        tick(&mut s);
        let chain = vec![[1, 64, 0], [1, 64, 1], [1, 64, 2]];
        // The standing controller's items are orphaned, as `initBelt` leaves them.
        assert_eq!(belts(&chain), [([1, 64, 0], chain.clone(), 0)]);
        assert!(!s.destroyed.iter().any(|(p, _)| chain.contains(p)));
    }
);

// #641: a lone MIDDLE set down behind a standing belt is destroyed and `onRemove` takes the
// standing belt with it.
isolated!(
    a_lone_middle_landing_behind_a_belt_takes_it_down,
    |mut s: TestServer| {
        let standing = [([1, 64, 1], BELT), ([1, 64, 2], BELT_END)];
        standing_belt(&mut s, &standing, false);
        let at = [0, 64, 0];
        place(&mut s, at, BELT_MIDDLE);
        let east = |p: [i32; 3]| [p[0] + 1, p[1], p[2]];
        carry_and_land(&mut s, &[(at, BELT_MIDDLE)], east, same, &[]);
        tick(&mut s);
        assert_eq!(s.destroyed.last(), Some(&([1, 64, 0], true)));
        for p in [[1, 64, 1], [1, 64, 2]] {
            assert_eq!(s.block_state_string(s.blocks[&p]).as_deref(), Some(SHAFT_X));
        }
        assert!(belts(&[[1, 64, 1], [1, 64, 2]]).is_empty());
    }
);

// #637: a refused write is the block `addBlocksToWorld` skips, never the belt standing there.
isolated!(
    a_refused_write_cuts_the_landed_belt_and_spares_the_one_standing_there,
    |mut s: TestServer| {
        let standing = [([1, 64, 1], BELT), ([1, 64, 2], BELT_END)];
        standing_belt(&mut s, &standing, true);
        let cells = [([0, 64, 0], BELT), ([0, 64, 1], BELT_END)];
        standing_belt(&mut s, &cells, true);
        let east = |p: [i32; 3]| [p[0] + 1, p[1], p[2]];
        let written = carry_and_land(&mut s, &cells, east, same, &[[1, 64, 1]]);
        assert_eq!(written, HashSet::from([[1, 64, 0]]));
        tick(&mut s);
        // The START that landed alone is destroyed with its connector, its items drop, the
        // refused END's connector drops where it was refused, and the standing belt stays.
        assert_eq!(s.destroyed.last(), Some(&([1, 64, 0], true)));
        assert_eq!(dropped_at(&s, [1, 64, 0]), ["create:belt_connector"]);
        assert_eq!(dropped_at(&s, [1, 64, 1]), ["create:belt_connector"]);
        assert!(
            s.dropped_items
                .iter()
                .any(|(_, id)| id == "minecraft:diamond")
        );
        assert!(!s.dropped_items.iter().any(|(_, id)| id == AIR));
        let chain = vec![[1, 64, 1], [1, 64, 2]];
        assert_eq!(belts(&chain), [([1, 64, 1], chain.clone(), 1)]);
    }
);

/// One level tick as the game runs it: the notices of the mod's own writes come after it.
fn game_tick(s: &mut TestServer) {
    s.held_notices = Some(Vec::new());
    tick(s);
    s.release_notices();
}

/// The states at `cells`, as text.
fn names(s: &TestServer, cells: &[[i32; 3]]) -> Vec<String> {
    cells
        .iter()
        .map(|p| s.block_state_string(s.blocks[p]).unwrap())
        .collect()
}

// `BeltBlock.onRemove` replaces the rest of the belt inside `setBlock`: a lone MIDDLE set down
// behind a standing belt breaks, and the START and END it reaches stay as shafts.
isolated!(
    a_lone_middle_behind_a_belt_leaves_its_pulleys_as_shafts,
    |mut s: TestServer| {
        let (lone, start, end) = ([0, 64, 0], [0, 64, 1], [0, 64, 2]);
        place(&mut s, start, BELT);
        place(&mut s, end, BELT_END);
        game_tick(&mut s);
        assert_eq!(belts(&[start, end]), [(start, vec![start, end], 0)]);
        place(&mut s, lone, BELT_MIDDLE);
        for _ in 0..3 {
            game_tick(&mut s);
        }
        assert_eq!(s.destroyed, [(lone, true)]);
        assert_eq!(names(&s, &[lone, start, end]), [AIR, SHAFT_X, SHAFT_X]);
        assert!(belts(&[start, end]).is_empty());
    }
);

// A START broken by hand: `onRemove` leaves air for the MIDDLE and a shaft for the END.
isolated!(
    a_start_broken_by_hand_leaves_its_end_as_a_shaft,
    |mut s: TestServer| {
        let cells = [[0, 64, 0], [0, 64, 1], [0, 64, 2]];
        for (p, name) in cells.iter().zip([BELT, BELT_MIDDLE, BELT_END]) {
            place(&mut s, *p, name);
        }
        game_tick(&mut s);
        assert_eq!(belts(&cells), [(cells[0], cells.to_vec(), 0)]);
        place(&mut s, cells[0], AIR);
        for _ in 0..3 {
            game_tick(&mut s);
        }
        assert!(s.destroyed.is_empty());
        assert_eq!(names(&s, &cells), [AIR, AIR, SHAFT_X]);
        assert!(belts(&cells).is_empty());
    }
);

// `DeployerMovementBehaviour.stopMoving` writes the fake player's inventory into the block's data
// and `DeployerBlockEntity.read` takes it: a deployer put back keeps its hand and mode though the
// notice of its block comes after the level tick; a tank its fluid, a basin its fluids. A
// deployer whose cell was refused drops its hand once, and nothing waits on there.
isolated!(
    a_deployer_and_a_tank_put_back_keep_what_they_held,
    |mut s: TestServer| {
        use create_engine::basin::Tanks;
        use create_engine::deployer::Mode;
        use create_engine::tank::Fluid;
        let (deployer, tank, basin, refused) = ([0, 64, 0], [0, 64, 1], [0, 64, 2], [0, 64, 3]);
        let cells = [
            (deployer, DEPLOYER),
            (tank, FLUID_TANK),
            (basin, BASIN),
            (refused, DEPLOYER),
        ];
        for (p, name) in cells {
            place(&mut s, p, name);
        }
        game_tick(&mut s);
        let lava = Tanks {
            input: [Some((Fluid::Lava, 250)), None],
            output: [None, None],
        };
        with_world(|w| {
            let d = &mut w.dims[0];
            for p in [deployer, refused] {
                let dp = d.deployers.get_mut(&p).unwrap();
                dp.held = Some(("minecraft:diamond".into(), 3));
                dp.mode = Mode::Punch;
            }
            let (_, m) = d.tanks.get_mut(tank).unwrap();
            m.tank
                .fill_amount(Fluid::Water, 500, create_engine::tank::CAPACITY);
            d.basin_fluids.insert(basin, lava);
        });
        let east = |p: [i32; 3]| [p[0] + 1, p[1], p[2]];
        let kept = |name: &str| {
            [DEPLOYER, FLUID_TANK, BASIN]
                .into_iter()
                .find(|n| *n == name)
                .unwrap()
        };
        s.held_notices = Some(Vec::new());
        let written = carry_and_land(&mut s, &cells, east, kept, &[east(refused)]);
        assert!(!written.contains(&east(refused)));
        s.release_notices();
        game_tick(&mut s);
        let at = east(refused).map(|v| f64::from(v) + 0.5);
        assert_eq!(s.dropped_items, [(at, "minecraft:diamond".to_owned())]);
        let (dp, amount, fluids, waiting) = with_world(|w| {
            let d = &mut w.dims[0];
            let waiting = [deployer, refused]
                .into_iter()
                .filter_map(|p| d.deployer_saved_remove(east(p)))
                .count()
                + d.tanks.arriving.len();
            let dp = d.deployers[&east(deployer)].clone();
            (
                dp,
                d.tanks.get(east(tank)).map(|(_, m)| m.tank.amount),
                d.basin_fluids.get(&east(basin)).copied(),
                waiting,
            )
        })
        .unwrap();
        assert_eq!(dp.held, Some(("minecraft:diamond".into(), 3)));
        assert_eq!(dp.mode, Mode::Punch);
        assert_eq!(amount, Some(500));
        assert_eq!(fluids, Some(lava));
        assert_eq!(waiting, 0, "nothing waits for a block that won't come");
    }
);

// `Block.dropResources` of the blocks whose loot isn't their own item, most of them without one.
#[test]
fn a_block_whose_loot_is_another_item_drops_that() {
    isolated_assembly(
        "glue::contraptions::belt_landing::a_block_whose_loot_is_another_item_drops_that",
        || {
            let cases: [(&str, &[&str]); 11] = [
                (
                    "create:small_bogey[axis=x,waterlogged=false]",
                    &["create:railway_casing"],
                ),
                (
                    "create:lectern_controller[facing=north,has_book=true,powered=false]",
                    &["minecraft:lectern"],
                ),
                (
                    "create:lit_blaze_burner[flame_type=regular]",
                    &["create:empty_blaze_burner"],
                ),
                (
                    "create:mechanical_piston_head[facing=east,type=normal]",
                    &["create:piston_extension_pole"],
                ),
                (
                    "create:glass_fluid_pipe[alt=false,axis=x,waterlogged=false]",
                    &["create:fluid_pipe"],
                ),
                (
                    "create:metal_girder_encased_shaft[axis=x,bottom=false,top=false,waterlogged=false]",
                    &["create:metal_girder", "create:shaft"],
                ),
                (
                    "create:brass_belt_funnel[facing=east,powered=false,shape=extended,waterlogged=false]",
                    &["create:brass_funnel"],
                ),
                (
                    "create:elevator_contact[calling=false,facing=north,powered=false,powering=false]",
                    &["create:redstone_contact"],
                ),
                ("create:gearbox[axis=x]", &["create:vertical_gearbox"]),
                (
                    "create:blaze_burner[blaze=none,facing=north]",
                    &["create:empty_blaze_burner"],
                ),
                ("create:belt", &["create:belt_connector"]),
            ];
            let cases = cases.map(|(state, items)| match state {
                "create:belt" => (BELT, items),
                _ => (state, items),
            });
            let extra: Vec<(&str, u16)> = cases.iter().map(|(state, _)| (*state, 0)).collect();
            let items: Vec<&str> = cases
                .iter()
                .flat_map(|(_, items)| *items)
                .copied()
                .collect();
            let (mut s, world) = TestServer::with_create(&extra, &items);
            let own = s.stack_of("minecraft:diamond", 1).item();
            for (state, _) in cases {
                // The contact, the gearbox and the burner have an item of their own as well.
                if ["elevator_contact", "gearbox", ":blaze_burner"]
                    .iter()
                    .any(|b| state.contains(b))
                {
                    let block = s.state(state).block();
                    s.block_items.push((block, own));
                }
            }
            with_test_world(world, || {
                let states: Vec<_> = cases.iter().map(|(state, _)| s.state(state)).collect();
                {
                    let mut lv = s.level();
                    for (i, state) in states.into_iter().enumerate() {
                        lv.drop_block([i as i32, 64, 0], state);
                    }
                }
                for (i, (state, items)) in cases.iter().enumerate() {
                    assert_eq!(dropped_at(&s, [i as i32, 64, 0]), *items, "{state}");
                }
            });
        },
    );
}
