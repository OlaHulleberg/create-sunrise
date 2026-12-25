//! The copycats' Parts: their blocks' clicks and placement, the copycat items' `setPlacedBy`,
//! and the block entity that draws the material.

use super::super::items::use_one;
use super::super::persist;
use super::super::server::ServerLevel;
use super::super::states;
use super::super::world::level_index;
use super::{
    CARRIED_HIDDEN, HIDDEN, MATERIAL, SPECIAL, body, center, copycat_block, set_material, shape_of,
    shown, with, with_prop,
};
use crate::glue::contraptions::actors::SHOWN_CARRIED;
use crate::glue::names::Named as _;
use crate::glue::owned::OwnedEquipment as _;
use crate::platform::{
    BlockEntityDataSource, BlockEntityPart, BlockEntityUpdateTagEvent, BlockPart, BlockState,
    CanHarvestBlockEvent, ClientHost, Compound, DestroyProgressEvent, Direction, FrictionEvent,
    Hand, HostBlockStates, HostSide, InteractionResult, ItemPart, ItemStack, LightEmissionEvent,
    OnBlockPlacedByEvent, PlayerRef, ServerHost, SoundSource, StateForPlacementEvent, Tag,
    UseItemOnEvent,
};
use create_engine::Block;
use create_engine::copycat::{self as cc, Drawn, Shape, Special, Use};
use create_engine::kinetics::{Axis, Dir};
use std::sync::atomic::{AtomicBool, Ordering};

fn dir(d: Direction) -> Dir {
    match d {
        Direction::Down => Dir::Down,
        Direction::Up => Dir::Up,
        Direction::North => Dir::North,
        Direction::South => Dir::South,
        Direction::West => Dir::West,
        Direction::East => Dir::East,
    }
}

/// One of `stack`, as a copycat keeps it (`consumedItem`).
fn one(stack: &ItemStack) -> ItemStack {
    let mut one = stack.clone();
    let _ = one.set_count(1);
    one
}

fn play(lv: &mut ServerLevel<'_>, sound: &str, pos: [i32; 3], volume: f32, pitch: f32) {
    lv.level.play_sound(
        &mut *lv.host,
        sound,
        center(pos),
        SoundSource::Blocks,
        volume,
        pitch,
        None,
    );
}

/// The copycats' placement helpers and `PlacementOffset.placeInWorld`. A panel
/// (`CopycatPanelBlock.PlacementHelper`): on the free side nearest the hit across its facing,
/// facing the same way; the click is taken even with no place. A step (`CopycatStepBlock
/// .PlacementHelper`, a `PoleHelper` along its facing turned clockwise): past the steps in line
/// with it, with its facing and half; with no place the click goes on as usual. The new copycat
/// holds no material.
fn helper(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    click: &crate::platform::BlockClick<'_>,
    state: BlockState,
    shape: Shape,
) -> Option<InteractionResult> {
    let Some(at) = target(lv, click.pos, click.hit.point, shape) else {
        // A panel takes the click with no place; a step lets it go on.
        return matches!(shape, Shape::Panel(_)).then_some(InteractionResult::Success);
    };
    let water = lv
        .block_state(at)
        .and_then(|s| lv.host.block_state_string(s))
        .is_some_and(|t| t.starts_with("minecraft:water"));
    let base = lv.host.block_state_default(state.block())?;
    let mut next = base;
    let facts = crate::platform::HostBlockStates::block_states(&*lv.host);
    let mut props: Vec<(&str, String)> = vec![("waterlogged", water.to_string())];
    for k in ["facing", "half"] {
        if let Ok(Some(v)) = state.property(&facts, k) {
            props.push((k, v.to_owned()));
        }
    }
    for (k, v) in &props {
        if let Some(n) = with_prop(&*lv.host, next, k, v) {
            next = n;
        }
    }
    if !lv.set_state(at, next, crate::glue::server::update_all()) {
        return None;
    }
    if !use_one(&mut *lv.host, player, click.hand) {
        return None;
    }
    lv.place_sound(at);
    Some(InteractionResult::Success)
}

/// The copycat helpers' `getOffset`: where a copycat item clicked at `point` on the copycat at
/// `pos` (`shape`) goes.
fn target(lv: &ServerLevel<'_>, pos: [i32; 3], point: [f64; 3], shape: Shape) -> Option<[i32; 3]> {
    let hit = [0, 1, 2].map(|i| point[i] - f64::from(pos[i]) - 0.5);
    let step_axis = |f: Dir| match f {
        Dir::North | Dir::South => create_engine::kinetics::Axis::X,
        _ => create_engine::kinetics::Axis::Z,
    };
    match shape {
        Shape::Panel(facing) => create_engine::place::ordered_by_distance(hit, |d| {
            d.axis() != facing.axis() && lv.free(add(pos, d))
        })
        .first()
        .map(|d| add(pos, *d)),
        Shape::Step { facing, .. } => {
            let axis = step_axis(facing);
            let pole = |p: [i32; 3]| {
                lv.block_state(p).is_some_and(|s| {
                    matches!(shape_of(&*lv.host, s), Some(Shape::Step { facing: f, .. })
                        if step_axis(f) == axis)
                })
            };
            create_engine::place::pole_helper(pos, axis, hit, pole, |p| lv.free(p))
        }
    }
}

/// The copycat helpers' target for the indicator: a panel item on a panel, a step on a step,
/// and what it takes of the clicked one (its facing, a step's half too), for its ghost.
pub(crate) fn helper_target(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    point: [f64; 3],
    item: &str,
) -> Option<crate::glue::interaction::HelperTarget> {
    let shape = shape_of(&*lv.host, lv.block_state(pos)?)?;
    let (own, props) = match shape {
        Shape::Panel(f) => ("create:copycat_panel", vec![("facing", cc::dir_name(f))]),
        Shape::Step { facing, top } => (
            "create:copycat_step",
            vec![
                ("facing", cc::dir_name(facing)),
                ("half", if top { "top" } else { "bottom" }),
            ],
        ),
    };
    let props = props.into_iter().map(|(k, v)| (k, v.to_owned())).collect();
    (item == own)
        .then(|| target(lv, pos, point, shape))
        .flatten()
        .map(|at| (at, props))
}

fn add(p: [i32; 3], d: Dir) -> [i32; 3] {
    let o = d.offset();
    [p[0] + o[0], p[1] + o[1], p[2] + o[2]]
}

/// The copycat panel's and step's block moments.
pub(super) struct CopycatBlock;

#[crate::platform::sunrise_part]
impl BlockPart for CopycatBlock {
    /// `CopycatBlock.useItemOn`: a block it takes becomes its material (one consumed, none in
    /// creative), the same block again turns it (`cycleMaterial`); anything else passes to the
    /// item's own use (the wrench's is `Copycats::wrench_used`).
    fn use_item_on(
        &self,
        host: crate::platform::HostSide,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let host = match host {
            crate::platform::HostSide::Server(host) => host,
            crate::platform::HostSide::Client(host) => return predict(host, event),
        };
        let click = event.click;
        let stack = click.stack?;
        let player = crate::glue::clicker(host, click)?;
        let dimension = click.dimension.key().id().to_owned();
        let mut lv = ServerLevel::new(host, &dimension)?;
        let pos = click.pos;
        if super::super::items::is_wrench_stack(&*lv.host, Some(stack)) {
            return None;
        }
        let shape = shape_of(&*lv.host, event.state)?;
        // `CopycatPanelBlock` / `CopycatStepBlock.useItemOn`: not sneaking, its own item goes
        // beside it by the placement helper.
        let sneaking = player.entity().is_shift_key_down(&*lv.host) == Some(true);
        if !sneaking && player.may_build(&*lv.host) == Some(true) {
            let own = match shape {
                Shape::Panel(_) => "create:copycat_panel",
                Shape::Step { .. } => "create:copycat_step",
            };
            if stack.item().name(&*lv.host) == own {
                return helper(&mut lv, player, click, event.state, shape);
            }
        }
        let clicked = Dir::from_offset(click.hit.face);
        let pass = Some(InteractionResult::TryWithEmptyHand);
        let Some((mut material, special)) =
            body::accepted(&*lv.host, lv.level, pos, shape, stack, clicked)
        else {
            return pass;
        };
        // `CopycatPanelBlock.prepareMaterial`: a trapdoor lies or stands as the panel does.
        if let (Shape::Panel(facing), Special::Trapdoor) = (shape, special) {
            let yaw = player.entity().rotation(&*lv.host).map_or(0.0, |r| r[0]);
            let toward = create_engine::place::horizontal_direction(yaw);
            let near_top = click.hit.point[1] - 0.5 > f64::from(pos[1]);
            for (k, v) in cc::trapdoor_material(facing, toward, near_top) {
                if let Some(next) = with_prop(&*lv.host, material, k, v) {
                    material = next;
                }
            }
        }
        let dim = lv.dim;
        let current = with(dim, |d| d.copycats.get(&pos).and_then(|c| c.material));
        let (answer, turned) = material_use(&*lv.host, current, material);
        match answer {
            Use::Pass => pass,
            Use::Cycle => {
                if let Some(t) = turned {
                    set_material(&mut lv, pos, t);
                    persist::mark_pos_unsaved(dim, pos);
                }
                play(
                    &mut lv,
                    "minecraft:entity.item_frame.add_item",
                    pos,
                    0.75,
                    0.95,
                );
                Some(InteractionResult::Success)
            }
            Use::Apply => {
                if !use_one(&mut *lv.host, player, click.hand) {
                    return pass;
                }
                set_material(&mut lv, pos, material);
                with(dim, |d| {
                    d.copycats.entry(pos).or_default().item = Some(one(stack))
                });
                persist::mark_pos_unsaved(dim, pos);
                if let Some(sound) = body::place_sound(&*lv.host, material) {
                    play(&mut lv, &sound, pos, 1.0, 0.75);
                }
                Some(InteractionResult::Success)
            }
        }
    }

    /// `getStateForPlacement`: a panel faces away from the player's view, a step their way
    /// (upper half under a block or high on a side).
    fn state_for_placement(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut StateForPlacementEvent<'_>,
    ) -> Option<Option<BlockState>> {
        let (level, _) = states::level_view(level);
        let block = copycat_block(event.state.block())?;
        let c = event.context;
        let (yaw, pitch, _) = states::placement_view(c.source);
        let nearest = create_engine::place::ordered_by_nearest(yaw, pitch)[0];
        let horizontal = create_engine::place::horizontal_direction(yaw);
        // `getClickLocation().y - getClickedPos().getY()`.
        let hit_y = c.hit[1] - f64::from(c.pos.y);
        let shape = cc::placed(
            block == Block::CopycatPanel,
            nearest,
            horizontal,
            dir(c.face),
            hit_y,
        );
        let props: &[(&str, &str)] = match shape {
            Shape::Panel(f) => &[("facing", cc::dir_name(f))],
            Shape::Step { facing, top } => &[
                ("facing", cc::dir_name(facing)),
                ("half", if top { "top" } else { "bottom" }),
            ],
        };
        let mut state = event.state;
        for (k, v) in props {
            if let Some(next) = level.state_with_property(state, k, v) {
                state = next;
            }
        }
        Some(Some(state))
    }

    /// `CopycatBlock.getFriction`: the material's, at the copycat's position (`getMaterial`:
    /// air without a block entity, the copycat base without a material).
    fn friction(&self, level: crate::platform::LevelSide<'_>, event: &mut FrictionEvent) {
        let (level, _) = states::level_view(level);
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        if let Some(f) =
            level_material(level, pos).and_then(|m| level.friction(pos, m, event.entity))
        {
            event.friction = f;
        }
    }

    /// `CopycatBlock.getLightEmission`, with `CopycatBlockEntity.updateLight`'s answer: the
    /// material's light.
    fn light_emission(
        &self,
        host: &dyn crate::platform::Host,
        event: &mut LightEmissionEvent,
    ) -> Option<u8> {
        let level = host.level(event.dimension.key().id())?;
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        let nbt = host.block_entity(level, pos)?.data(host)?;
        let material = host.block_state_id(&shown_material(&nbt))?;
        host.block_states().light_emission(material)
    }

    /// `CopycatBlock.canHarvestBlock`: the material's rule for the player's held tool
    /// (`Player.hasCorrectToolForDrops`). The server reads the material from its own copycats:
    /// the break's drops are asked after the block entity is gone.
    fn can_harvest_block(&self, host: HostSide<'_>, event: &mut CanHarvestBlockEvent) {
        let (host, material): (&dyn crate::platform::Host, _) = match host {
            HostSide::Server(h) => {
                let material = server_material(&mut *h, event.player, event.pos);
                (&*h, material)
            }
            HostSide::Client(h) => {
                let h: &dyn crate::platform::Host = &*h;
                let material = h.entity(event.player).map(|e| {
                    e.level(h)
                        .and_then(|level| h.block_entity(level, event.pos))
                        .and_then(|be| be.data(h))
                        .map_or_else(|| AIR.to_owned(), |nbt| shown_material(&nbt))
                });
                (h, material)
            }
        };
        let Some(material) = material.and_then(|m| host.block_state_id(&m)) else {
            return;
        };
        let facts = host.block_states();
        let Some(requires) = facts.requires_correct_tool(material) else {
            return;
        };
        let held = host
            .entity(event.player)
            .and_then(|e| host.living(e))
            .and_then(|l| l.hand_item(host, Hand::Main));
        event.can_harvest = !requires
            || held.is_some_and(|s| facts.is_correct_tool_for_drops(&s, material) == Some(true));
    }

    /// `CopycatBlock.getDestroyProgress`: the material's own (`BlockState.getDestroyProgress`),
    /// for the player, as it is in the copycat's place. The server reads the material from its own
    /// copycats, as `can_harvest_block` does. A client leaves it to the block's own progress:
    /// `PlayerRef::destroy_progress` is server-only.
    fn destroy_progress(
        &self,
        host: HostSide<'_>,
        event: &mut DestroyProgressEvent,
    ) -> Option<f32> {
        let HostSide::Server(host) = host else {
            return None;
        };
        let level = event.player.level(&*host)?;
        let dimension = event.player.dimension(&*host)?;
        let material = material_at(host, &dimension.to_string(), event.pos)?;
        let material = host.block_state_id(&material)?;
        event
            .player
            .destroy_progress(host, level, event.pos, material)
    }
}

/// The material of the server's copycat at `pos` in the level of `player`, a deployer's fake one
/// too (`CopycatBlock.getMaterial`).
fn server_material(host: &mut dyn ServerHost, player: u32, pos: [i32; 3]) -> Option<String> {
    let level = host.entity(player)?.level(&*host)?;
    let dimension = level.dimension().id(&*host)?.to_owned();
    material_at(host, &dimension, pos)
}

/// The material of the server's copycat at `pos` in the dimension named (`CopycatBlock.getMaterial`).
fn material_at(host: &mut dyn ServerHost, dimension: &str, pos: [i32; 3]) -> Option<String> {
    let dim = level_index(dimension)?;
    let copycat = with(dim, |d| d.copycats.get(&pos).cloned());
    Some(match copycat {
        Some(c) => c
            .material
            .and_then(|m| host.block_state_string(m))
            .unwrap_or_else(|| cc::BASE.to_owned()),
        None => AIR.to_owned(),
    })
}

const AIR: &str = "minecraft:air";

/// `CopycatBlock.useItemOn` once a block `material` is accepted, on a copycat showing `current`
/// (None: the base): what the click does, and the material `cycleMaterial` turns to.
fn material_use(
    host: &dyn crate::platform::Host,
    current: Option<BlockState>,
    material: BlockState,
) -> (Use, Option<BlockState>) {
    let same = current.is_some_and(|c| c.block() == material.block());
    let turned = current.and_then(|c| {
        let (k, v) = body::cycle_of(host, c)?;
        with_prop(host, c, k, v)
    });
    (
        cc::use_with(true, same, current.is_some(), turned.is_some()),
        turned,
    )
}

/// The client's answer to `CopycatBlock.useItemOn`, from the material its block entity shows:
/// a panel's own item goes beside it (`CopycatPanelBlock.useItemOn`: `SUCCESS` for a player who
/// may build, not sneaking); a block it takes turns or becomes the material (`SUCCESS` before the
/// server consumes it), else the click passes. A step's own item (the placement helper,
/// Catnip's `PlacementOffset.placeInWorld`) is left to the template.
fn predict(host: &mut dyn ClientHost, event: &UseItemOnEvent<'_>) -> Option<InteractionResult> {
    let click = event.click;
    let pass = Some(InteractionResult::TryWithEmptyHand);
    let Some(stack) = click.stack else {
        return pass;
    };
    let player = host.player(click.player)?;
    let shape = shape_of(&*host, event.state)?;
    let item = stack.item().name(&*host);
    if let Shape::Panel(_) = shape
        && item == "create:copycat_panel"
        && player.entity().is_shift_key_down(&*host) != Some(true)
        && player.may_build(&*host) == Some(true)
    {
        return Some(InteractionResult::Success);
    }
    if matches!(shape, Shape::Step { .. }) && item == "create:copycat_step" {
        return None;
    }
    let level = host.level(host.dimension())?;
    let clicked = Dir::from_offset(click.hit.face);
    let Some((material, _)) = body::accepted(&*host, level, click.pos, shape, stack, clicked)
    else {
        return pass;
    };
    let Some(nbt) = host
        .block_entity(level, click.pos)
        .and_then(|e| e.data(&*host))
    else {
        return pass;
    };
    let current = host
        .block_state_id(&shown_material(&nbt))
        .filter(|c| c.block().name(&*host) != cc::BASE);
    match material_use(&*host, current, material).0 {
        Use::Pass => pass,
        Use::Cycle | Use::Apply => Some(InteractionResult::Success),
    }
}

/// The material a copycat's block entity shows (`CopycatBlockEntity.getMaterial`), the copycat
/// base when it holds none.
/// `CopycatBlock.getMaterial` through a read-only level: the material its block entity shows
/// (the copycat base without one), air without a block entity.
pub(super) fn level_material(
    level: &dyn crate::platform::LevelHost,
    pos: [i32; 3],
) -> Option<BlockState> {
    let Some(entity) = level.block_entity(pos) else {
        return level.block_state_id(AIR);
    };
    let text = level
        .block_entity_data(entity)
        .map_or_else(|| cc::BASE.to_owned(), |nbt| shown_material(&nbt));
    level.block_state_id(&text)
}

pub(super) fn shown_material(nbt: &Compound) -> String {
    match nbt.get(&MATERIAL.into()) {
        Some(Tag::String(s)) => Some(s.to_string_lossy()).filter(|s| !s.is_empty()),
        _ => None,
    }
    .unwrap_or_else(|| cc::BASE.to_owned())
}

/// `CopycatBlock.onWrenched`: the material comes off, its item back to the player (not in
/// creative). False when it holds none (`PASS`).
pub(super) fn wrench(lv: &mut ServerLevel<'_>, pos: [i32; 3], player: PlayerRef) -> bool {
    let dim = lv.dim;
    let Some(had) = with(dim, |d| {
        let c = d.copycats.get_mut(&pos)?;
        c.material?;
        Some(std::mem::take(c))
    }) else {
        return false;
    };
    if player.is_creative(&*lv.host) != Some(true)
        && let Some(item) = had.item
    {
        // `placeItemBackInInventory`: what doesn't fit drops at the player.
        crate::glue::items::give_back(&mut *lv.host, player, item);
    }
    // `levelEvent(PARTICLES_DESTROY_BLOCK, pos, Block.getId(ufte.getBlockState()))`.
    if let Some(state) = lv.block_state(pos) {
        lv.destroy_effect(pos, state);
    }
    shown(dim, pos);
    persist::mark_pos_unsaved(dim, pos);
    true
}

/// The copycat items: `CopycatBlock.setPlacedBy`.
pub(super) struct CopycatItem;

#[crate::platform::sunrise_part]
impl ItemPart for CopycatItem {
    /// `setPlacedBy`: a block in the placer's off hand becomes the material, turned to the side
    /// nearest their view.
    fn on_block_placed_by(&self, host: &mut dyn ServerHost, event: &mut OnBlockPlacedByEvent<'_>) {
        let Some(player) = event.placer else {
            return;
        };
        let Some(dimension) = event.level.dimension().id(&*host).map(str::to_owned) else {
            return;
        };
        let Some(living) = host.living(player.entity()) else {
            return;
        };
        let Some(offhand) = living.hand_item(&*host, Hand::Off) else {
            return;
        };
        let rotation = player.entity().rotation(&*host).unwrap_or([0.0; 2]);
        let Some(mut lv) = ServerLevel::new(host, &dimension) else {
            return;
        };
        let Some(shape) = shape_of(&*lv.host, event.state) else {
            return;
        };
        let pos = event.pos;
        let nearest = create_engine::place::ordered_by_nearest(rotation[0], rotation[1])[0];
        let Some((material, _)) =
            body::accepted(&*lv.host, lv.level, pos, shape, &offhand, Some(nearest))
        else {
            return;
        };
        let dim = lv.dim;
        if with(dim, |d| {
            d.copycats.get(&pos).is_some_and(|c| c.material.is_some())
        }) {
            return;
        }
        if !use_one(&mut *lv.host, player, Hand::Off) {
            return;
        }
        set_material(&mut lv, pos, material);
        with(dim, |d| {
            d.copycats.entry(pos).or_default().item = Some(one(&offhand))
        });
        persist::mark_pos_unsaved(dim, pos);
    }
}

/// The copycat's block entity: what it shows reaches its clients, which draw it.
pub(super) struct CopycatEntity;

#[crate::platform::sunrise_part]
impl BlockPart for CopycatEntity {}

/// How far the material is drawn outside the copycat's box, over the copycat's own model.
const OVER: f32 = 1.0 / 512.0;

#[crate::platform::sunrise_part]
impl BlockEntityPart for CopycatEntity {
    /// `CopycatBlockEntity.read`: a client that reads a new material redraws itself
    /// (`clientPacket && prevMaterial != material`), and `redraw` asks its light again
    /// (`updateLight`). The client's host is not writable here, so the light is asked at the
    /// next client tick.
    fn block_entity_data_received(
        &self,
        event: &mut crate::platform::BlockEntityDataReceivedEvent<'_>,
    ) {
        if event.source != BlockEntityDataSource::UpdatePacket {
            return;
        }
        let Some((level, pos)) = event.subject.with_view(|v| (v.level(), v.position())) else {
            return;
        };
        super::relight(level, pos);
    }

    fn block_entity_update_tag(
        &self,
        event: &mut BlockEntityUpdateTagEvent<'_>,
    ) -> Option<Compound> {
        crate::glue::told::update_tag(
            event.pos,
            event.entity.nbt(),
            [MATERIAL, SPECIAL, HIDDEN].into_iter(),
        )
    }

    /// `CopycatModel`: the material cut to the copycat's box, the copycat base when it holds
    /// none; a panel's trapdoor whole and its bars as the copycat bars' model.
    fn block_entity_submit(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        if let Some(mut event) = crate::glue::Submit::of(event) {
            self.submit(host, &mut event, true);
        }
    }
}

impl CopycatEntity {
    /// `in_world`: the copycat stands in the client's level, where a bars panel leaves out the
    /// sides its block entity's `HIDDEN` names (the server's, so a neighbour's change gives it
    /// new data and the kept draw goes); riding a structure, those its `CARRIED_HIDDEN` names.
    fn submit(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::glue::Submit<'_>,
        in_world: bool,
    ) {
        let Some(shape) = shape_of(host, event.state) else {
            return;
        };
        let nbt = &event.entity.nbt();
        let text = match nbt.get(&MATERIAL.into()) {
            Some(Tag::String(s)) => s.to_string_lossy(),
            _ => String::new(),
        };
        let special = match nbt.get(&SPECIAL.into()) {
            Some(Tag::Byte(1)) => Special::Bars,
            Some(Tag::Byte(2)) => Special::Trapdoor,
            _ => Special::None,
        };
        let material = if text.is_empty() {
            host.block_state_id(cc::BASE)
        } else {
            host.block_state_id(&text)
        };
        let Some(material) = material else {
            return;
        };
        let draw = &mut *event.draw;
        match cc::drawn(shape, special) {
            Drawn::Whole => {
                let full = host.block_state_string(material).unwrap_or_default();
                let (_, props) = states::split(&full);
                crate::glue::states::draw_block(&mut *draw, material.block(), &props);
            }
            Drawn::Bars(f) => {
                let key = states::key(Block::CopycatBars);
                let props = [("facing", cc::dir_name(f))];
                let hidden = if in_world {
                    nbt.get(&HIDDEN.into())
                } else {
                    match nbt.get(&SHOWN_CARRIED.into()) {
                        Some(Tag::Compound(c)) => c.get(&CARRIED_HIDDEN.into()),
                        _ => None,
                    }
                };
                let hidden = match hidden {
                    Some(&Tag::Byte(b)) => b as u8,
                    _ => 0,
                };
                let bars = Bars {
                    material,
                    vertical: f.axis() == Axis::Y,
                    hidden,
                    pos: event.pos,
                };
                let drawn = states::resolve(key, &props)
                    .is_some_and(|state| draw_bars(host, &mut *draw, state, &bars));
                if !drawn {
                    crate::glue::states::draw_block(&mut *draw, key, &props);
                }
            }
            Drawn::Cut(boxes) => {
                let Some(Some(sprites)) = host.block_sprites(&[material]).pop() else {
                    return;
                };
                for [lo, hi] in boxes {
                    let from = lo.map(|v| v - OVER);
                    let to = hi.map(|v| v + OVER);
                    for side in Direction::ALL {
                        for face in &sprites.sides[side as usize] {
                            // Faces inside the material's block are not on its sides.
                            if face.inset != 0.0 {
                                continue;
                            }
                            let Some((corners, uv)) = face.quad_on(side, from, to) else {
                                continue;
                            };
                            let tint = if face.tint_index >= 0 {
                                host.block_tint_color(material, face.tint_index, event.pos)
                                    .unwrap_or(0xFF_FFFF)
                            } else {
                                0xFF_FFFF
                            };
                            draw.quad(&face.texture, corners, uv, tint & 0xFF_FFFF);
                        }
                    }
                }
            }
        }
        draw.keep();
    }
}

/// A bars copycat panel being drawn: its material, whether it faces up or down, the sides
/// whose culled quads it leaves out (`create_engine::copycat::side_bit`) and its position.
struct Bars {
    material: BlockState,
    vertical: bool,
    hidden: u8,
    pos: [i32; 3],
}

/// Whether a bars copycat has warned of a quad it couldn't draw.
static BARS_WARNED: AtomicBool = AtomicBool::new(false);

fn warn_bars(what: std::fmt::Arguments<'_>) {
    if !BARS_WARNED.swap(true, Ordering::Relaxed) {
        log::warn!("create: a bars copycat panel left out a quad: {what}");
    }
}

/// `CopycatBarsModel`: the `copycat_bars` state's baked quads but those culled on a hidden
/// side, each on the material's sprite at the same place (`getCroppedQuads`): its particle
/// sprite, or for a culled quad of a panel facing up or down or culled up or down, the sprite of
/// the material's first unculled quad facing up. Each texture goes by the name `quad` takes
/// (vanilla's without its namespace). False, with nothing drawn, when the state has no model or
/// no quad, or none of the quads it doesn't leave out draws.
fn draw_bars(
    host: &dyn ClientHost,
    draw: &mut dyn crate::platform::BlockEntityDrawContext,
    state: BlockState,
    bars: &Bars,
) -> bool {
    let assets = host.render_assets();
    let Ok(keys) = assets.block_state_models(state) else {
        return false;
    };
    let (mut particle, mut up) = (None, None);
    if let Ok(material) = assets.block_state_models(bars.material) {
        for key in material {
            let Ok(model) = assets.baked_model(key) else {
                continue;
            };
            particle = particle.or(model.particle);
            up = up.or_else(|| {
                model
                    .quads()
                    .find(|q| q.cull.is_none() && q.facing == Direction::Up)
                    .map(|q| q.sprite)
            });
        }
    }
    let (mut quads, mut total, mut unhidden) = (Vec::new(), 0, 0);
    for key in keys {
        let Ok(model) = assets.baked_model(key) else {
            warn_bars(format_args!("no baked model for {key:?}"));
            continue;
        };
        for q in model.quads() {
            total += 1;
            if q.cull
                .is_some_and(|c| bars.hidden & cc::side_bit(dir(c)) != 0)
            {
                continue;
            }
            unhidden += 1;
            let Some((corners, uv)) = uv_rectangle(q.positions, q.uvs) else {
                warn_bars(format_args!(
                    "{}'s texture doesn't run along its edges",
                    q.sprite
                ));
                continue;
            };
            let target = match q.cull {
                Some(c) if bars.vertical || dir(c).axis() == Axis::Y => up.or(particle),
                _ => particle,
            };
            let tint = if q.tint_index >= 0 {
                host.block_tint_color(bars.material, q.tint_index, bars.pos)
                    .unwrap_or(0xFF_FFFF)
            } else {
                0xFF_FFFF
            };
            quads.push((target.unwrap_or(q.sprite), corners, uv, tint & 0xFF_FFFF));
        }
    }
    if total == 0 || (unhidden > 0 && quads.is_empty()) {
        return false;
    }
    let tried = quads.len();
    let mut drawn = 0;
    for (sprite, corners, uv, tint) in quads {
        let sprite = sprite.strip_prefix("minecraft:").unwrap_or(sprite);
        if draw.quad(sprite, corners, uv, tint) {
            drawn += 1;
        } else {
            warn_bars(format_args!("quad refused sprite {sprite}"));
        }
    }
    tried == 0 || drawn > 0
}

/// A baked quad's corners and per-corner UVs (0 to 1) as `quad` takes them: corners starting
/// where the next keeps u and the one after keeps v, and the UV rectangle in texels of 16, as
/// `FaceSprite::quad_on` gives them.
fn uv_rectangle(
    positions: &[[f32; 3]; 4],
    uvs: &[[f32; 2]; 4],
) -> Option<([[f32; 3]; 4], [f32; 4])> {
    let same = |p: f32, q: f32| (p - q).abs() < 1e-4;
    let k = (0..4).find(|&i| {
        same(uvs[i][0], uvs[(i + 1) % 4][0]) && same(uvs[(i + 1) % 4][1], uvs[(i + 2) % 4][1])
    })?;
    let order = [k, k + 1, k + 2, k + 3].map(|i| i % 4);
    let (first, opposite) = (uvs[k], uvs[(k + 2) % 4]);
    Some((
        order.map(|i| positions[i]),
        [first[0], first[1], opposite[0], opposite[1]].map(|t| t * 16.0),
    ))
}

/// A copycat riding a moving structure: its material as it was taken (`CopycatModel`).
pub(super) fn draw_carried(host: &dyn ClientHost, event: &mut crate::glue::Submit<'_>) {
    CopycatEntity.submit(host, event, false);
}

#[cfg(test)]
mod tests {
    use super::uv_rectangle;

    /// `CopycatBlock.canHarvestBlock` asks the material whoever digs, a deployer too.
    #[test]
    fn a_deployer_s_dig_finds_the_material() {
        use crate::glue::deployer_clicks::{FAKE, PLAYER, POS, run};
        run(
            "glue::copycat::parts::tests::a_deployer_s_dig_finds_the_material",
            &[("minecraft:obsidian", 0)],
            &[],
            |s| {
                let material = Some(s.state("minecraft:obsidian"));
                super::with(0, |d| {
                    let copycat = super::super::Copycat {
                        material,
                        item: None,
                    };
                    d.copycats.insert(POS, copycat);
                });
                let lv = s.level();
                let fake = lv.host.fake_player(lv.level, FAKE, "Deployer").unwrap();
                let player = crate::glue::player_of(s, PLAYER).unwrap();
                for digger in [player, fake] {
                    let found = super::server_material(s, digger.entity().id(), POS);
                    assert_eq!(found.as_deref(), Some("minecraft:obsidian"));
                }
            },
        );
    }

    #[test]
    fn a_baked_quad_s_uvs_become_quad_s_rectangle() {
        let p = [
            [1.0, 1.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
        ];
        let (c, uv) = uv_rectangle(&p, &[[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]]).unwrap();
        assert_eq!((c, uv), (p, [0.0, 0.0, 16.0, 16.0]));
        let (c, uv) = uv_rectangle(&p, &[[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]]).unwrap();
        assert_eq!(c, [p[1], p[2], p[3], p[0]]);
        assert_eq!(uv, [16.0, 16.0, 0.0, 0.0]);
        assert!(uv_rectangle(&p, &[[0.0, 0.0], [0.5, 1.0], [1.0, 0.5], [0.2, 0.1]]).is_none());
    }
}
