//! `getStateForPlacement` of Create's fluid blocks placed from an item: fluid pipes straight
//! toward the player's view when nothing is around (`FluidPipeBlock`), pumps turned to a pipe
//! beside them (`PumpBlock`), valves, smart pipes and hose pulleys by the shafts and pipes
//! around them, and steam engines and whistles on a tank (refused without one).
//! Placement reads the same neighbouring block states on both sides.

use super::super::states;
use super::super::world::{level_index, with_world};
use crate::glue::kinetics::dir_name;
use crate::platform::{BlockPart, BlockState, LevelHost, StateForPlacementEvent};
use create_engine::Block;
use create_engine::fluids::{self, Cell, Gate};
use create_engine::kinetics::{Axis, Dir};
use create_engine::parts::StateInfo;
use create_engine::place::{
    Context, Neighbours, horizontal_direction, nearest_looking_directions, ordered_by_nearest,
};
use create_engine::steam::Face;

/// The blocks this module places.
pub(super) const PLACED: [Block; 7] = [
    Block::FluidPipe,
    Block::MechanicalPump,
    Block::FluidValve,
    Block::SmartFluidPipe,
    Block::HosePulley,
    Block::SteamWhistle,
    Block::SteamEngine,
];

pub(super) struct Placement;

fn flag(b: bool) -> &'static str {
    if b { "true" } else { "false" }
}

/// The Create block and its properties read from the placement's level.
fn create_block(level: &dyn LevelHost, p: [i32; 3]) -> Option<(Block, StateInfo, BlockState)> {
    let state = level.block_state(p)?;
    let (block, info) = states::level_info(level, state)?;
    Some((block, info, state))
}

/// A pipe state's open sides, read from its properties.
fn sides(level: &dyn LevelHost, state: BlockState) -> u8 {
    let text = level.state_string(state).unwrap_or_default();
    let (_, props) = states::split(&text);
    Dir::ALL
        .into_iter()
        .filter(|d| props.contains(&(dir_name(*d), "true")))
        .fold(0, |m, d| m | d.bit())
}

/// What the block at `p`, entered by way `toward` from the pipe, is to a pipe
/// (`FluidPipeBlock.canConnectTo`), as the pipes see it (`pipes::pipe_cell_toward`): Create's
/// fluid stores by whether their `FLUIDS` answers on that face; anything a pipe doesn't join is
/// solid here.
fn cell(level: &dyn LevelHost, p: [i32; 3], toward: Dir) -> Cell {
    let Some((block, info, state)) = create_block(level, p) else {
        let text = level
            .block_state(p)
            .and_then(|s| level.state_string(s))
            .unwrap_or_default();
        let (name, props) = states::split(&text);
        return if fluids::vanilla_target(name, props.iter().any(|(k, _)| *k == "honey_level")) {
            Cell::VanillaTarget
        } else {
            Cell::Solid
        };
    };
    let axis = |a: Option<Axis>| a.map_or(Cell::Solid, |a| Cell::Axis(a, Gate::Open));
    match block {
        Block::FluidPipe => {
            let data = level
                .block_entity(p)
                .and_then(|e| level.block_entity_data(e));
            let bracket = data.is_some_and(|d| crate::glue::decor::shows_bracket(&d));
            fluids::joined_pipe(sides(level, state), bracket)
        }
        Block::EncasedFluidPipe => Cell::Encased(sides(level, state)),
        Block::MechanicalPump => info.facing.map_or(Cell::Solid, Cell::Pump),
        Block::FluidTank
        | Block::CreativeFluidTank
        | Block::Spout
        | Block::ItemDrain
        | Block::PortableFluidInterface
        | Block::Basin => {
            if create_engine::fluid_handler::answers(block, Some(toward.opposite()), None) {
                Cell::Tank
            } else {
                Cell::Solid
            }
        }
        Block::GlassFluidPipe => axis(info.axis),
        Block::FluidValve => axis(
            info.facing
                .map(|f| fluids::valve_pipe_axis(f, info.along_first)),
        ),
        Block::SmartFluidPipe => axis(
            info.facing
                .map(|f| fluids::smart_pipe_axis(info.face == Some(Face::Wall), f)),
        ),
        Block::HosePulley => info.facing.map_or(Cell::Solid, |f| {
            Cell::Port(create_engine::hose::pipe_side(f))
        }),
        _ => Cell::Solid,
    }
}

fn offset(p: [i32; 3], d: Dir) -> [i32; 3] {
    let o = d.offset();
    [p[0] + o[0], p[1] + o[1], p[2] + o[2]]
}

fn set(level: &dyn LevelHost, state: BlockState, props: &[(&str, &str)]) -> BlockState {
    props.iter().fold(state, |s, (k, v)| {
        level.state_with_property(s, k, v).unwrap_or(s)
    })
}

#[crate::platform::sunrise_part]
impl BlockPart for Placement {
    fn state_for_placement(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut StateForPlacementEvent<'_>,
    ) -> Option<Option<BlockState>> {
        let (level, _) = states::level_view(level);
        let block = states::level_block(level, event.state)?;
        let c = event.context;
        let pos = [c.pos.x, c.pos.y, c.pos.z];
        let (yaw, pitch, sneaking) = states::placement_view(c.source);
        let nearest = ordered_by_nearest(yaw, pitch)[0];
        let horizontal = horizontal_direction(yaw);
        let clicked = Dir::ALL[c.face as usize];
        let looking = nearest_looking_directions(
            Context {
                yaw,
                pitch,
                sneaking,
                clicked_face: clicked,
                operator: false,
            },
            c.replace_clicked,
        );
        let joins = |d: Dir| fluids::connects(cell(level, offset(pos, d), d), d);
        let neighbours = Neighbours(&|p| states::level_info_at(level, p));
        let shaft = |d: Dir| neighbours.has_shaft_towards(offset(pos, d), d.opposite());
        let state = event.state;
        // `withWater` (pipes and pumps are `ProperWaterloggedBlock`s).
        let water = crate::glue::logistics::placement::in_water(level, event);
        let placed = match block {
            // FluidPipeBlock.getStateForPlacement: `updateBlockState` preferring the view.
            Block::FluidPipe => {
                let s = fluids::pipe_sides(0, |d| cell(level, offset(pos, d), d), nearest);
                let mut props: Vec<(&str, &str)> = Dir::ALL
                    .into_iter()
                    .map(|d| (dir_name(d), flag(s & d.bit() != 0)))
                    .collect();
                props.push(("waterlogged", flag(water)));
                set(level, state, &props)
            }
            // PumpBlock.getStateForPlacement: DirectionalKineticBlock's facing, turned to the
            // pipe beside it nearest that facing unless it is on the facing's axis or the player
            // sneaks.
            Block::MechanicalPump => {
                let target = if sneaking {
                    nearest
                } else {
                    nearest.opposite()
                };
                let facing = match create_engine::place::preferred(false, shaft) {
                    Some(p) if !sneaking => p.opposite(),
                    _ => target,
                };
                let mut best: Option<(Dir, i32)> = None;
                for d in Dir::ALL {
                    if !joins(d) {
                        continue;
                    }
                    let (a, b) = (d.offset(), target.offset());
                    let dist = (0..3).map(|i| (a[i] - b[i]).pow(2)).sum::<i32>();
                    if best.is_some_and(|(_, bd)| dist > bd) {
                        continue;
                    }
                    best = Some((d, dist));
                }
                let facing = match best {
                    Some((d, _)) if d.axis() != target.axis() && !sneaking => d,
                    _ => facing,
                };
                set(
                    level,
                    state,
                    &[("facing", dir_name(facing)), ("waterlogged", flag(water))],
                )
            }
            // FluidValveBlock (DirectionalAxisKineticBlock) placed among shafts and pipes.
            Block::FluidValve => {
                let (facing, along) =
                    fluids::valve_placement(nearest, sneaking, horizontal, shaft, joins);
                set(
                    level,
                    state,
                    &[
                        ("facing", dir_name(facing)),
                        ("axis_along_first", flag(along)),
                    ],
                )
            }
            // SmartFluidPipeBlock: on the face clicked, then turned to the pipes around it.
            Block::SmartFluidPipe => {
                let (mut face, mut facing) = match looking[0] {
                    Dir::Up => (Face::Ceiling, horizontal),
                    Dir::Down => (Face::Floor, horizontal),
                    d => (Face::Wall, d.opposite()),
                };
                if let Some((f, d)) = fluids::smart_pipe_placement(joins, looking, face, facing) {
                    (face, facing) = (f, d);
                }
                set(
                    level,
                    state,
                    &[("face", face.name()), ("facing", dir_name(facing))],
                )
            }
            // HosePulleyBlock.getStateForPlacement.
            Block::HosePulley => {
                let facing = create_engine::hose::placement(shaft, joins, horizontal);
                set(level, state, &[("facing", dir_name(facing))])
            }
            // WhistleBlock.getStateForPlacement: on the tank it is attached to, or not at all;
            // `powered` from `hasNeighborSignal`.
            Block::SteamWhistle => {
                let (wall, facing) = create_engine::whistle::placement(clicked, horizontal);
                let tank = offset(pos, create_engine::whistle::attached(wall, facing));
                let on_tank = create_block(level, tank).is_some_and(|(b, _, _)| {
                    matches!(b, Block::FluidTank | Block::CreativeFluidTank)
                });
                if !on_tank {
                    return Some(None);
                }
                let powered = level.has_neighbor_signal(pos).unwrap_or_default();
                set(
                    level,
                    state,
                    &[
                        ("wall", flag(wall)),
                        ("facing", dir_name(facing)),
                        ("powered", flag(powered)),
                    ],
                )
            }
            // SteamEngineBlock: on the tank clicked or nearest the view, or not at all (`canSurvive`).
            Block::SteamEngine => {
                let tank = |d: Dir| {
                    create_block(level, offset(pos, d)).is_some_and(|(b, _, _)| {
                        matches!(b, Block::FluidTank | Block::CreativeFluidTank)
                    })
                };
                let Some((face, facing)) =
                    create_engine::steam::placement(looking, horizontal, tank)
                else {
                    return Some(None);
                };
                set(
                    level,
                    state,
                    &[("face", face.name()), ("facing", dir_name(facing))],
                )
            }
            _ => return None,
        };
        (placed != state).then_some(Some(placed))
    }
}

/// `FluidTankItem.tryMultiPlace`: a tank placed by a player (not sneaking) on the top or bottom
/// of a tank wider than one fills the rest of that layer with tanks, when the layer is free,
/// the player has the tanks (creative: always) and no wand of symmetry in the hotbar. Done in the
/// level's next tick, as the placement is not finished yet (its stack not used up).
pub(super) struct TankItem;

/// Tank layers to fill: level, the player, the hand holding the tanks, the positions.
type Layer = (
    usize,
    crate::platform::PlayerRef,
    crate::platform::Hand,
    Vec<[i32; 3]>,
);

thread_local! {
    static LAYERS: std::cell::RefCell<Vec<Layer>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub(super) fn reset() {
    LAYERS.with_borrow_mut(Vec::clear);
}

#[crate::platform::sunrise_part]
impl crate::platform::ItemPart for TankItem {
    fn on_block_placed_by(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        event: &mut crate::platform::OnBlockPlacedByEvent<'_>,
    ) {
        use super::super::items;
        let Some(player) = event.placer else {
            return;
        };
        // The accepted placement can be followed immediately by a save. Publish
        // FluidTankBlockEntity.write state, including pending updateConnectivity,
        // before any optional layer placement is queued.
        if let Some(dimension) = event.level.dimension().id(&*host).map(str::to_owned) {
            let dimension = dimension.to_string();
            if let Some(mut lv) = super::super::server::ServerLevel::new(host, &dimension) {
                super::super::persist::publish(&mut lv);
            }
        }
        if items::sneaking(&*host, player) {
            return;
        }
        let up = match event.face {
            crate::platform::BlockFace::Up => true,
            crate::platform::BlockFace::Down => false,
            _ => return,
        };
        let Some(dim) = event
            .level
            .dimension()
            .id(&*host)
            .map(str::to_owned)
            .and_then(|d| level_index(&d.to_string()))
        else {
            return;
        };
        let pos = event.pos;
        let on = [pos[0], pos[1] + if up { -1 } else { 1 }, pos[2]];
        let Some((c, m)) = with_world(|w| w.tank(dim, on)).flatten() else {
            return;
        };
        if m.width == 1 || items::symmetry::present_in_hotbar(&*host, player) {
            return;
        }
        let start_y = if up {
            c[1] + i32::from(m.height)
        } else {
            c[1] - 1
        };
        if start_y != pos[1] {
            return;
        }
        let level = event.level;
        let mut free = Vec::new();
        for x in 0..i32::from(m.width) {
            for z in 0..i32::from(m.width) {
                let p = [c[0] + x, start_y, c[2] + z];
                if p == pos {
                    continue;
                }
                let Some(state) = level.block_state(&*host, p) else {
                    return;
                };
                let tank = states::id(state).is_some_and(|id| {
                    with_world(|w| w.table.get(id).map(|(b, _)| b))
                        .flatten()
                        .is_some_and(|b| matches!(b, Block::FluidTank | Block::CreativeFluidTank))
                });
                if tank {
                    continue;
                }
                if crate::platform::HostBlockStates::block_states(&*host).replaceable(state)
                    != Some(true)
                {
                    return;
                }
                free.push(p);
            }
        }
        if free.is_empty() {
            return;
        }
        // The stack still holds the tank just placed (it is used up after this).
        let tank_key = event.stack.item();
        let hand = [crate::platform::Hand::Main, crate::platform::Hand::Off]
            .into_iter()
            .find(|h| items::held(&*host, player, *h).is_some_and(|s| s.item() == tank_key));
        let Some(hand) = hand else {
            return;
        };
        if !items::creative(&*host, player) && event.stack.count() < free.len() as u32 + 1 {
            return;
        }
        LAYERS.with_borrow_mut(|l| l.push((dim, player, hand, free)));
    }
}

/// The tank layers asked for in this level: each free place takes a tank (`super.place` with
/// the tank sound silenced), the player's stack one each outside creative.
pub(super) fn tick_layers(lv: &mut super::ServerLevel<'_>) {
    use super::super::items;
    let dim = lv.dim;
    let layers: Vec<Layer> = LAYERS.with_borrow_mut(|l| {
        if l.is_empty() {
            return Vec::new();
        }
        let (here, rest): (Vec<_>, Vec<_>) = l.drain(..).partition(|e| e.0 == dim);
        *l = rest;
        here
    });
    for (_, player, hand, free) in layers {
        let Some(state) = super::state_with(lv, "create:fluid_tank", &[]) else {
            continue;
        };
        let creative = items::creative(&*lv.host, player);
        for p in free {
            if !super::replaceable(lv, p) {
                continue;
            }
            if !creative {
                let has = items::held(&*lv.host, player, hand).is_some_and(|s| {
                    super::machines::item_name(&*lv.host, &s) == "create:fluid_tank"
                });
                if !has {
                    break;
                }
            }
            if !lv.set_state(p, state, super::all()) {
                continue;
            }
            if !items::use_one(lv.host, player, hand) {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `FluidPipeBlock.canConnectTo`: a block with a fluid capability on that face.
    #[test]
    fn a_pipe_joins_a_portable_fluid_interface() {
        use crate::glue::trains::test_server::{
            PORTABLE_FLUID_INTERFACE, TestServer, isolated_assembly,
        };
        isolated_assembly(
            "glue::fluids::place::tests::a_pipe_joins_a_portable_fluid_interface",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                s.place([5, 64, 5], PORTABLE_FLUID_INTERFACE);
                crate::glue::world::with_test_world(world, || {
                    let cell = cell(&s.level_view(), [5, 64, 5], Dir::East);
                    assert!(matches!(cell, Cell::Tank));
                });
            },
        );
    }

    /// Issue #1571, `FluidTankItem.tryMultiPlace`: a layer goes around any tank in it, and none is
    /// placed with a wand of symmetry in the hotbar.
    #[test]
    fn a_layer_of_tanks_goes_around_a_creative_tank() {
        use crate::glue::trains::test_server::{FLUID_TANK, TestServer, isolated_assembly};
        use crate::platform::__private::OnBlockPlacedByCall;
        const CREATIVE: &str = "create:creative_fluid_tank[bottom=true,shape=plain,top=true]";
        const WAND: &str = "create:wand_of_symmetry";
        const PLAYER: u128 = 7;
        isolated_assembly(
            "glue::fluids::place::tests::a_layer_of_tanks_goes_around_a_creative_tank",
            || {
                let (mut s, world) = TestServer::with_create(&[(CREATIVE, 0)], &[FLUID_TANK, WAND]);
                crate::glue::world::with_test_world(world, || {
                    s.join(PLAYER);
                    let below = [[0, 64, 0], [1, 64, 0], [0, 64, 1], [1, 64, 1]];
                    with_world(|w| below.map(|p| w.dims[0].tanks.place(p)));
                    for p in below {
                        s.place(p, FLUID_TANK);
                    }
                    assert_eq!(
                        with_world(|w| w.tank(0, [1, 64, 1]))
                            .flatten()
                            .unwrap()
                            .1
                            .width,
                        2
                    );
                    let [first, other, free, last] = below.map(|p| [p[0], 65, p[2]]);
                    s.place(first, FLUID_TANK);
                    s.place(other, CREATIVE);
                    let stack = s.stack(FLUID_TANK, 5);
                    s.act(PLAYER, Some(&stack));
                    let state = s.state(FLUID_TANK);
                    let level = s.level().level;
                    let placer = crate::glue::player_of(&s, PLAYER);
                    let wand = s.stack(WAND, 1);
                    let [tank, creative] = [FLUID_TANK, CREATIVE].map(|n| Some(s.state(n)));
                    for (slot, filled) in [(8, false), (9, true)] {
                        placer.unwrap().set_inventory_slot(&mut s, 8, None).unwrap();
                        let stack_there = Some(wand.clone());
                        placer
                            .unwrap()
                            .set_inventory_slot(&mut s, slot, stack_there)
                            .unwrap();
                        crate::platform::dispatch_on_block_placed_by(
                            &mut s,
                            OnBlockPlacedByCall {
                                stack: &stack,
                                placer,
                                level,
                                pos: first,
                                state,
                                face: crate::platform::BlockFace::Up,
                                click: [0.5, 65.0, 0.5],
                            },
                        );
                        tick_layers(&mut s.level());
                        let stands = [first, other, free, last].map(|p| s.blocks.get(&p).copied());
                        let layer = tank.filter(|_| filled);
                        assert_eq!(stands, [tank, creative, layer, layer], "slot {slot}");
                    }
                    let left = [(FLUID_TANK.to_owned(), 3), (WAND.to_owned(), 1)];
                    assert_eq!(s.carried(PLAYER), left);
                });
            },
        );
    }
}
