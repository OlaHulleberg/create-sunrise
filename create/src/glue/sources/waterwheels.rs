//! Water wheels' material and drawing (`WaterWheelBlockEntity.material`, `WaterWheelRenderer`):
//! a wheel is made of spruce until a player uses planks on it (or on a large wheel's frame), and
//! is drawn turning in that wood. Its flow and speed are `kinetics`'.
//!
//! The material is kept in the wheel's block entity data as Create keeps it (`Material`, a block
//! state's `Name`), which is saved with the block entity and sent to its clients; each wood's
//! wheel models are partials (`part_water_wheel_<wood>`, `part_large_water_wheel_<wood>` and
//! `_extension_<wood>`: Create's models with the wood's planks and log textures).

use super::super::kinetics::{self, axis_vector};
use super::super::server::ServerLevel;
use super::super::states;
use super::super::world::with_world;
use crate::glue::names::Named as _;
use crate::platform::{
    BlockClick, BlockEntityPart, BlockPart, BlockState, CanSurviveEvent, ClientHost, Compound,
    FluidPassageEvent, HostBlockStates, HostSide, InteractionResult, LevelHost, Registrar, Tag,
    UseItemOnEvent,
};
use create_engine::Block;
use create_engine::client::{Draw, Model};
use create_engine::kinetics::{Axis, Dir};
use create_engine::parts::StateInfo;
use create_engine::pos::saturating_add as add;
use create_engine::waterwheel::{DEFAULT_WOOD, frame_holds, wood_of_planks};

/// The key of a wheel's material in its block entity data (`WaterWheelBlockEntity.write`).
pub const MATERIAL: &str = "Material";

use crate::glue::server::BLOCK_PARTICLE;

/// The wheels' parts: their clicks and their drawing on the kinetic block entity type.
pub(super) fn register(r: &mut dyn Registrar) {
    for block in [
        Block::WaterWheel,
        Block::LargeWaterWheel,
        Block::WaterWheelStructure,
    ] {
        states::block_part(r, block, Wheel);
    }
    states::block_part(r, Block::WaterWheel, Spaced);
    let _ = BLOCK_PARTICLE.set(r.particle_key("minecraft:block"));
    kinetics::on_kind(r, |r, kind| {
        if let Err(e) = r.block_entity_part(kind, Drawn) {
            crate::create_log!("[create] the water wheels' block entity part was refused: {e:?}");
        }
    });
}

/// Whether part `part` of `block` is a wheel this module draws.
pub(super) fn draws_itself(block: Block, part: &Draw) -> bool {
    matches!(
        (block, part.model),
        (Block::WaterWheel, Model::WaterWheel(_)) | (Block::LargeWaterWheel, Model::Own)
    )
}

/// The wood a wheel's block entity data names (spruce when it names none, or one no wheel
/// takes).
pub fn wood_of(data: &Compound) -> &'static str {
    let Some(Tag::Compound(m)) = data.get(&MATERIAL.into()) else {
        return DEFAULT_WOOD;
    };
    match m.get(&"Name".into()) {
        Some(Tag::String(name)) => name
            .to_string()
            .ok()
            .and_then(|n| wood_of_planks(&n))
            .unwrap_or(DEFAULT_WOOD),
        _ => DEFAULT_WOOD,
    }
}

/// What a print keeps of a wheel's `Material` (`WaterWheelBlockEntity.writeSafe`).
pub(crate) fn printed_material(saved: &Compound) -> Option<Compound> {
    let Some(Tag::String(name)) = saved.get(&"Name".into()) else {
        return None;
    };
    wood_of_planks(&name.to_string_lossy())?;
    Some([("Name".into(), Tag::String(name.clone()))].into())
}

/// `WaterWheelBlock.canSurvive` as one is placed: a water wheel beside it must turn on the same
/// axis, and be beside it along that axis.
struct Spaced;

#[crate::platform::sunrise_part]
impl BlockPart for Spaced {
    fn can_survive(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut CanSurviveEvent,
    ) -> Option<bool> {
        let (level, _) = states::level_view(level);
        let facing_of = |state: BlockState| match states::level_info(level, state)? {
            (Block::WaterWheel, info) => info.facing,
            _ => None,
        };
        let axis = facing_of(event.state)?.axis();
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        for d in Dir::ALL {
            let at = add(pos, d.offset());
            let Some(other) = level.block_state(at).and_then(facing_of) else {
                continue;
            };
            if other.axis() != axis || axis != d.axis() {
                return Some(false);
            }
        }
        None
    }
}

/// `WaterWheelBlock`, `LargeWaterWheelBlock` and `WaterWheelStructuralBlock.useItemOn`: planks
/// of another wood become the wheel's material (`applyMaterialIfValid`).
struct Wheel;

#[crate::platform::sunrise_part]
impl BlockPart for Wheel {
    fn use_item_on(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let host = match host {
            HostSide::Server(host) => host,
            HostSide::Client(host) => return predict(host, event.click),
        };
        let click = event.click;
        let dimension = click.dimension.key().id().to_owned();
        let item = click.stack.map(|s| s.item().name(&*host));
        let mut lv = ServerLevel::new(host, &dimension)?;
        let dim = lv.dim;
        let state = lv.block(click.pos);
        let block = with_world(|w| w.table.get(state).map(|(b, _)| b)).flatten()?;
        let master = match block {
            Block::WaterWheel | Block::LargeWaterWheel => click.pos,
            // `stillValid` and `getMaster`; a frame without its wheel fails the click.
            _ => match with_world(|w| w.wheel_master(dim, click.pos, state)).flatten() {
                Some(m) => m,
                None => return Some(InteractionResult::Fail),
            },
        };
        let entity = lv.host.block_entity(lv.level, master)?;
        let wood = new_wood(item.as_deref(), entity.data(&*lv.host).as_ref())?;
        let name = format!("minecraft:{wood}_planks");
        let material = Compound::from([("Name".into(), Tag::String(name.as_str().into()))]);
        let data = Compound::from([(MATERIAL.into(), Tag::Compound(material))]);
        let _ = entity.merge_data(&mut *lv.host, data);
        // `level.levelEvent(PARTICLES_DESTROY_BLOCK, pos, Block.getId(material))`.
        break_effect(&mut lv, master, &name);
        Some(InteractionResult::Success)
    }
}

/// The client's answer to the same click: `applyMaterialIfValid` answers `SUCCESS` before it
/// changes anything on a client, and a frame cell that holds no wheel fails
/// (`WaterWheelStructuralBlock.useItemOn`).
fn predict(host: &mut dyn ClientHost, click: &BlockClick<'_>) -> Option<InteractionResult> {
    let level = host.level(host.dimension())?;
    let at = |p: [i32; 3]| crate::glue::cracks::block_at(&*host, level, p);
    let (block, info) = at(click.pos)?;
    let master = match block {
        Block::WaterWheel | Block::LargeWaterWheel => click.pos,
        Block::WaterWheelStructure => {
            let facing = info.facing?;
            if !frame_holds(click.pos, facing, false, &at) {
                return Some(InteractionResult::Fail);
            }
            let Some((master, _, _)) = create_engine::waterwheel::master(click.pos, facing, &at)
            else {
                return Some(InteractionResult::Fail);
            };
            master
        }
        _ => return None,
    };
    let item = click.stack.map(|s| s.item().name(&*host));
    let data = host.block_entity(level, master)?.data(&*host);
    Some(if new_wood(item.as_deref(), data.as_ref()).is_some() {
        InteractionResult::Success
    } else {
        InteractionResult::TryWithEmptyHand
    })
}

/// `WaterWheelBlockEntity.applyMaterialIfValid`: the wood the planks `item` would make a wheel
/// of, given the block entity `data` of the wheel; None when it passes (not planks a wheel takes,
/// or its own wood).
fn new_wood(item: Option<&str>, data: Option<&Compound>) -> Option<&'static str> {
    let wood = wood_of_planks(item?)?;
    (wood != data.map_or(DEFAULT_WOOD, wood_of)).then_some(wood)
}

/// The planks' destroy-block level event at the wheel.
fn break_effect(lv: &mut ServerLevel<'_>, pos: [i32; 3], planks: &str) {
    if let Some(state) = lv
        .host
        .block_key(planks)
        .and_then(|k| BlockState::of(&lv.host.block_states(), k, &[]).ok())
    {
        lv.destroy_effect(pos, state);
    }
}

/// The partial of a wheel in `wood`: the small wheel, or the large one (its extension when it
/// reaches the next wheel along its axis).
fn partial(block: Block, extension: bool, wood: &str) -> Option<crate::platform::BlockKey> {
    let wheel = match (block, extension) {
        (Block::WaterWheel, _) => "water_wheel",
        (_, false) => "large_water_wheel",
        (_, true) => "large_water_wheel_extension",
    };
    states::partial(&format!("part_{wheel}_{wood}"))
}

/// The facing a large wheel's partial is drawn in: its blockstate's turn for each axis.
fn large_facing(axis: Axis) -> Dir {
    match axis {
        Axis::X => Dir::East,
        Axis::Y => Dir::Up,
        Axis::Z => Dir::South,
    }
}

/// The wheel part `d` of `block` in its wood; none for another part.
pub(in crate::glue) fn part(
    block: Block,
    d: &create_engine::client::Draw,
    extension: bool,
    wood: &str,
) -> Option<BlockState> {
    let facing = match d.model {
        Model::WaterWheel(f) => f,
        Model::Own => large_facing(d.axis),
        _ => return None,
    };
    let key = partial(block, extension, wood)?;
    states::resolve(key, &[("facing", kinetics::dir_name(facing))])
}

/// `WaterWheelRenderer`: the wheel in its material, turning on its axis.
pub(super) struct Drawn;

#[crate::platform::sunrise_part]
impl BlockPart for Drawn {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for Drawn {
    fn block_entity_submit(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        if let Some(mut event) = crate::glue::Submit::of(event) {
            self.submit(host, &mut event);
        }
    }
}

impl Drawn {
    pub(crate) fn submit(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::glue::Submit<'_>,
    ) {
        let Some((block, info)) = super::super::client_state(host, event.state) else {
            return;
        };
        if !matches!(block, Block::WaterWheel | Block::LargeWaterWheel) {
            return;
        }
        let speeds = kinetics::speeds_of(event.entity.nbt());
        let wood = wood_of(event.entity.nbt());
        let text = host.block_state_string(event.state).unwrap_or_default();
        let (_, own) = states::split(&text);
        let extension = own.contains(&("extension", "true"));
        // `WaterWheelVisual.collectCrumblingInstances`.
        event.draw.crumbling(true);
        for d in create_engine::client::draws(block, &info, event.at(), speeds) {
            let Some(part) = part(block, &d, extension, wood) else {
                continue;
            };
            let draw = &mut *event.draw;
            draw.spin(axis_vector(d.axis), [0.5; 3], d.rpm * 0.3, d.phase);
            draw.block(part);
            draw.still();
        }
        event.draw.keep();
    }
}

/// `WaterWheelBlockEntity.determineAndApplyFlowScore`: the flow at the cells a wheel turns on
/// `axis` reads (`getOffsetsToCheck`) sets its flow score, and it earns the water (or lava)
/// wheel advancement when the flow turns it.
pub fn determine_flow(lv: &mut ServerLevel<'_>, pos: [i32; 3], axis: Axis, large: bool) {
    let offsets = if large {
        create_engine::waterwheel::large_offsets(axis)
    } else {
        create_engine::waterwheel::small_offsets(axis).to_vec()
    };
    let samples: Vec<([i32; 3], [f64; 3])> = offsets
        .into_iter()
        .map(|o| (o, flow_at(lv, add(pos, o))))
        .collect();
    let score = create_engine::waterwheel::flow_score(axis, &samples);
    super::super::advancements::water_wheel(lv, pos, samples.iter().map(|s| s.0), score != 0);
    let dim = lv.dim;
    with_world(|w| w.set_wheel_flow(dim, pos, score));
}

/// The flow at `at` a wheel reads (`getFlowVectorAtPosition`): the fluid's, or a bubble
/// column's straight up or down (`DRAG_DOWN`).
pub fn flow_at(lv: &ServerLevel<'_>, at: [i32; 3]) -> [f64; 3] {
    if let Some(state) = lv.block_state(at)
        && lv.host.block_key("minecraft:bubble_column") == Some(state.block())
    {
        let down = state
            .property(&lv.host.block_states(), "drag")
            .ok()
            .flatten()
            == Some("true");
        return [0.0, if down { -1.0 } else { 1.0 }, 0.0];
    }
    lv.level
        .fluid_flow(&*lv.host, at)
        .map_or([0.0; 3], |v| [v.x, v.y, v.z])
}

/// `WaterWheelFluidSpreadMixin.canPassThroughOnWaterWheel`: a fluid does not flow sideways along
/// the axis of the water wheel (or the large wheel its frame holds) in the cell below it.
pub fn fluid_passage(level: &dyn LevelHost, event: &mut FluidPassageEvent<'_>) {
    if !event.passes {
        return;
    }
    let direction = Dir::ALL[event.direction as usize];
    let below = [event.from.x, event.from.y - 1, event.from.z];
    if wheel_blocks(direction, below, &|p| states::level_info_at(level, p)) {
        event.passes = false;
    }
}

/// Whether the wheel below a fluid cell closes its step `direction`: a horizontal step along the
/// rotation axis of the water wheel at `below`, or of the large wheel its frame cell holds
/// (`stillValid`, then `getMaster`). `info_at` reads the Create block at a position.
fn wheel_blocks(
    direction: Dir,
    below: [i32; 3],
    info_at: &impl Fn([i32; 3]) -> Option<(Block, StateInfo)>,
) -> bool {
    if direction.axis() == Axis::Y {
        return false;
    }
    let axis = match info_at(below) {
        Some((Block::WaterWheel, info)) => info.facing.map(Dir::axis),
        Some((Block::WaterWheelStructure, info)) => info
            .facing
            .filter(|&f| frame_holds(below, f, false, info_at))
            .and_then(|f| master_axis(below, f, info_at)),
        _ => None,
    };
    axis == Some(direction.axis())
}

/// `WaterWheelStructuralBlock.getMaster`'s wheel: the rotation axis of the large wheel the frame
/// cell at `pos` facing `facing` leads to, through any frame cells on the way.
fn master_axis(
    pos: [i32; 3],
    facing: Dir,
    info_at: &impl Fn([i32; 3]) -> Option<(Block, StateInfo)>,
) -> Option<Axis> {
    match create_engine::waterwheel::master(pos, facing, info_at)? {
        (_, Block::LargeWaterWheel, info) => info.axis,
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn wheel(facing: Dir) -> (Block, StateInfo) {
        (
            Block::WaterWheel,
            StateInfo {
                facing: Some(facing),
                ..StateInfo::default()
            },
        )
    }

    fn large(axis: Axis) -> (Block, StateInfo) {
        (
            Block::LargeWaterWheel,
            StateInfo {
                axis: Some(axis),
                ..StateInfo::default()
            },
        )
    }

    fn frame(facing: Dir) -> (Block, StateInfo) {
        (
            Block::WaterWheelStructure,
            StateInfo {
                facing: Some(facing),
                ..StateInfo::default()
            },
        )
    }

    /// Whether `direction` is closed above the cell `[0, 1, 0]`, with `cells` the world.
    fn closed(direction: Dir, cells: &[([i32; 3], (Block, StateInfo))]) -> bool {
        let world: HashMap<_, _> = cells.iter().copied().collect();
        wheel_blocks(direction, [0, 0, 0], &|p| world.get(&p).copied())
    }

    #[test]
    fn vertical_steps_always_pass() {
        let cells = [([0, 0, 0], wheel(Dir::East))];
        assert!(!closed(Dir::Up, &cells));
        assert!(!closed(Dir::Down, &cells));
        let cells = [([0, 0, 0], frame(Dir::East)), ([1, 0, 0], large(Axis::Z))];
        assert!(!closed(Dir::Up, &cells));
        assert!(!closed(Dir::Down, &cells));
    }

    #[test]
    fn a_water_wheel_closes_its_axis() {
        let cells = [([0, 0, 0], wheel(Dir::East))];
        assert!(closed(Dir::East, &cells));
        assert!(closed(Dir::West, &cells));
        assert!(!closed(Dir::North, &cells));
        assert!(!closed(Dir::South, &cells));
    }

    #[test]
    fn a_frame_beside_a_large_wheel_closes_the_wheels_axis() {
        // The wheel turns on Z, so its frame cell beside it faces along X.
        let cells = [([0, 0, 0], frame(Dir::East)), ([1, 0, 0], large(Axis::Z))];
        assert!(closed(Dir::North, &cells));
        assert!(closed(Dir::South, &cells));
        assert!(!closed(Dir::East, &cells));
        assert!(!closed(Dir::West, &cells));
    }

    #[test]
    fn a_corner_frame_closes_through_the_frame_beside_it() {
        let cells = [
            ([0, 0, 0], frame(Dir::East)),
            ([1, 0, 0], frame(Dir::Up)),
            ([1, 1, 0], large(Axis::Z)),
        ];
        assert!(closed(Dir::North, &cells));
        assert!(closed(Dir::South, &cells));
        assert!(!closed(Dir::East, &cells));
        assert!(!closed(Dir::West, &cells));
    }

    #[test]
    fn a_frame_that_holds_no_wheel_closes_nothing() {
        let air = [([0, 0, 0], frame(Dir::East))];
        let wrong_axis = [([0, 0, 0], frame(Dir::East)), ([1, 0, 0], large(Axis::X))];
        let too_far = [
            ([0, 0, 0], frame(Dir::East)),
            ([1, 0, 0], frame(Dir::East)),
            ([2, 0, 0], frame(Dir::East)),
            ([3, 0, 0], large(Axis::Z)),
        ];
        for cells in [&air[..], &wrong_axis[..], &too_far[..]] {
            for d in [Dir::North, Dir::South, Dir::East, Dir::West] {
                assert!(!closed(d, cells), "{d:?} in {cells:?}");
            }
        }
    }

    #[test]
    fn other_blocks_below_close_nothing() {
        let cells = [([0, 0, 0], large(Axis::Z))];
        for d in Dir::ALL {
            assert!(!closed(d, &cells));
            assert!(!closed(d, &[]));
        }
    }

    #[test]
    fn only_planks_of_another_wood_change_a_wheel() {
        let oak = Compound::from([(
            MATERIAL.into(),
            Tag::Compound(Compound::from([(
                "Name".into(),
                Tag::String("minecraft:oak_planks".into()),
            )])),
        )]);
        // A new wheel is spruce, so spruce planks change nothing and oak ones do.
        assert_eq!(new_wood(Some("minecraft:oak_planks"), None), Some("oak"));
        assert_eq!(new_wood(Some("minecraft:spruce_planks"), None), None);
        assert_eq!(new_wood(Some("minecraft:oak_planks"), Some(&oak)), None);
        assert_eq!(
            new_wood(Some("minecraft:spruce_planks"), Some(&oak)),
            Some("spruce")
        );
        // Not planks a wheel takes, or no item.
        assert_eq!(new_wood(Some("minecraft:oak_log"), None), None);
        assert_eq!(new_wood(None, None), None);
    }
}
