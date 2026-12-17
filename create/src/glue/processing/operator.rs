//! `AssemblyOperatorBlockItem`, the item of the mechanical press, the mechanical mixer, the
//! spout and the deployer: placed on top of what it works on (a horizontal belt, a basin, a
//! depot or a weighted ejector), it goes two above it, leaving room for its head, whisk or
//! nozzle; with that spot taken nothing is placed. Elsewhere it places as a block item does.
//!
//! The placement two above is `BlockItem.place` with the click moved there
//! (`AssemblyOperatorUseContext`: the top face of that spot): the state Create gives the block
//! there (`logistics::placement::placed_state`), the spot free of entities, the placement's
//! `entity_place` (the placer's ownership, the symmetry wand) coming from `place_block`, the
//! place sound, one used up outside creative.

use super::super::items::{obstructed, sneaking};
use super::super::server::ServerLevel;
use super::super::states;
use crate::glue::names::Named as _;
use crate::platform::{
    BlockFace, BlockState, ClientHost, HostBlockStates, HostSide, InteractionResult, ItemPart,
    Registrar, ServerHost, UseOnEvent,
};
use create_engine::Block;
use create_engine::belt::Slope;
use create_engine::kinetics::Dir;
use create_engine::parts::StateInfo;

/// The blocks whose items are `AssemblyOperatorBlockItem`s (`AllBlocks`).
const OPERATORS: [Block; 4] = [
    Block::MechanicalPress,
    Block::MechanicalMixer,
    Block::Spout,
    Block::Deployer,
];

pub(super) fn register(r: &mut dyn Registrar) {
    for block in OPERATORS {
        let item = r.item_key(&format!("create:{}", block.name()));
        r.item_part(item, OperatorItem);
    }
}

/// `operatesOn`: a horizontal belt, a basin, a depot or a weighted ejector.
fn operates_on(
    (block, info): (Block, StateInfo),
    state: impl FnOnce() -> Option<BlockState>,
) -> bool {
    match block {
        Block::Belt => {
            info.belt.is_some_and(|s| s.slope == Slope::Horizontal)
                && state().is_some_and(|state| states::aliased(state).is_none())
        }
        Block::Depot => state().is_some_and(|state| states::aliased(state).is_none()),
        Block::Basin | Block::WeightedEjector => true,
        _ => false,
    }
}

/// `place`'s test: the block placed on (behind the clicked face of the spot the item would go)
/// when it is clicked from above and operated on, and so the spot two above it.
/// `operates_at` checks the support, `replaceable` whether a spot can be replaced.
fn moved_spot(
    event: &UseOnEvent<'_>,
    operates_at: impl Fn([i32; 3]) -> bool,
    replaceable: impl Fn([i32; 3]) -> bool,
) -> Option<[i32; 3]> {
    if event.face != [0, 1, 0] {
        return None;
    }
    // `context.getClickedPos().relative(context.getClickedFace().getOpposite())`: the clicked
    // block, or the one under it when the clicked block is replaced.
    let p = event.pos;
    let on = if replaceable(p) {
        [p[0], p[1] - 1, p[2]]
    } else {
        p
    };
    operates_at(on).then(|| [on[0], on[1] + 2, on[2]])
}

struct OperatorItem;

#[crate::platform::sunrise_part]
impl ItemPart for OperatorItem {
    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        match host {
            HostSide::Server(host) => use_on(host, event),
            HostSide::Client(host) => predict(host, event),
        }
    }
}

/// The client's answer, as the server's will be, so it does not place the block where the
/// item would go elsewhere.
fn predict(host: &mut dyn ClientHost, event: &UseOnEvent<'_>) -> Option<InteractionResult> {
    let level = host.level(host.dimension())?;
    let facts = host.block_states();
    let state_at = |p: [i32; 3]| level.block_state(&*host, p);
    let operates_at = |pos| {
        state_at(pos).is_some_and(|state| {
            super::super::client_state(&*host, state)
                .is_some_and(|info| operates_on(info, || Some(state)))
        })
    };
    let replaceable = |p: [i32; 3]| state_at(p).is_some_and(|s| facts.replaceable(s) == Some(true));
    let up = moved_spot(event, operates_at, replaceable)?;
    Some(if replaceable(up) {
        InteractionResult::Success
    } else {
        InteractionResult::Fail
    })
}

fn use_on(host: &mut dyn ServerHost, event: &UseOnEvent<'_>) -> Option<InteractionResult> {
    let player = crate::glue::player_of(&*host, event.player)?;
    let dimension = player.dimension(&*host)?.to_string();
    let mut lv = ServerLevel::new(host, &dimension)?;
    let operates_at = |pos| {
        lv.info(pos)
            .is_some_and(|info| operates_on(info, || lv.block_state(pos)))
    };
    let up = moved_spot(event, operates_at, |p| lv.free(p))?;
    // `if (level.getBlockState(placedOnPos.above(2)).canBeReplaced()) .. else return FAIL`.
    if !lv.free(up) {
        return Some(InteractionResult::Fail);
    }
    let block = OPERATORS
        .into_iter()
        .find(|b| event.stack.item().name(&*lv.host) == format!("create:{}", b.name()))?;
    // `getPlacementState` with the click on the top face of the spot.
    let state = {
        let facts = lv.host.block_states();
        let default = lv.host.block_state_default(states::key(block))?;
        let set = |s: BlockState, k: &str, v: &str| s.with(&facts, k, v).unwrap_or(s);
        let water = lv
            .block_state(up)
            .and_then(|s| lv.host.block_state_string(s))
            .is_some_and(|t| t == "minecraft:water[level=0]");
        let default = if water {
            set(default, "waterlogged", "true")
        } else {
            default
        };
        let rotation = player.entity().rotation(&*lv.host).unwrap_or([0.0, 0.0]);
        let ctx = create_engine::place::Context {
            yaw: rotation[0],
            pitch: rotation[1],
            sneaking: sneaking(&*lv.host, player),
            clicked_face: Dir::Up,
            operator: true,
        };
        let neighbours = create_engine::place::Neighbours(&|pos| lv.info(pos));
        match super::super::logistics::placement::placed_state(
            block,
            default,
            water,
            up,
            ctx,
            &set,
            &neighbours,
        ) {
            Some(None) => return Some(InteractionResult::Fail),
            Some(Some(s)) => s,
            None => default,
        }
    };
    // `BlockItem.canPlace`: no entity in the way.
    if obstructed(&lv, state, up) {
        return Some(InteractionResult::Fail);
    }
    // `BlockItem.placeBlock`; `place_block` tells every `entity_place` listener, a veto comes
    // back as `Canceled`.
    let level = lv.level;
    if player
        .place_block(&mut *lv.host, level, up, state, BlockFace::Up, true)
        .is_err()
    {
        return Some(InteractionResult::Fail);
    }
    if !crate::glue::items::use_one(&mut *lv.host, player, event.hand) {
        return Some(InteractionResult::Fail);
    }
    lv.place_sound(up);
    Some(InteractionResult::Success)
}

#[cfg(test)]
mod tests {
    use super::operates_on;
    use crate::glue::logistics::{arms, direct_input_at, insert_into_from};
    use crate::glue::server::update_all;
    use crate::glue::states;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use create_engine::Block;
    use create_engine::belt::Item;
    use create_engine::depot;
    use create_engine::kinetics::Dir;

    #[test]
    fn a_depot_alias_takes_belt_input_but_is_not_an_operator_or_arm_target() {
        isolated_assembly(
            "glue::processing::operator::tests::a_depot_alias_takes_belt_input_but_is_not_an_operator_or_arm_target",
            || {
                let extra = [("create:depot", 0), ("addon:depot[polished=true]", 0)];
                let (mut server, world) = TestServer::with_extra_states_and_items(
                    &extra,
                    &["minecraft:iron_ingot"],
                    |registrar| {
                        states::add_alias(registrar, "addon:depot", Block::Depot).unwrap();
                    },
                );
                with_test_world(world, || {
                    let registered =
                        crate::platform::__private::parts_installation::block_container(
                            "addon:depot",
                        )
                        .expect("the alias depot container");
                    assert_eq!(registered.slots, depot::SLOTS);
                    assert_eq!(registered.inputs, vec![0]);
                    let item = Item::new("minecraft:iron_ingot", 2, 0, true);
                    for (index, (name, _)) in extra.into_iter().enumerate() {
                        let pos = [index as i32 * 3, 64, 0];
                        let state = server.state(name);
                        assert!(server.level().set_state(pos, state, update_all()));
                        server.container(pos, name, depot::SLOTS);
                        let own = index == 0;
                        {
                            let mut level = server.level();
                            assert_eq!(operates_on(level.info(pos).unwrap(), || Some(state)), own);
                            assert_eq!(arms::arm_point(&level, pos).is_some(), own);
                            assert!(direct_input_at(&level, pos));
                            assert_eq!(
                                crate::glue::logistics::handle_insertion(
                                    &mut level,
                                    pos,
                                    Dir::East,
                                    &item,
                                    true,
                                    true
                                ),
                                Some(0),
                                "{name} empty"
                            );
                        }
                        let stack = server.stack("minecraft:iron_ingot", 2);
                        server.put_slot(pos, 0, Some(stack));
                        let mut level = server.level();
                        assert_eq!(
                            insert_into_from(&mut level, pos, Dir::East, &item, true),
                            Some(2),
                            "{name} full"
                        );
                    }
                });
            },
        );
    }
    #[test]
    fn a_belt_alias_forms_a_powered_chain_without_becoming_an_arm_or_operator_target() {
        use crate::glue::logistics::arms;
        use crate::glue::server::update_all;
        use crate::glue::states;
        use crate::glue::trains::test_server::{MOTOR, TestServer, isolated_assembly};
        use crate::glue::world::{with_test_world, with_world};
        use create_engine::Block;

        isolated_assembly(
            "glue::processing::operator::tests::a_belt_alias_forms_a_powered_chain_without_becoming_an_arm_or_operator_target",
            || {
                let props: states::tests::Props = &[
                    ("facing", &["south", "east", "west"]),
                    ("part", &["start", "middle", "end"]),
                    ("slope", &["horizontal", "vertical"]),
                ];
                let mut extra = states::tests::every_state("addon:belt", props, &[]);
                extra.extend(states::tests::every_state("create:belt", props, &[]));
                let (mut server, world) = TestServer::with_extra_states(&[], &extra, |registrar| {
                    states::add_alias(registrar, "addon:belt", Block::Belt).unwrap();
                });
                with_test_world(world, || {
                    let motor = server.state(MOTOR);
                    assert!(server.level().set_state([-1, 64, 0], motor, update_all()));
                    for (index, part) in ["start", "middle", "end"].into_iter().enumerate() {
                        let state = server.state(&format!(
                            "addon:belt[facing=south,part={part},slope=horizontal]"
                        ));
                        let pos = [0, 64, index as i32];
                        assert!(server.level().set_state(pos, state, update_all()));
                        assert!(!operates_on(server.level().info(pos).unwrap(), || Some(
                            state
                        )));
                        assert!(arms::arm_point(&server.level(), pos).is_none());
                    }
                    with_world(|world| {
                        let mut turns = world.block_entity_ticks(0, 0);
                        while turns.next(world).is_some() {}
                        world.tick(0, &mut Vec::new());
                        assert_eq!(world.belt_chain(0, [0, 64, 1]).unwrap().len(), 3);
                        assert_ne!(world.speed(0, [0, 64, 0]).unwrap(), 0.0);
                    })
                    .unwrap();
                });
            },
        );
    }
}
