//! `getStateForPlacement` of Create's directional blocks: a block placed from an item turns to
//! the facing Create gives it, from the shafts around it, the player's view and sneaking
//! (`create_engine::place`): item vaults, nixie tubes, gauges, and the blocks with a facing or
//! an axis. Blocks whose placement reads or writes another subsystem's state (display links and
//! boards, steam engines, controller rails, redstone contacts, smart observers and threshold
//! switches, fluid valves, pipes, pumps, hose pulleys and whistles) are placed by those subsystems.

use super::super::states;
use super::super::world::{level_index, with_world};
use crate::glue::names::Named as _;
use crate::glue::own_speed;
use crate::platform::{BlockPart, BlockState, LevelHost, Registrar, StateForPlacementEvent};
use create_engine::Block;
use create_engine::kinetics::{Axis, Dir};
use create_engine::parts::StateInfo;
use create_engine::place::Neighbours;

/// The blocks other subsystems place.
fn placed_elsewhere(block: Block) -> bool {
    matches!(
        block,
        Block::DisplayLink
            | Block::DisplayBoard
            | Block::SteamEngine
            | Block::ControllerRail
            | Block::RedstoneContact
            | Block::ContentObserver
            | Block::StockpileSwitch
            | Block::FluidValve
            | Block::SmartFluidPipe
            | Block::HosePulley
            | Block::SteamWhistle
            | Block::FluidPipe
            | Block::MechanicalPump
    )
}

/// Attaches the placement part to every Create block it places.
pub fn register(r: &mut dyn Registrar) {
    for &block in Block::ALL.iter() {
        if !placed_elsewhere(block) {
            states::block_part(r, block, Placement);
        }
    }
    let vault = r.item_key("create:item_vault");
    r.item_part(vault, VaultItem);
    for packager in ["create:packager", "create:repackager"] {
        let item = r.item_key(packager);
        r.item_part(item, PackagerItem);
    }
}

fn axis_name(a: Axis) -> &'static str {
    match a {
        Axis::X => "x",
        Axis::Y => "y",
        Axis::Z => "z",
    }
}

fn dir_of(d: crate::platform::Direction) -> Dir {
    Dir::ALL[d as usize]
}

/// `ProperWaterloggedBlock.withWater` at placement: a water source where the block goes
/// (`getFluidState(pos).getType() == Fluids.WATER`).
pub(crate) fn in_water(level: &dyn LevelHost, event: &StateForPlacementEvent<'_>) -> bool {
    level
        .block_state_id("minecraft:water")
        .and_then(|w| w.fluid_state(&level.block_states()))
        .is_some_and(|w| event.fluid.source && event.fluid.fluid == w.fluid)
}

fn can_place_tunnel(level: &dyn LevelHost, below: [i32; 3]) -> bool {
    let belt = level
        .block_state(below)
        .filter(|&state| states::aliased(state).is_none())
        .and_then(|state| states::level_info(level, state)?.1.belt);
    create_engine::tunnel::valid_position(belt)
}

/// The block at `pos` as one placed near it sees it. A pump that turns by itself is no cogwheel,
/// all a placement would take it for.
pub(in crate::glue) fn beside_placed(
    level: &dyn LevelHost,
    pos: [i32; 3],
) -> Option<(Block, StateInfo)> {
    let state = level.block_state(pos)?;
    let own = (level.state_block(state)).is_some_and(own_speed::is_registered_id);
    states::level_info(level, state).filter(|_| !own)
}

struct Placement;

#[crate::platform::sunrise_part]
impl BlockPart for Placement {
    fn state_for_placement(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut StateForPlacementEvent<'_>,
    ) -> Option<Option<BlockState>> {
        let (level, _) = states::level_view(level);
        let block = states::level_block(level, event.state)?;
        let info_at = |p| beside_placed(level, p);
        let neighbours = Neighbours(&info_at);
        let c = event.context;
        let pos = [c.pos.x, c.pos.y, c.pos.z];
        let clicked_face = dir_of(c.face);
        let (yaw, pitch, sneaking) = states::placement_view(c.source);
        let ctx = create_engine::place::Context {
            yaw,
            pitch,
            sneaking,
            clicked_face,
            operator: false,
        };
        let set = |s: BlockState, k: &str, v: &str| level.state_with_property(s, k, v).unwrap_or(s);
        // `SimpleWaterloggedBlock`: placed into water, it holds it (the template's own answer,
        // which this one replaces).
        let water = in_water(level, event);
        let default = if water {
            set(event.state, "waterlogged", "true")
        } else {
            event.state
        };
        let beside = |side: Dir| {
            let o = side.offset();
            [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]]
        };
        // `BeltTunnelItem.canPlace`.
        if matches!(block, Block::AndesiteTunnel | Block::BrassTunnel)
            && !can_place_tunnel(level, beside(Dir::Down))
        {
            return Some(None);
        }
        if block == Block::ItemVault {
            // ItemVaultBlock.getStateForPlacement: the axis of the vault it was placed against
            // unless sneaking, else the player's horizontal facing's.
            let on = beside(clicked_face.opposite());
            let preferred = info_at(on)
                .filter(|(b, _)| *b == Block::ItemVault)
                .and_then(|(_, i)| i.axis);
            let axis = match preferred {
                Some(a) if !sneaking => a,
                _ => create_engine::place::horizontal_direction(yaw).axis(),
            };
            return Some(Some(set(default, "axis", axis_name(axis))));
        }
        if create_engine::dye::is_nixie_tube(block) {
            // NixieTubeBlock.getStateForPlacement: its face from the clicked face (in a
            // block it replaces, from the look), its facing from the player.
            let (face, facing) = create_engine::place::nixie(ctx, c.replace_clicked);
            let s = set(default, "double_face", face.name());
            return Some(Some(set(
                s,
                "facing",
                super::super::kinetics::dir_name(facing),
            )));
        }
        if create_engine::world::gauge_kind(block).is_some() {
            // GaugeBlock.getStateForPlacement: the block it was placed on (behind the clicked
            // face) carries its shaft on through it.
            let on = beside(clicked_face.opposite());
            let look = create_engine::place::ordered_by_nearest(yaw, pitch)[0];
            let horizontal = create_engine::place::horizontal_direction(yaw);
            let (facing, along) = create_engine::gauge::placement(
                clicked_face,
                look,
                horizontal,
                neighbours.has_shaft_towards(on, clicked_face),
                |side| neighbours.has_shaft_towards(beside(side), side.opposite()),
            );
            let s = set(default, "facing", super::super::kinetics::dir_name(facing));
            return Some(Some(set(
                s,
                "axis_along_first",
                if along { "true" } else { "false" },
            )));
        }
        // Create's logistics blocks take no facing from their templates' placement.
        let flag = |b: bool| if b { "true" } else { "false" };
        match block {
            // FunnelBlock.getStateForPlacement: extracting unless sneaking; facing away from the
            // nearest way the player looks (`getNearestLookingDirections`: into the clicked
            // block first) whose block behind is no funnel.
            Block::AndesiteFunnel | Block::BrassFunnel => {
                let funnel = |p| {
                    level
                        .block_state(p)
                        .and_then(|state| states::level_block(level, state))
                        .is_some_and(create_engine::funnel::is_funnel)
                };
                let facing =
                    create_engine::place::nearest_looking_directions(ctx, c.replace_clicked)
                        .into_iter()
                        .map(Dir::opposite)
                        .find(|f| !funnel(beside(f.opposite())))
                        .unwrap_or(Dir::Up);
                let s = set(default, "facing", super::super::kinetics::dir_name(facing));
                let s = set(s, "extracting", flag(!sneaking));
                return Some(Some(s));
            }
            // ChuteBlock.getStateForPlacement: down, or, placed against a block's side while not
            // sneaking, facing that side (diagonal) when a chute is there for it to lead into
            // (`updateChuteState`).
            Block::Chute => {
                let facing_at = |p: [i32; 3]| {
                    let (b, i) = info_at(p)?;
                    match b {
                        Block::Chute => Some(i.facing.unwrap_or(Dir::Down)),
                        Block::SmartChute => Some(Dir::Down),
                        _ => None,
                    }
                };
                let facing = if clicked_face.axis() != Axis::Y && !sneaking {
                    clicked_face
                } else {
                    Dir::Down
                };
                let above = [pos[0], pos[1] + 1, pos[2]];
                let funnel_down = info_at(above).is_some_and(|(b, i)| {
                    matches!(b, Block::AndesiteFunnel | Block::BrassFunnel)
                        && i.facing == Some(Dir::Down)
                });
                let (f, shape) = create_engine::chute::update_state(
                    pos,
                    facing,
                    create_engine::chute::Shape::Normal,
                    facing_at,
                    funnel_down,
                );
                let s = set(default, "facing", super::super::kinetics::dir_name(f));
                return Some(Some(set(s, "shape", shape.name())));
            }
            // SignalBlock.getStateForPlacement: powered by `hasNeighborSignal`, nothing else.
            Block::TrackSignal => {
                let powered = level.has_neighbor_signal(pos)?;
                return Some(Some(set(default, "powered", flag(powered))));
            }
            // HorizontalKineticBlock.getStateForPlacement: facing the player.
            Block::WeightedEjector => {
                let f = create_engine::place::horizontal_direction(yaw).opposite();
                return Some(Some(set(
                    default,
                    "facing",
                    super::super::kinetics::dir_name(f),
                )));
            }
            // ArmBlock.getStateForPlacement: hanging when placed against a block's underside.
            Block::MechanicalArm => {
                return Some(Some(set(
                    default,
                    "ceiling",
                    flag(clicked_face == Dir::Down),
                )));
            }
            Block::Packager | Block::Repackager => {
                let f = packager_facing(level, ctx, c);
                let powered = level.has_neighbor_signal(pos).unwrap_or_default();
                let s = set(default, "facing", super::super::kinetics::dir_name(f));
                return Some(Some(set(s, "powered", flag(powered))));
            }
            _ => {}
        }
        // `GearshiftBlock.getStateForPlacement` (inherited by ClutchBlock), and the same read in
        // `ChainGearshiftBlock`, `StickerBlock` and `RedstoneRequesterBlock`: choose power here,
        // not when an arbitrary state is inserted into the world.
        let default = if matches!(
            block,
            Block::Clutch
                | Block::Gearshift
                | Block::AdjustableChainGearshift
                | Block::Sticker
                | Block::RedstoneRequester
        ) && let Some(powered) = level.has_neighbor_signal(pos)
        {
            set(default, "powered", flag(powered))
        } else {
            default
        };
        let placement = placed_state(block, default, water, pos, ctx, &set, &neighbours);
        if let (Block::GantryShaft, Some(Some(state))) = (block, placement)
            && let Some(facing) = states::level_info(level, state).and_then(|(_, i)| i.facing)
        {
            let signal = level.has_neighbor_signal(pos).unwrap_or_default();
            let powered = create_engine::gantry::shaft_powered(facing, signal, |d| {
                let (b, i) = info_at(beside(d))?;
                (b == Block::GantryShaft).then_some((i.facing?, i.powered))
            });
            return Some(Some(set(state, "powered", flag(powered))));
        }
        if matches!(
            block,
            Block::EncasedChainDrive | Block::AdjustableChainGearshift
        ) && let Some(Some(state)) = placement
        {
            return Some(Some(crate::glue::chain_drives::placed(level, pos, state)));
        }
        // `ShaftBlock.pickCorrectShaftType`; another mod's shaft acting as Create's is placed
        // as itself.
        if let (Block::Shaft, Some(Some(shaft))) = (block, placement)
            && let Some((_, info)) = states::level_info(level, shaft)
            && let Some(axis) = info.axis
            && crate::glue::transmission::goes_powered(shaft, pos, axis, |p| {
                let (block, info) = info_at(p)?;
                (block == Block::SteamEngine).then_some(())?;
                Some(create_engine::steam::connected_direction(
                    info.face?,
                    info.facing?,
                ))
            })
            && let Some(powered) = level.block_state_default(states::key(Block::PoweredShaft))
        {
            let powered = set(powered, "axis", axis_name(axis));
            return Some(Some(set(powered, "waterlogged", flag(info.waterlogged))));
        }
        placement
    }
}

/// The rest of `getStateForPlacement` for Create's kinetic blocks (their facing, axis and the
/// properties that follow them) placed at `pos` in `ctx`, from `default` (in water when `water`):
/// None leaves the template's state, `Some(None)` refuses the spot. Also what
/// `processing::operator` places an assembly operator with, two above what it works on.
pub(crate) fn placed_state(
    block: Block,
    default: BlockState,
    water: bool,
    pos: [i32; 3],
    ctx: create_engine::place::Context,
    set: &dyn Fn(BlockState, &str, &str) -> BlockState,
    neighbours: &Neighbours<'_>,
) -> Option<Option<BlockState>> {
    let clicked_face = ctx.clicked_face;
    let flag = |b: bool| if b { "true" } else { "false" };
    let beside = |side: Dir| {
        let o = side.offset();
        [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]]
    };
    let mut state = default;
    let mut changed = water;
    let shaft = |side: Dir| neighbours.has_shaft_towards(beside(side), side.opposite());
    let facing = create_engine::place::facing(block, ctx, shaft);
    // Set even when it is the default state's: a template's own placement (the basin's
    // barrel) would otherwise turn it.
    let facing = facing.map(|f| create_engine::place::facing_among(block, f, ctx, pos, neighbours));
    if let Some(f) = facing {
        state = set(state, "facing", super::super::kinetics::dir_name(f));
        changed = true;
    }
    if let Some(f) = facing
        && matches!(
            block,
            Block::Deployer
                | Block::MechanicalSaw
                | Block::MechanicalPiston
                | Block::StickyMechanicalPiston
                | Block::GantryCarriage
        )
    {
        let mut along = create_engine::place::along_first(f, ctx, shaft);
        if block == Block::GantryCarriage {
            let gantry = neighbours
                .at(beside(f.opposite()))
                .filter(|(b, _)| *b == Block::GantryShaft)
                .and_then(|(_, i)| i.facing);
            along = create_engine::gantry::carriage_along_first(f, along, gantry);
        }
        state = set(state, "axis_along_first", flag(along));
        if block == Block::MechanicalSaw {
            state = set(
                state,
                "flipped",
                flag(create_engine::place::saw_flipped(f, ctx)),
            );
        }
        changed = true;
    }
    if block == Block::MechanicalCrafter {
        // Placed against another crafter, it takes that one's facing.
        let against = neighbours
            .at(beside(clicked_face.opposite()))
            .filter(|(b, _)| *b == Block::MechanicalCrafter)
            .and_then(|(_, i)| i.facing);
        let (f, pointing) = create_engine::place::crafter(ctx, against);
        state = set(state, "facing", super::super::kinetics::dir_name(f));
        state = set(state, "pointing", pointing);
        changed = true;
    }
    // Create's axis blocks: shafts, cogs, casings, gearboxes, chain drives, the speed
    // controller, the sequenced gearshift, chassis and the palettes' pillars.
    let near = create_engine::place::Nearby {
        alike_clicked: neighbours
            .at(beside(clicked_face.opposite()))
            .filter(|(b, _)| create_engine::place::alike(block, *b))
            .and_then(|(_, i)| i.axis),
        large_cog_above: neighbours
            .cog_at(beside(Dir::Up))
            .filter(|(large, _)| *large)
            .map(|(_, a)| a),
        small_cog_clicked: neighbours
            .cog_at(beside(clicked_face.opposite()))
            .filter(|(large, _)| !large)
            .map(|(_, a)| a),
        controller_below: neighbours
            .at(beside(Dir::Down))
            .filter(|(b, _)| *b == Block::RotationSpeedController)
            .and_then(|(_, i)| i.axis),
    };
    let axis = create_engine::place::axis(block, ctx, shaft, near);
    // CogWheelBlock.canSurvive (`isValidCogwheelPosition`): no large cog beside it in its
    // plane, nor a small one beside a large one.
    if let (Block::Cogwheel | Block::LargeCogwheel, Some((a, _))) = (block, axis) {
        let large = block == Block::LargeCogwheel;
        if !neighbours.valid_cog_position(pos, large, a) {
            return Some(None);
        }
    }
    // Set even when it is the default state's: a template's own placement (a pillar's, from
    // the clicked face) would otherwise turn an upright gearbox or shaft.
    if let Some((a, vertical)) = axis {
        state = set(state, "axis", axis_name(a));
        if block == Block::SequencedGearshift {
            state = set(state, "vertical", if vertical { "true" } else { "false" });
        }
        changed = true;
    }
    changed.then_some(Some(state))
}

/// The facing a packager or repackager takes placed in `context` (`engine::place::packager`),
/// from the inventories around it that aren't packagers'.
fn packager_facing(
    level: &dyn LevelHost,
    ctx: create_engine::place::Context,
    context: &crate::platform::world::snapshots::PlacementContext,
) -> Dir {
    let pos = [context.pos.x, context.pos.y, context.pos.z];
    create_engine::place::packager(ctx, context.replace_clicked, |d| {
        let o = d.offset();
        let at = [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]];
        let block = states::level_info_at(level, at).map(|(b, _)| b);
        !matches!(block, Some(Block::Packager | Block::Repackager))
            && level.block_entity(at).is_some()
            && level.has_item_capability(at, None) == Some(true)
    })
}

/// `PackagerBlock.getStateForPlacement`'s refusal: a player may not place one with its back to a
/// portable storage interface; a deployer may.
struct PackagerItem;

thread_local! {
    /// The players refused a packager since the last level tick.
    static REFUSED: std::cell::RefCell<Vec<crate::platform::PlayerRef>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[crate::platform::sunrise_part]
impl crate::platform::ItemPart for PackagerItem {
    fn placement_context(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut crate::platform::PlacementContextEvent<'_>,
    ) -> Option<Option<crate::platform::world::snapshots::PlacementContext>> {
        let player = event.placer?.player();
        if player.uuid() == create_engine::deployer::FAKE_UUID {
            return None;
        }
        let (level, server) = states::level_view(level);
        let c = event.context;
        let (yaw, pitch, sneaking) = states::placement_view(c.source);
        let ctx = create_engine::place::Context {
            yaw,
            pitch,
            sneaking,
            clicked_face: dir_of(c.face),
            operator: false,
        };
        let o = packager_facing(level, ctx, c).opposite().offset();
        let behind = [c.pos.x + o[0], c.pos.y + o[1], c.pos.z + o[2]];
        let (block, _) = states::level_info_at(level, behind)?;
        if block != Block::PortableStorageInterface {
            return None;
        }
        if server {
            REFUSED.with_borrow_mut(|r| r.push(player));
        }
        Some(None)
    }
}

/// Tells the players refused a packager why.
pub fn tick_refused(lv: &mut super::super::server::ServerLevel<'_>) {
    for player in REFUSED.with_borrow_mut(std::mem::take) {
        let line = crate::platform::Text::translate("create.packager.no_portable_storage", vec![]);
        let _ = player.action_bar(&mut *lv.host, line);
    }
}

/// `ItemVaultItem.tryMultiPlace`: a vault placed by a player (not sneaking) on the end face of a
/// vault wider than one fills the rest of that cross-section with vaults, when it is free, the
/// player has the vaults (creative: always) and no wand of symmetry in the hotbar. Done in the
/// level's next tick, as the placement is not finished yet (its stack not used up).
pub struct VaultItem;

/// Vault layers to fill: level, the player, the hand holding the vaults, the axis, the
/// positions.
type Layer = (
    usize,
    crate::platform::PlayerRef,
    crate::platform::Hand,
    Axis,
    Vec<[i32; 3]>,
);

thread_local! {
    static LAYERS: std::cell::RefCell<Vec<Layer>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[crate::platform::sunrise_part]
impl crate::platform::ItemPart for VaultItem {
    fn on_block_placed_by(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        event: &mut crate::platform::OnBlockPlacedByEvent<'_>,
    ) {
        use super::super::items as player_items;
        let Some(player) = event.placer else {
            return;
        };
        if player_items::sneaking(&*host, player) {
            return;
        }
        let Some(dim) = event
            .level
            .dimension()
            .id(&*host)
            .map(str::to_owned)
            .and_then(|d| level_index(&d.to_string()))
        else {
            return;
        };
        let face = match event.face {
            crate::platform::BlockFace::Up => Dir::Up,
            crate::platform::BlockFace::Down => Dir::Down,
            crate::platform::BlockFace::North => Dir::North,
            crate::platform::BlockFace::South => Dir::South,
            crate::platform::BlockFace::West => Dir::West,
            crate::platform::BlockFace::East => Dir::East,
            _ => return,
        };
        let pos = event.pos;
        let o = face.opposite().offset();
        let on = [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]];
        let vault = with_world(|w| {
            let v = &w.dims[dim].vaults;
            let c = v.controller_of(on)?;
            let part = v.parts.get(&c)?;
            Some((c, part.axis, part.width, part.length))
        })
        .flatten();
        let Some((c, axis, width, length)) = vault else {
            return;
        };
        if width == 1
            || face.axis() != axis
            || player_items::symmetry::present_in_hotbar(&*host, player)
        {
            return;
        }
        // The layer past either end of the vault, where the block went.
        let along = Dir::from_axis(axis, true).offset();
        let start = if face == Dir::from_axis(axis, false) {
            [c[0] - along[0], c[1] - along[1], c[2] - along[2]]
        } else {
            [
                c[0] + along[0] * length,
                c[1] + along[1] * length,
                c[2] + along[2] * length,
            ]
        };
        if create_engine::kinetics::Axis::of(start, axis)
            != create_engine::kinetics::Axis::of(pos, axis)
        {
            return;
        }
        let level = event.level;
        let mut free = Vec::new();
        for x in 0..width {
            for z in 0..width {
                let p = create_engine::vault::offset(start, axis, 0, x, z);
                let Some(state) = level.block_state(&*host, p) else {
                    return;
                };
                let is_vault = states::id(state).is_some_and(|id| {
                    with_world(|w| w.table.get(id).map(|(b, _)| b))
                        .flatten()
                        .is_some_and(|b| b == Block::ItemVault)
                });
                if is_vault || p == pos {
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
        // The stack still holds the vault just placed (it is used up after this).
        let key = event.stack.item();
        let hand = [crate::platform::Hand::Main, crate::platform::Hand::Off]
            .into_iter()
            .find(|h| player_items::held(&*host, player, *h).is_some_and(|s| s.item() == key));
        let Some(hand) = hand else {
            return;
        };
        if !player_items::creative(&*host, player) && event.stack.count() < free.len() as u32 + 1 {
            return;
        }
        LAYERS.with_borrow_mut(|l| l.push((dim, player, hand, axis, free)));
    }
}

/// The vault layers asked for in this level: each free place takes a vault of the layer's
/// axis, the player's stack one each outside creative.
pub fn tick_vault_layers(lv: &mut super::super::server::ServerLevel<'_>) {
    let dim = lv.dim;
    let layers: Vec<Layer> = LAYERS.with_borrow_mut(|l| {
        if l.is_empty() {
            return Vec::new();
        }
        let (here, rest): (Vec<_>, Vec<_>) = l.drain(..).partition(|e| e.0 == dim);
        *l = rest;
        here
    });
    for (_, player, hand, axis, free) in layers {
        let Some(key) = lv.host.block_key("create:item_vault") else {
            continue;
        };
        let constraint = [crate::platform::StateConstraint::new(
            "axis",
            axis_name(axis),
        )];
        let Ok(state) = BlockState::of(
            &crate::platform::HostBlockStates::block_states(&*lv.host),
            key,
            &constraint,
        ) else {
            continue;
        };
        fill_layer(lv, (player, hand), "create:item_vault", state, free);
    }
}

/// `super.place` at each of `free` a block of `item` still goes to, one each from the player's
/// `hand` outside creative, with the sound of a silenced vault or tank (`SILENCED_METAL`).
pub(in crate::glue) fn fill_layer(
    lv: &mut super::super::server::ServerLevel<'_>,
    (player, hand): (crate::platform::PlayerRef, crate::platform::Hand),
    item: &str,
    state: BlockState,
    free: Vec<[i32; 3]>,
) {
    use super::super::items as player_items;
    let creative = player_items::creative(&*lv.host, player);
    let sound = if item == "create:item_vault" {
        "minecraft:block.netherite_block.place"
    } else {
        "minecraft:block.metal.place"
    };
    for p in free {
        let replaceable = lv
            .block_state(p)
            .and_then(|s| crate::platform::HostBlockStates::block_states(&*lv.host).replaceable(s))
            .unwrap_or(false);
        // `BlockItem.canPlace`: nobody stands there.
        if !replaceable || player_items::obstructed(lv, state, p) {
            continue;
        }
        let has = player_items::held(&*lv.host, player, hand)
            .is_some_and(|s| s.item().name(&*lv.host) == item);
        if !creative && !has {
            break;
        }
        if !lv.set_state(p, state, super::super::server::update_all()) {
            continue;
        }
        let _ = lv.level.play_sound(
            &mut *lv.host,
            sound,
            p.map(|v| f64::from(v) + 0.5),
            crate::platform::SoundSource::Blocks,
            (0.1 + 1.0) / 2.0,
            1.5 * 0.8,
            None,
        );
        if !player_items::use_one(lv.host, player, hand) {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use create_engine::place::{Context, Nearby};

    /// Issue #1571, `ItemVaultItem.tryMultiPlace`: the rest of a vault's cross-section is filled,
    /// but not with a wand of symmetry in the hotbar.
    #[test]
    fn a_cross_section_of_vaults_is_filled_without_a_wand_in_the_hotbar() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::platform::__private::OnBlockPlacedByCall;
        const VAULT: &str = "create:item_vault";
        const STATE: &str = "create:item_vault[axis=x,large=false]";
        const WAND: &str = "create:wand_of_symmetry";
        const PLAYER: u128 = 7;
        isolated_assembly(
            "glue::logistics::placement::tests::a_cross_section_of_vaults_is_filled_without_a_wand_in_the_hotbar",
            || {
                let (mut s, world) = TestServer::with_create(&[(STATE, 0)], &[VAULT, WAND]);
                crate::glue::world::with_test_world(world, || {
                    s.join(PLAYER);
                    let end = [[0, 64, 0], [0, 65, 0], [0, 64, 1], [0, 65, 1]];
                    for p in end {
                        s.place(p, STATE);
                        with_world(|w| {
                            w.dims[0]
                                .vaults
                                .placed(p, create_engine::kinetics::Axis::X, false);
                            w.dims[0].vaults.tick();
                        });
                    }
                    let next = end.map(|p| [1, p[1], p[2]]);
                    s.place(next[0], STATE);
                    let stack = s.stack(VAULT, 5);
                    s.act(PLAYER, Some(&stack));
                    let placer = crate::glue::player_of(&s, PLAYER);
                    let wand = s.stack(WAND, 1);
                    let (state, level) = (s.state(STATE), s.level().level);
                    for (slot, filled) in [(8, false), (9, true)] {
                        placer.unwrap().set_inventory_slot(&mut s, 8, None).unwrap();
                        let there = Some(wand.clone());
                        placer
                            .unwrap()
                            .set_inventory_slot(&mut s, slot, there)
                            .unwrap();
                        crate::platform::dispatch_on_block_placed_by(
                            &mut s,
                            OnBlockPlacedByCall {
                                stack: &stack,
                                placer,
                                level,
                                pos: next[0],
                                state,
                                face: crate::platform::BlockFace::East,
                                click: [1.0, 64.5, 0.5],
                            },
                        );
                        tick_vault_layers(&mut s.level());
                        let stands = next.map(|p| s.blocks.contains_key(&p));
                        assert_eq!(stands, [true, filled, filled, filled], "slot {slot}");
                    }
                    let left = [(VAULT.to_owned(), 2), (WAND.to_owned(), 1)];
                    assert_eq!(s.carried(PLAYER), left);
                    let placed = (
                        "minecraft:block.netherite_block.place".to_owned(),
                        (0.55, 1.2),
                    );
                    let heard = s.sounds.iter().cloned().zip(s.sounds_volume.clone());
                    assert_eq!(heard.collect::<Vec<_>>(), vec![placed; 3]);

                    // None goes where somebody stands.
                    for p in &next[1..] {
                        s.blocks.remove(p);
                    }
                    s.act(PLAYER, Some(&stack));
                    s.in_the_way.insert(next[2]);
                    let player = placer.unwrap();
                    let hand = crate::platform::Hand::Main;
                    fill_layer(
                        &mut s.level(),
                        (player, hand),
                        VAULT,
                        state,
                        next[1..].into(),
                    );
                    let stands = next.map(|p| s.blocks.contains_key(&p));
                    assert_eq!(stands, [true, true, false, true]);
                    assert_eq!(s.carried(PLAYER)[0], (VAULT.to_owned(), 3));
                });
            },
        );
    }

    #[test]
    fn an_alias_belt_keeps_its_outline_and_supports_funnels_but_not_tunnels() {
        use crate::glue::logistics::{belt_collision, funnel, tunnel};
        use crate::glue::server::update_all;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use create_engine::funnel::BeltShape;

        isolated_assembly(
            "glue::logistics::placement::tests::an_alias_belt_keeps_its_outline_and_supports_funnels_but_not_tunnels",
            || {
                let props: states::tests::Props = &[
                    ("casing", &["false", "true"]),
                    ("facing", &["east", "south"]),
                    ("part", &["start", "middle", "end"]),
                    ("slope", &["horizontal", "upward"]),
                ];
                let mut extra = states::tests::every_state("create:belt", props, &[]);
                extra.extend(states::tests::every_state(
                    "addon:belt",
                    props,
                    &[("trim", "red")],
                ));
                extra.extend([
                    ("create:andesite_funnel[extracting=true,facing=south,powered=false,waterlogged=false]", 0),
                    ("create:andesite_belt_funnel[facing=south,powered=false,shape=retracted,waterlogged=false]", 0),
                    ("create:andesite_belt_funnel[facing=south,powered=false,shape=pushing,waterlogged=false]", 1),
                    ("create:andesite_tunnel[axis=x,shape=straight]", 0),
                    ("create:andesite_tunnel[axis=z,shape=straight]", 1),
                ]);
                let (mut server, world) = TestServer::with_extra_states(&[], &extra, |registrar| {
                    states::add_alias(registrar, "addon:belt", Block::Belt).unwrap();
                });
                with_test_world(world, || {
                    let own = server.state(
                        "create:belt[casing=true,facing=south,part=middle,slope=horizontal]",
                    );
                    let alias = server.state("addon:belt[casing=true,facing=south,part=middle,slope=horizontal,trim=red2]");
                    belt_collision::ready(&server);
                    let (_, boxes) = belt_collision::outline(own).unwrap();
                    assert_eq!(belt_collision::outline(alias), Some((own, boxes)));

                    for (offset, state, shape, axis) in [
                        (0, own, BeltShape::Retracted, Axis::Z),
                        (5, alias, BeltShape::Pushing, Axis::X),
                    ] {
                        let below = [offset, 64, 0];
                        let pos = [offset, 65, 0];
                        assert!(server.level().set_state(below, state, update_all()));
                        assert_eq!(can_place_tunnel(&server.level_view(), below), state == own);
                        let funnel = server.state("create:andesite_funnel");
                        assert!(server.level().set_state(pos, funnel, update_all()));
                        with_world(|world| world.dims[0].funnel_shapes.push(pos)).unwrap();
                        funnel::tick_funnel_shapes(&mut server.level());
                        assert_eq!(
                            funnel::funnel_at(&server.level(), pos).unwrap().belt,
                            Some(shape)
                        );

                        let tunnel = server.state(if state == own {
                            "create:andesite_tunnel[axis=x,shape=straight]"
                        } else {
                            "create:andesite_tunnel[axis=z,shape=straight]"
                        });
                        assert!(server.level().set_state(pos, tunnel, update_all()));
                        with_world(|world| world.dims[0].tunnel_fresh.push(pos)).unwrap();
                        tunnel::tick_tunnels(&mut server.level());
                        assert_eq!(tunnel::tunnel_state(&server.level(), pos).unwrap().0, axis);
                    }
                });
            },
        );
    }

    /// Vanilla blocks whose own placement turns them: a Create block made from one turns with it
    /// unless the port places it.
    const TURNING_TEMPLATES: [&str; 12] = [
        "barrel",
        "bell",
        "grindstone",
        "iron_chain",
        "iron_door",
        "iron_trapdoor",
        "ladder",
        "lever",
        "powered_rail",
        "quartz_pillar",
        "repeater",
        "stripped_spruce_wood",
    ];

    /// Placed by `Placement` beyond `engine::place::facing` and `axis`, or by the module named.
    const PLACED: [&str; 30] = [
        "andesite_funnel",
        "andesite_tunnel",
        "brass_funnel",
        "brass_tunnel",
        "chute",
        "item_vault",
        "mechanical_arm",
        "nixie_tube",
        "packager",
        "repackager",
        "speedometer",
        "stressometer",
        "weighted_ejector",
        // processing
        "blaze_burner",
        // decor::place
        "bound_cardboard_block",
        "cardboard_block",
        "clipboard",
        "desk_bell",
        "item_hatch",
        "metal_girder",
        "nozzle",
        "peculiar_bell",
        "placard",
        // decor::brackets
        "metal_bracket",
        "wooden_bracket",
        // trains::carts
        "cart_assembler",
        // copycat
        "copycat_panel",
        "copycat_step",
        // stock
        "factory_gauge",
        "stock_link",
    ];

    /// Create has the vanilla rule of the block it is made from.
    const VANILLA: [&str; 19] = [
        "analog_lever",
        "andesite_door",
        "andesite_ladder",
        "brass_door",
        "brass_ladder",
        "copper_door",
        "copper_ladder",
        "framed_glass_door",
        "framed_glass_trapdoor",
        "haunted_bell",
        "powered_latch",
        "powered_toggle_latch",
        "pulse_extender",
        "pulse_repeater",
        "pulse_timer",
        "radial_chassis",
        "rose_quartz_block",
        "train_door",
        "train_trapdoor",
    ];

    /// Create turns none of these; the direction is a leftover of the block it is made from.
    const UNTURNED: [&str; 5] = [
        "depot",
        "millstone",
        "package_frogport",
        "schematicannon",
        "smart_chute",
    ];

    /// Every directional block with an item and no placement of the port's.
    fn unanswered() -> Vec<String> {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/data/create/sunrise/block");
        let context = Context {
            yaw: 100.0,
            pitch: 10.0,
            sneaking: false,
            clicked_face: Dir::Up,
            operator: false,
        };
        let mut out: Vec<String> = Block::ALL
            .iter()
            .filter(|&&block| {
                let path = format!("{dir}/{}.json", block.name());
                // Create's fluids have no block file.
                let Ok(json) = std::fs::read_to_string(path) else {
                    return false;
                };
                let turning = TURNING_TEMPLATES
                    .iter()
                    .any(|t| json.contains(&format!("\"template\": \"minecraft:{t}\"")));
                let property = ["axis", "facing", "face", "ceiling"]
                    .iter()
                    .any(|p| json.contains(&format!("\"{p}\": {{")));
                json.contains("\"item\": true")
                    && (turning || property)
                    && !placed_elsewhere(block)
                    && create_engine::place::facing(block, context, |_| false).is_none()
                    && create_engine::place::axis(block, context, |_| false, Nearby::default())
                        .is_none()
            })
            .map(|b| b.name().to_owned())
            .collect();
        out.sort();
        out
    }

    #[test]
    fn every_directional_block_is_placed_by_a_known_rule() {
        let mut known = [&PLACED[..], &VANILLA[..], &UNTURNED[..]].concat();
        known.sort();
        assert_eq!(unanswered(), known);
    }
}
