//! A structure's blocks as a train's or a cart's assembly reads them (`Contraption.moveBlock`'s
//! tests), and blocks turned as they go back (`StructureTransform`).

use super::super::server::ServerLevel;
use crate::platform::{BlockState, Host};
use create_engine::contraption::Found;
use create_engine::kinetics::Axis;

/// What a carriage's search finds at `p`: `contraptions::found`, on this side's state numbers.
pub fn found_carrying(lv: &ServerLevel<'_>, p: [i32; 3]) -> Option<Found> {
    use crate::glue::contraptions;
    let found = contraptions::found(lv, p)?;
    let state = super::car_id(contraptions::unnum(found.state)?);
    Some(Found { state, ..found })
}

/// A block state turned `quarter`° about `axis`: `contraptions::turned_state`
/// (`StructureTransform.apply`), on this side's state numbers.
pub fn turned_state(host: &dyn Host, state: BlockState, quarter: i32, axis: Axis) -> BlockState {
    use crate::glue::contraptions;
    contraptions::unnum(contraptions::turned_state(
        host,
        contraptions::num(state),
        quarter,
        axis,
    ))
    .unwrap_or(state)
}

#[cfg(test)]
mod tests {
    use super::super::test_server::{TestServer, isolated_assembly};
    use super::*;
    use crate::glue::{states, world::with_test_world};
    use create_engine::contraption::Refused;
    use create_engine::kinetics::Dir;
    use create_engine::world::{CreateWorld, StateTable};

    const AIR: &str = "minecraft:air";
    const GRASS: &str = "minecraft:short_grass";
    const TANK: &str = "create:fluid_tank";
    const CREATIVE_TANK: &str = "create:creative_fluid_tank";
    const VAULT: &str = "create:item_vault";

    /// Runs the test `name` of this module by itself, with Create's blocks registered.
    fn registered(name: &str, run: impl FnOnce()) {
        isolated_assembly(&format!("glue::trains::structure::tests::{name}"), || {
            TestServer::with_extra_states(&[], &[], |_| {});
            run();
        });
    }

    fn bits(dirs: &[Dir]) -> u8 {
        dirs.iter().fold(0, |acc, d| acc | d.bit())
    }

    fn world() -> CreateWorld {
        CreateWorld::new(StateTable::new(
            states::FIRST,
            std::iter::empty::<(&str, std::iter::Empty<(&str, &str)>)>(),
        ))
    }

    fn attached(server: &mut TestServer, p: [i32; 3]) -> u8 {
        found_carrying(&server.level(), p).unwrap().attached
    }

    const STONE: &str = "minecraft:stone";
    const WHEEL_CELL: &str = "create:water_wheel_structure";

    /// What the two searches (`contraptions::found`, `found_carrying`) read at the block `name`
    /// of destroy speed `speed` and piston push reaction `reaction`: what they found, and
    /// whether it moves.
    fn both_searches(
        name: &'static str,
        speed: f32,
        reaction: crate::platform::PushReaction,
    ) -> (Option<bool>, Option<bool>) {
        let mut s = TestServer::with_states(&[(AIR, 0), (STONE, 1), (name, 2)]);
        s.place([0, 64, 0], name);
        s.destroy_speeds.insert(s.state(name), speed);
        s.push_reactions.insert(s.state(name), reaction);
        let lv = s.level();
        let movable = |f: Option<Found>| f.map(|f| f.movable);
        (
            movable(crate::glue::contraptions::found(&lv, [0, 64, 0])),
            movable(found_carrying(&lv, [0, 64, 0])),
        )
    }

    fn movable_to_both_searches(
        name: &'static str,
        speed: f32,
        reaction: crate::platform::PushReaction,
    ) -> bool {
        both_searches(name, speed, reaction) == (Some(true), Some(true))
    }

    /// `BeltBlock.rotate` (BeltBlock.java:616-631): a vertical belt turned a quarter clockwise (-90°) about Y
    /// goes from facing south (+Z) to west (-Z), so its start and end swap.
    #[test]
    fn a_vertical_belt_on_a_cart_swaps_its_ends_when_its_direction_flips() {
        use crate::glue::trains::test_server::{BELT_VERTICAL, BELT_VERTICAL_TURNED};
        isolated_assembly(
            "glue::trains::structure::tests::a_vertical_belt_on_a_cart_swaps_its_ends_when_its_direction_flips",
            || {
                let (s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    assert_eq!(
                        turned_state(&s, s.state(BELT_VERTICAL), -90, Axis::Y),
                        s.state(BELT_VERTICAL_TURNED)
                    );
                });
            },
        );
    }

    #[test]
    fn a_train_takes_a_powered_shaft_as_a_shaft() {
        use crate::glue::trains::test_server::SHAFT_X;
        isolated_assembly(
            "glue::trains::structure::tests::a_train_takes_a_powered_shaft_as_a_shaft",
            || {
                const POWERED: &str = "create:powered_shaft[axis=x,waterlogged=false]";
                let (mut s, world) = TestServer::with_extra_states(&[], &[(POWERED, 0)], |_| {});
                s.place([0, 64, 0], POWERED);
                with_test_world(world, || {
                    let shaft = super::super::car_id(s.state(SHAFT_X));
                    let found = found_carrying(&s.level(), [0, 64, 0]).unwrap();
                    assert_eq!(found.state, shaft);
                });
            },
        );
    }

    #[test]
    fn a_train_takes_a_bogey_with_its_block_entity() {
        use crate::glue::trains::bogey;
        isolated_assembly(
            "glue::trains::structure::tests::a_train_takes_a_bogey_with_its_block_entity",
            || {
                const BOGEY: &str = "create:small_bogey[axis=x,waterlogged=false]";
                static KIND: std::sync::OnceLock<crate::platform::BlockEntityTypeKey> =
                    std::sync::OnceLock::new();
                let (mut s, world) = TestServer::with_extra_states(&[], &[(BOGEY, 0)], |r| {
                    let kind = r
                        .block_entity_type(bogey::TYPE)
                        .blocks(&["create:small_bogey"])
                        .build();
                    let _ = KIND.set(kind);
                });
                s.place([0, 64, 0], BOGEY);
                s.set_entity_kind([0, 64, 0], *KIND.get().unwrap());
                with_test_world(world, || {
                    assert!(found_carrying(&s.level(), [0, 64, 0]).unwrap().movable);
                });
            },
        );
    }

    #[test]
    fn a_train_takes_a_block_with_another_mods_or_the_games_block_entity() {
        isolated_assembly(
            "glue::trains::structure::tests::a_train_takes_a_block_with_another_mods_or_the_games_block_entity",
            || {
                const SIGN: &str = "minecraft:oak_sign";
                static KIND: std::sync::OnceLock<crate::platform::BlockEntityTypeKey> =
                    std::sync::OnceLock::new();
                let (mut s, world) = TestServer::with_extra_states(&[], &[(SIGN, 0)], |r| {
                    r.block_key(SIGN);
                    let kind = r.block_entity_type("mymod:sign").blocks(&[SIGN]).build();
                    let _ = KIND.set(kind);
                });
                s.place([0, 64, 0], SIGN);
                s.set_entity_kind([0, 64, 0], *KIND.get().unwrap());
                with_test_world(world, || {
                    assert!(found_carrying(&s.level(), [0, 64, 0]).unwrap().movable);
                });
            },
        );
    }

    #[test]
    fn the_water_wheel_structure_is_unmovable_to_every_search() {
        registered(
            "the_water_wheel_structure_is_unmovable_to_every_search",
            || {
                // `WaterWheelStructuralBlock.getPistonPushReaction`: `BLOCK`.
                assert!(!movable_to_both_searches(
                    WHEEL_CELL,
                    2.0,
                    crate::platform::PushReaction::Immoveable
                ));
            },
        );
    }

    #[test]
    fn an_ordinary_block_is_movable_to_every_search() {
        registered("an_ordinary_block_is_movable_to_every_search", || {
            assert!(movable_to_both_searches(
                STONE,
                1.5,
                crate::platform::PushReaction::PushPull
            ));
        });
    }

    #[test]
    fn a_block_that_cannot_be_broken_is_unmovable_to_every_search() {
        registered(
            "a_block_that_cannot_be_broken_is_unmovable_to_every_search",
            || {
                // `isMovementAllowedFallback`: `getDestroySpeed == -1`.
                for name in [
                    "minecraft:light",
                    "minecraft:barrier",
                    "minecraft:bedrock",
                    "minecraft:end_portal_frame",
                ] {
                    assert_eq!(
                        both_searches(name, -1.0, crate::platform::PushReaction::PushPull),
                        (Some(false), Some(false)),
                        "{name}"
                    );
                    assert_eq!(
                        both_searches(name, 0.0, crate::platform::PushReaction::PushPull),
                        (Some(true), Some(true)),
                        "{name}: breakable after all"
                    );
                }
            },
        );
    }

    #[test]
    fn a_block_with_nothing_to_move_stays_unless_it_is_brittle() {
        registered(
            "a_block_with_nothing_to_move_stays_unless_it_is_brittle",
            || {
                // `isMovementNecessaryFallback`: a block with no collision shape needn't move; a brittle
                // one goes whatever its shape.
                const TORCH: &str = "minecraft:torch";
                let mut s =
                    TestServer::with_states(&[(AIR, 0), (STONE, 1), (GRASS, 2), (TORCH, 3)]);
                s.place([0, 64, 0], GRASS);
                s.place([0, 64, 1], TORCH);
                let (grass, torch) = (s.state(GRASS), s.state(TORCH));
                {
                    let lv = s.level();
                    assert_eq!(
                        both_cells(&lv, [0, 64, 0], [0, 64, 1]),
                        (Some(true), Some(true)),
                        "solid, both need moving"
                    );
                }
                s.hollow.insert(grass);
                s.hollow.insert(torch);
                let lv = s.level();
                assert_eq!(
                    both_cells(&lv, [0, 64, 0], [0, 64, 1]),
                    (Some(false), Some(true)),
                    "hollow: the grass needn't move, the torch does"
                );
            },
        );
    }

    #[test]
    fn a_piston_pushing_into_an_unbreakable_block_fails_even_when_nothing_would_move() {
        registered(
            "a_piston_pushing_into_an_unbreakable_block_fails_even_when_nothing_would_move",
            || {
                // `Contraption.moveBlock` asks `isMovementAllowed` of the block ahead before anything
                // else of it: a light block (`getDestroySpeed == -1`, no collision shape) ahead refuses
                // the move; a block a piston can push through doesn't.
                const LIGHT: &str = "minecraft:light";
                let mut s =
                    TestServer::with_states(&[(AIR, 0), (STONE, 1), (LIGHT, 2), (GRASS, 3)]);
                for x in [0, 2] {
                    s.place([x, 64, 0], STONE);
                }
                for (x, name, speed) in [(1, LIGHT, -1.0), (3, GRASS, 0.0)] {
                    s.place([x, 64, 0], name);
                    s.hollow.insert(s.state(name));
                    s.destroy_speeds.insert(s.state(name), speed);
                }
                let stone = crate::glue::contraptions::num(s.state(STONE));
                let lv = s.level();
                let gather = |start: [i32; 3]| {
                    create_engine::piston::gather_piston(start, Dir::East, false, false, &[], |p| {
                        crate::glue::contraptions::found(&lv, p)
                    })
                };
                assert_eq!(gather([0, 64, 0]), Err(Refused::Unmovable([1, 64, 0])));
                assert_eq!(gather([2, 64, 0]), Ok(vec![([0, 0, 0], stone)]));
            },
        );
    }

    /// What the contraptions' search reads at `a` and at `b`: whether each needs moving.
    fn both_cells(lv: &ServerLevel<'_>, a: [i32; 3], b: [i32; 3]) -> (Option<bool>, Option<bool>) {
        (
            crate::glue::contraptions::found(lv, a).map(|f| f.necessary),
            crate::glue::contraptions::found(lv, b).map(|f| f.necessary),
        )
    }

    #[test]
    fn a_formed_fluid_tank_is_attached_to_its_own_blocks_only() {
        registered(
            "a_formed_fluid_tank_is_attached_to_its_own_blocks_only",
            || {
                let mut s = TestServer::with_states(&[(AIR, 0), (TANK, 1)]);
                let mut world = world();
                let square = [[0, 64, 0], [1, 64, 0], [0, 64, 1], [1, 64, 1]];
                for p in square {
                    world.dims[0].tanks.place(p);
                    world.dims[0].tanks.tick(p);
                }
                for p in square.into_iter().chain([[5, 64, 0]]) {
                    s.place(p, TANK);
                }
                world.dims[0].tanks.place([5, 64, 0]);
                assert_eq!(world.dims[0].tanks.get([1, 64, 1]).unwrap().1.width, 2);

                with_test_world(world, || {
                    assert_eq!(attached(&mut s, [0, 64, 0]), bits(&[Dir::East, Dir::South]));
                    assert_eq!(attached(&mut s, [1, 64, 1]), bits(&[Dir::West, Dir::North]));
                    assert_eq!(attached(&mut s, [5, 64, 0]), 0);
                });
            },
        );
    }

    /// `CreativeFluidTankBlock` is a `FluidTankBlock`; a plain tank beside is another tank.
    #[test]
    fn a_formed_creative_tank_is_attached_to_its_own_blocks_only() {
        registered(
            "a_formed_creative_tank_is_attached_to_its_own_blocks_only",
            || {
                let mut s = TestServer::with_states(&[(AIR, 0), (TANK, 1), (CREATIVE_TANK, 2)]);
                let mut world = world();
                let square = [[0, 64, 0], [1, 64, 0], [0, 64, 1], [1, 64, 1]];
                for p in square {
                    world.dims[0].creative_tanks.place(p);
                    world.dims[0].creative_tanks.tick(p);
                    s.place(p, CREATIVE_TANK);
                }
                world.dims[0].creative_tanks.place([5, 64, 0]);
                s.place([5, 64, 0], CREATIVE_TANK);
                for p in [[2, 64, 0], [6, 64, 0]] {
                    world.dims[0].tanks.place(p);
                    s.place(p, TANK);
                }

                with_test_world(world, || {
                    assert_eq!(attached(&mut s, [0, 64, 0]), bits(&[Dir::East, Dir::South]));
                    assert_eq!(attached(&mut s, [1, 64, 0]), bits(&[Dir::West, Dir::South]));
                    assert_eq!(attached(&mut s, [1, 64, 1]), bits(&[Dir::West, Dir::North]));
                    for alone in [[2, 64, 0], [5, 64, 0], [6, 64, 0]] {
                        assert_eq!(attached(&mut s, alone), 0);
                    }
                });
            },
        );
    }

    #[test]
    fn a_formed_item_vault_is_attached_to_its_own_blocks_only() {
        registered(
            "a_formed_item_vault_is_attached_to_its_own_blocks_only",
            || {
                let mut s = TestServer::with_states(&[(AIR, 0), (VAULT, 1)]);
                let mut world = world();
                let mut blocks = Vec::new();
                for y in 0..3 {
                    for x in 0..2 {
                        for z in 0..2 {
                            blocks.push(create_engine::vault::offset([0, 64, 0], Axis::Z, y, x, z));
                        }
                    }
                }
                for &p in &blocks {
                    world.dims[0].vaults.placed(p, Axis::Z, false);
                    world.dims[0].vaults.tick();
                    s.place(p, VAULT);
                }
                world.dims[0].vaults.placed([5, 64, 0], Axis::Z, false);
                s.place([5, 64, 0], VAULT);
                assert_eq!(
                    world.dims[0].vaults.controller_of([1, 65, 2]),
                    Some([0, 64, 0])
                );

                with_test_world(world, || {
                    assert_eq!(
                        attached(&mut s, [0, 64, 0]),
                        bits(&[Dir::East, Dir::Up, Dir::South])
                    );
                    assert_eq!(
                        attached(&mut s, [1, 65, 1]),
                        bits(&[Dir::West, Dir::Down, Dir::North, Dir::South])
                    );
                    assert_eq!(attached(&mut s, [5, 64, 0]), 0);
                });
            },
        );
    }
}
