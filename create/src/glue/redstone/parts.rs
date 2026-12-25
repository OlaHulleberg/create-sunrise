//! The redstone blocks' own moments: the signal they give (`getSignal`, `getDirectSignal`,
//! `isSignalSource`, from their state alone), the repeater ticks they take from the block they
//! are built on, a click on them, a minecart over a controller rail, and how they are placed.

use super::detectors;
use super::ticks::{
    diode_of, lamp_of, latch_of, link_of, rail_of, set_latch, toggle_diode, toggle_link,
};
use super::{block_at, info, offset};
use crate::glue::names::Named as _;
use crate::glue::server::{ServerLevel, update_all};
use crate::glue::states;
use crate::glue::world::{level_index, try_with_world, with_world};
use crate::platform::{
    BlockClick, BlockPart, BlockSignalEvent, BlockState, ContentsChangedEvent, Flow, HostSide,
    InteractionResult, IsSignalSourceEvent, LevelHost, LevelWriteHost, MinecartPassEvent,
    Registrar, ServerHost, StateForPlacementEvent, TickBlockEvent, UseItemOnEvent,
    UseWithoutItemEvent,
};
use create_engine::Block;
use create_engine::kinetics::Dir;
use std::cell::RefCell;

/// The blocks this part is on.
const BLOCKS: [Block; 11] = [
    Block::PoweredLatch,
    Block::PoweredToggleLatch,
    Block::PulseRepeater,
    Block::PulseExtender,
    Block::PulseTimer,
    Block::RoseQuartzLamp,
    Block::RedstoneLink,
    Block::AnalogLever,
    Block::ContentObserver,
    Block::StockpileSwitch,
    Block::ControllerRail,
];

pub(super) fn register(r: &mut dyn Registrar) {
    for block in BLOCKS {
        states::block_part(r, block, RedstoneBlock);
    }
    for name in VANILLA_CONTAINERS {
        let key = r.block_key(name);
        r.block_part(key, WatchedContainer);
    }
    for tag in ["minecraft:shulker_boxes", "minecraft:copper_chests"] {
        r.block_part_tag(tag, WatchedContainer);
    }
}

/// The engine's index of a level a hook names, without touching a world borrowed by a write
/// the glue started.
pub(crate) fn dim_of(dimension: &str) -> Option<usize> {
    try_with_world(|_| ())?;
    level_index(dimension)
}

/// Vanilla's containers (with the shulker boxes and copper chests of their tags): smart observers
/// and threshold switches looking at one look again as soon as its contents change, as Create's
/// do each tick (`VersionedInventoryTrackerBehaviour`), not only every lazy interval.
const VANILLA_CONTAINERS: [&str; 12] = [
    "minecraft:chest",
    "minecraft:trapped_chest",
    "minecraft:barrel",
    "minecraft:hopper",
    "minecraft:dropper",
    "minecraft:dispenser",
    "minecraft:furnace",
    "minecraft:blast_furnace",
    "minecraft:smoker",
    "minecraft:brewing_stand",
    "minecraft:crafter",
    "minecraft:chiseled_bookshelf",
];

/// The part on vanilla's containers: their changes reach the detectors watching them.
struct WatchedContainer;

#[crate::platform::sunrise_part]
impl BlockPart for WatchedContainer {
    fn contents_changed(&self, host: &mut dyn ServerHost, event: &mut ContentsChangedEvent) {
        // Most containers have no detector on them: nothing more than this look.
        let watched = try_with_world(|w| w.dims.iter().any(|d| !d.detectors.watching.is_empty()));
        if watched != Some(true) {
            return;
        }
        let Some(dim) = event
            .level
            .dimension()
            .id(&*host)
            .map(str::to_owned)
            .and_then(|d| dim_of(&d))
        else {
            return;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        with_world(|w| w.detectors_contents_changed(dim, pos));
    }
}

/// `RoseQuartzLampBlock.getDistanceToPowered`: what a comparator reads of the row of lamps that
/// starts at `pos` and goes on in `column`, away from it.
fn lamp_distance(level: &dyn LevelHost, pos: [i32; 3], column: Dir) -> i32 {
    let step = column.offset();
    create_engine::lamp::distance_to_powered(|i| {
        let at = [0, 1, 2].map(|axis| pos[axis] + step[axis] * i);
        let (block, info) = states::id(level.block_state(at)?).and_then(info)?;
        lamp_of(block, &info).map(|l| l.powering)
    })
}

struct RedstoneBlock;

#[crate::platform::sunrise_part]
impl BlockPart for RedstoneBlock {
    /// `BlockState.getSignal` / `getDirectSignal`. The hook names the face touching the reader;
    /// vanilla's direction points from the reader to the block.
    fn block_signal(&self, level: &dyn LevelHost, event: &mut BlockSignalEvent) {
        let Some((block, info)) = states::id(event.state).and_then(info) else {
            return;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        let face = Dir::ALL[event.face as usize];
        let side = face.opposite();
        let dim = || dim_of(event.dimension.key().id());
        let signal = if let Some((_, l)) = latch_of(block, &info) {
            create_engine::latch::signal(&l, side)
        } else if let Some((_, s)) = diode_of(block, &info) {
            create_engine::diode::signal(&s, side)
        } else if let Some(l) = lamp_of(block, &info) {
            // The reader, on the face the hook names: another lamp reads 0.
            let reader = offset(pos, face);
            let reader_is_lamp = dim().is_some_and(|dim| {
                try_with_world(|w| w.block_at(dim, reader) == Some(Block::RoseQuartzLamp))
                    == Some(true)
            });
            let comparator = level.block_state(reader).and_then(|s| level.state_block(s))
                == Some("minecraft:comparator");
            if comparator && !event.direct {
                lamp_distance(level, pos, side)
            } else {
                create_engine::lamp::signal(&l, reader_is_lamp, event.direct)
            }
        } else if let Some((facing, receiver, _)) = link_of(block, &info) {
            let received = if receiver {
                dim()
                    .and_then(|dim| try_with_world(|w| w.dims[dim].links.received(pos)))
                    .unwrap_or(0)
            } else {
                0
            };
            create_engine::link::signal(receiver, facing, received, side, event.direct)
        } else if matches!(
            block,
            Block::AnalogLever | Block::ContentObserver | Block::StockpileSwitch
        ) {
            let Some(dim) = dim() else {
                return;
            };
            detectors::detector_signal(dim, pos, block, &info, side, event.direct)
        } else {
            return;
        };
        event.signal = signal;
    }

    /// `isSignalSource`: a latch, a brass diode, a rose quartz lamp, a lever and a switch give a
    /// signal, and a powered receiver and a powered observer.
    fn is_signal_source(&self, _level: &dyn LevelHost, event: &mut IsSignalSourceEvent) {
        let Some((block, info)) = states::id(event.state).and_then(info) else {
            return;
        };
        let source = latch_of(block, &info).is_some()
            || diode_of(block, &info).is_some()
            || lamp_of(block, &info).is_some()
            || link_of(block, &info).is_some_and(|(_, receiver, powered)| receiver && powered)
            || matches!(block, Block::AnalogLever | Block::StockpileSwitch)
            || (block == Block::ContentObserver && info.powered);
        if source {
            event.source = true;
        }
    }

    /// A latch's or a brass diode's scheduled tick is the glue's (`ticks`): the repeater it is
    /// built on doesn't run its own.
    fn tick_block(&self, _level: &mut dyn LevelWriteHost, event: &mut TickBlockEvent) -> Flow {
        let Some((block, _)) = states::id(event.state).and_then(info) else {
            return Flow::Continue;
        };
        if create_engine::world::latch_kind(block).is_some()
            || create_engine::world::diode_kind(block).is_some()
        {
            return Flow::Cancel;
        }
        Flow::Continue
    }

    fn use_item_on(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let host = match host {
            HostSide::Server(host) => host,
            HostSide::Client(host) => return predict(host, event.state, event.click, true),
        };
        use_item_on(host, event.state, event.click)
    }

    fn use_without_item(
        &self,
        host: HostSide<'_>,
        event: &mut UseWithoutItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let host = match host {
            HostSide::Server(host) => host,
            HostSide::Client(host) => return predict(host, event.state, event.click, false),
        };
        use_block(host, event.state, event.click, None, false)
    }

    /// `ControllerRailBlock.onMinecartPass`: a cart on a controller rail going its way (or still)
    /// is set to `power / 15` of the top speed with the rail along it; one going against it, or
    /// on an unpowered rail, is pulled to the rail's centre (`decelerateCart`). The top speed is
    /// the rail's default (`getRailMaxSpeed`, 0.4); a furnace cart is pushed along the rail.
    fn minecart_pass(&self, host: &mut dyn ServerHost, event: &mut MinecartPassEvent) {
        let Some(rail) = states::id(event.state)
            .and_then(info)
            .and_then(|(b, i)| rail_of(b, &i))
        else {
            return;
        };
        let cart = event.entity;
        let (Some(at), Some(velocity)) = (cart.position(&*host), cart.delta_movement(&*host))
        else {
            return;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        let (motion, push) = create_engine::rail::cart_motion(
            rail,
            pos,
            at,
            velocity,
            create_engine::cart::RAIL_MAX_SPEED,
        );
        let _ = cart.set_delta_movement(host, motion);
        if let Some(m) = host.minecart(cart)
            && m.kind(&*host) == Some(crate::platform::MinecartKind::Furnace)
        {
            m.set_push(host, [push[0], 0.0, push[1]]);
        }
    }

    /// `ControllerRailBlock.getStateForPlacement`: straight across the player's facing,
    /// backwards when facing a positive way. A rose quartz lamp is `powered` as placed
    /// (`RoseQuartzLampBlock.getStateForPlacement`: `hasNeighborSignal`). A smart observer or threshold switch turns to
    /// what it will watch, and again once placed (`place_detectors`) for what is not told here.
    fn state_for_placement(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut StateForPlacementEvent<'_>,
    ) -> Option<Option<BlockState>> {
        let (level, server) = states::level_view(level);
        let block = states::level_block(level, event.state)?;
        let c = event.context;
        let (yaw, pitch, sneaking) = states::placement_view(c.source);
        match block {
            Block::ControllerRail => {
                let (shape, backwards) =
                    create_engine::rail::placement(create_engine::place::horizontal_direction(yaw));
                let state = with_properties(
                    level,
                    event.state,
                    &[
                        ("shape", shape.name()),
                        ("backwards", if backwards { "true" } else { "false" }),
                        // `BaseRailBlock.getStateForPlacement`'s water.
                        (
                            "waterlogged",
                            if crate::glue::logistics::placement::in_water(level, event) {
                                "true"
                            } else {
                                "false"
                            },
                        ),
                    ],
                )?;
                Some(Some(state))
            }
            Block::RoseQuartzLamp => {
                let pos = [c.pos.x, c.pos.y, c.pos.z];
                let powered = level.has_neighbor_signal(pos)?;
                let state = level.state_with_property(
                    event.state,
                    "powered",
                    if powered { "true" } else { "false" },
                )?;
                Some(Some(state))
            }
            Block::ContentObserver | Block::StockpileSwitch => {
                let pos = [c.pos.x, c.pos.y, c.pos.z];
                let ctx = create_engine::place::Context {
                    yaw,
                    pitch,
                    sneaking,
                    clicked_face: Dir::ALL[c.face as usize],
                    operator: false,
                };
                let placing = Placing {
                    dimension: event.dimension.key().id().to_owned(),
                    pos,
                    looking: create_engine::place::nearest_looking_directions(
                        ctx,
                        c.replace_clicked,
                    ),
                    nearest: create_engine::place::ordered_by_nearest(yaw, pitch)[0],
                    horizontal: create_engine::place::horizontal_direction(yaw),
                    sneaking,
                    switch: block == Block::StockpileSwitch,
                };
                let (target, facing) =
                    placing.toward(|at| detectors::detects_placing(level, at, !placing.switch));
                let state = with_properties(
                    level,
                    event.state,
                    &[
                        ("target", target.name()),
                        ("facing", crate::glue::kinetics::dir_name(facing)),
                    ],
                )?;
                if server {
                    PLACING.with_borrow_mut(|p| p.push(placing));
                }
                Some(Some(state))
            }
            _ => None,
        }
    }
}

/// `state` with `props` set, through the level's own state parser.
pub(crate) fn with_properties(
    level: &dyn LevelHost,
    state: BlockState,
    props: &[(&str, &str)],
) -> Option<BlockState> {
    let text = level.state_string(state)?;
    let (name, mut own) = states::split(&text);
    for (k, v) in props {
        own.iter_mut().find(|(key, _)| key == k)?.1 = v;
    }
    let body: Vec<String> = own.iter().map(|(k, v)| format!("{k}={v}")).collect();
    level.block_state_id(&format!("{name}[{}]", body.join(",")))
}

/// A smart observer or threshold switch being placed, as its placer stood.
struct Placing {
    dimension: String,
    pos: [i32; 3],
    looking: [Dir; 6],
    nearest: Dir,
    horizontal: Dir,
    sneaking: bool,
    switch: bool,
}

impl Placing {
    /// The `target` and `facing` it takes with something to watch where `detects` says.
    fn toward(&self, detects: impl Fn([i32; 3]) -> bool) -> (create_engine::steam::Face, Dir) {
        create_engine::observe::placement(
            self.looking,
            self.nearest,
            self.horizontal,
            self.sneaking,
            |d| detects(offset(self.pos, d)),
        )
    }
}

thread_local! {
    static PLACING: RefCell<Vec<Placing>> = const { RefCell::new(Vec::new()) };
}

/// Forgets the placements waiting (the world closed).
pub(super) fn forget() {
    PLACING.with_borrow_mut(Vec::clear);
}

/// `SmartObserverBlock.getStateForPlacement` / `ThresholdSwitchBlock`'s for the detectors placed
/// in `lv` since its last tick: the first side, the clicked one and then the nearest the
/// placer's look first, with something to watch. The placement did so already (`state_for_placement`),
/// but for other mods' fluid handlers, which it can't read.
pub(super) fn place_detectors(lv: &mut ServerLevel<'_>) {
    if PLACING.with_borrow(Vec::is_empty) {
        return;
    }
    let mine: Vec<Placing> = PLACING.with_borrow_mut(|p| {
        let (mine, rest) = std::mem::take(p)
            .into_iter()
            .partition(|x| x.dimension == lv.dimension);
        *p = rest;
        mine
    });
    for p in mine {
        let Some((block, _)) = block_at(lv, p.pos) else {
            continue;
        };
        let want = if p.switch {
            Block::StockpileSwitch
        } else {
            Block::ContentObserver
        };
        if block != want {
            continue;
        }
        let found: Vec<[i32; 3]> = Dir::ALL
            .into_iter()
            .map(|d| offset(p.pos, d))
            .filter(|&at| detectors::detects(lv, at, !p.switch))
            .collect();
        let (target, facing) = p.toward(|at| found.contains(&at));
        let Some(state) = lv.block_state(p.pos) else {
            continue;
        };
        let next = {
            use crate::platform::HostBlockStates;
            let facts = lv.host.block_states();
            state
                .with(&facts, "target", target.name())
                .and_then(|s| s.with(&facts, "facing", crate::glue::kinetics::dir_name(facing)))
        };
        if let Ok(next) = next
            && next != state
        {
            lv.set_state(p.pos, next, update_all());
        }
    }
}

/// `BrassDiodeBlock.toggle` and `ToggleLatchBlock.useItemOn`: a click flips the block only for a
/// player who may build, not sneaking, and not holding a wrench.
fn toggles(may_build: bool, back: bool, wrench: bool) -> bool {
    may_build && !back && !wrench
}

/// The client's answer to a click on one of the redstone blocks, where Create's use does not
/// wait for the server: `item_hook` for `useItemOn`, else `useWithoutItem`. A diode's
/// (`BrassDiodeBlock.toggle`) and a latch's (`ToggleLatchBlock.useItemOn`,
/// `PoweredLatchBlock.activated`) is `SUCCESS` when it flips and
/// `PASS_TO_DEFAULT_BLOCK_INTERACTION` otherwise, with no `useWithoutItem` of their own; a
/// threshold switch's (`ThresholdSwitchBlock.useItemOn`) whatever the hand holds but a wrench,
/// an analog lever's (`AnalogLeverBlock.useWithoutItem`) always, with its dust, a link's
/// `toggleMode` while sneaking. A smart observer's filter slot and a link's frequency slots are
/// `RightClickBlock` events.
fn predict(
    host: &mut dyn crate::platform::ClientHost,
    state: BlockState,
    click: &BlockClick<'_>,
    item_hook: bool,
) -> Option<InteractionResult> {
    let (block, info) = crate::glue::client_state(&*host, state)?;
    let player = host.player(click.player)?;
    let back = player.is_secondary_use_active(&*host).unwrap_or(false);
    let wrench = crate::glue::items::is_wrench_stack(&*host, click.stack);
    match block {
        Block::AnalogLever if item_hook => Some(InteractionResult::TryWithEmptyHand),
        Block::AnalogLever => super::client::lever_clicked(host, click.pos, &info),
        Block::StockpileSwitch if item_hook => Some(if wrench {
            InteractionResult::TryWithEmptyHand
        } else {
            InteractionResult::Success
        }),
        Block::RedstoneLink if !item_hook && back => Some(InteractionResult::Success),
        b if !item_hook
            && (create_engine::world::diode_kind(b).is_some()
                || create_engine::world::latch_kind(b).is_some()) =>
        {
            Some(InteractionResult::Pass)
        }
        b if item_hook && create_engine::world::diode_kind(b).is_some() => {
            let may_build = player.may_build(&*host).unwrap_or(false);
            Some(if toggles(may_build, back, wrench) {
                InteractionResult::Success
            } else {
                InteractionResult::TryWithEmptyHand
            })
        }
        b if item_hook && create_engine::world::latch_kind(b).is_some() => {
            let may_build = player.may_build(&*host).unwrap_or(false);
            let (kind, l) = latch_of(block, &info)?;
            let flips = toggles(may_build, back, wrench)
                && create_engine::latch::activated(kind, &l).is_some();
            Some(if flips {
                InteractionResult::Success
            } else {
                InteractionResult::TryWithEmptyHand
            })
        }
        _ => None,
    }
}

/// `useItemOn` of the redstone block `state` on the server.
pub(in crate::glue) fn use_item_on(
    host: &mut dyn ServerHost,
    state: BlockState,
    click: &BlockClick<'_>,
) -> Option<InteractionResult> {
    let held = click.stack.map(|s| s.item().name(&*host));
    use_block(host, state, click, held.as_deref(), true)
}

/// A click on one of the redstone blocks, with `held` the item id in the clicking hand and
/// `item_hook` whether it is `useItemOn` that asks.
pub(in crate::glue) fn use_block(
    host: &mut dyn ServerHost,
    state: BlockState,
    click: &BlockClick<'_>,
    held: Option<&str>,
    item_hook: bool,
) -> Option<InteractionResult> {
    let (block, info) = states::id(state).and_then(info)?;
    let toggler = create_engine::world::diode_kind(block).is_some()
        || create_engine::world::latch_kind(block).is_some();
    if toggler && !item_hook {
        // Brass diodes and latches have no `useWithoutItem`: the plain block's passes.
        return Some(InteractionResult::Pass);
    }
    if item_hook && held.is_none() && !toggler {
        // `useWithoutItem` takes an empty hand.
        return Some(InteractionResult::TryWithEmptyHand);
    }
    let player = crate::glue::clicker(&*host, click)?;
    let back = player.is_secondary_use_active(&*host).unwrap_or(false);
    let may_build = player.may_build(&*host).unwrap_or(false);
    let dimension = click.dimension.key().id().to_owned();
    let mut lv = ServerLevel::new(host, &dimension)?;
    let pos = click.pos;
    let wrench = held.is_some_and(crate::glue::items::is_wrench_id);
    let in_hand = click.stack.map(|s| s.item().name(&*lv.host));
    match block {
        Block::AnalogLever => detectors::lever_use_item_on(held).or_else(|| {
            detectors::use_lever(&mut lv, pos, back).then_some(InteractionResult::SuccessServer)
        }),
        Block::ContentObserver | Block::StockpileSwitch => detectors::use_detector(
            &mut lv,
            click,
            block == Block::StockpileSwitch,
            &info,
            in_hand.as_deref(),
            back,
            may_build,
        )
        .then_some(InteractionResult::SuccessServer),
        Block::RedstoneLink => {
            let (facing, receiver, _) = link_of(block, &info)?;
            use_link(&mut lv, pos, click, facing, receiver, back, held)
                .then_some(InteractionResult::SuccessServer)
        }
        b if create_engine::world::diode_kind(b).is_some() => {
            // BrassDiodeBlock.useItemOn -> `toggle`: not while sneaking, nor with a wrench, nor
            // for a player who may not build, which pass to the default interaction. A click on
            // its value box is the box's.
            if !toggles(may_build, back, wrench) {
                return Some(InteractionResult::TryWithEmptyHand);
            }
            let (_, s) = diode_of(block, &info)?;
            toggle_diode(&mut lv, pos, s.inverted);
            Some(InteractionResult::SuccessServer)
        }
        b if create_engine::world::latch_kind(b).is_some() => {
            // ToggleLatchBlock.useItemOn: not for a player who may not build, nor while
            // sneaking, nor with a wrench. A powered latch held by its inputs passes the click
            // on (`PoweredLatchBlock.activated`), so the held item is used. Both pass to the
            // default interaction.
            if !toggles(may_build, back, wrench) {
                return Some(InteractionResult::TryWithEmptyHand);
            }
            let (kind, l) = latch_of(block, &info)?;
            let Some(n) = create_engine::latch::activated(kind, &l) else {
                return Some(InteractionResult::TryWithEmptyHand);
            };
            // `activated`: a lever click, 0.6 turning on, 0.5 turning off.
            let pitch = if l.powering { 0.5 } else { 0.6 };
            lv.play_block_sound("minecraft:block.lever.click", pos, 0.3, pitch);
            set_latch(&mut lv, pos, n);
            Some(InteractionResult::SuccessServer)
        }
        _ => None,
    }
}

/// `LinkHandler.onBlockActivated`: the item in hand (none: empty) tunes the slot under the
/// crosshair. Sneaking with an empty hand, or a wrench, toggles the link (`onWrenched`). True
/// when the click was taken.
fn use_link(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    click: &BlockClick<'_>,
    facing: Dir,
    receiver: bool,
    back: bool,
    held: Option<&str>,
) -> bool {
    if held.is_some_and(crate::glue::items::is_wrench_id) {
        if back {
            return false;
        }
        toggle_link(lv, pos, receiver);
        return true;
    }
    if back {
        // `useWithoutItem` while sneaking: only with both hands empty does the block see it.
        if held.is_none() {
            toggle_link(lv, pos, receiver);
            return true;
        }
        return false;
    }
    // A controller's click passed on to `useWithoutItem` is still the controller's.
    let in_hand = click.stack.map(|s| s.item().name(&*lv.host));
    if in_hand.as_deref() == Some("create:linked_controller") {
        return false;
    }
    let fake =
        crate::glue::clicker(&*lv.host, click).is_some_and(|p| crate::glue::is_fake(&*lv.host, p));
    let slots = if fake {
        deployer_slots(lv, pos, click, facing)
    } else {
        let local = [0, 1, 2].map(|i| click.hit.point[i] - f64::from(pos[i]));
        create_engine::link::hit_slot(facing, local)
            .into_iter()
            .collect()
    };
    let dim = lv.dim;
    // `Frequency.of`: the item, and its colour when dyed.
    let key = super::frequency_key(&*lv.host, click.stack.filter(|_| held.is_some()));
    for first in &slots {
        with_world(|w| w.link_frequency(dim, pos, *first, &key));
        // `LinkHandler.onBlockActivated`: an item frame's add sound.
        lv.play_block_sound("minecraft:entity.item_frame.add_item", pos, 0.25, 0.1);
    }
    !slots.is_empty()
}

/// The slots a deployer's click on the link at `pos` sets (`LinkHandler.onBlockActivated` with
/// a fake player), by its own look rather than the click's hit.
fn deployer_slots(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    click: &BlockClick<'_>,
    facing: Dir,
) -> Vec<bool> {
    let Some(face) = Dir::from_offset(click.hit.face) else {
        return Vec::new();
    };
    let (from, to) = create_engine::deployer::look_ray(pos, face);
    let hit = lv.level.clip(
        &*lv.host,
        from,
        to,
        crate::platform::ClipBlock::Collider,
        crate::platform::ClipFluid::None,
        crate::platform::CollisionContext::Empty,
    );
    let (at, side) = match hit {
        Ok(crate::platform::ClipOutcome::Hit(hit)) => (hit.location, Dir::ALL[hit.face as usize]),
        // A miss ends the ray, its face toward where it came from.
        _ => (to, face),
    };
    let local = [0, 1, 2].map(|i| at[i] - f64::from(pos[i]));
    create_engine::link::fake_slots(facing, local, side)
}

#[cfg(test)]
mod tests {
    use super::{Dir, lamp_distance, toggles};
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;

    #[test]
    fn a_comparator_reads_how_far_the_lit_lamp_is() {
        isolated_assembly(
            "glue::redstone::parts::tests::a_comparator_reads_how_far_the_lit_lamp_is",
            || {
                const DARK: &str =
                    "create:rose_quartz_lamp[powered=false,powering=false,activated=false]";
                const LIT: &str =
                    "create:rose_quartz_lamp[powered=false,powering=true,activated=false]";
                let states = [(DARK, 0), (LIT, 1)];
                let (mut s, world) = TestServer::with_extra_states(&[], &states, |_| {});
                with_test_world(world, || {
                    let read =
                        |s: &TestServer| lamp_distance(&s.level_view(), [0, 64, 0], Dir::East);
                    for lit in 0..3 {
                        for x in 0..3 {
                            s.place([x, 64, 0], if x == lit { LIT } else { DARK });
                        }
                        assert_eq!(read(&s), 15 - lit);
                    }
                    s.place([1, 64, 0], "minecraft:air");
                    assert_eq!(read(&s), 0);
                });
            },
        );
    }

    #[test]
    fn a_click_flips_a_diode_or_latch_only_for_a_builder_with_a_free_hand() {
        assert!(toggles(true, false, false));
        // `mayBuild` false: adventure mode.
        assert!(!toggles(false, false, false));
        // `isShiftKeyDown`.
        assert!(!toggles(true, true, false));
        // `AllItems.WRENCH.isIn(stack)`.
        assert!(!toggles(true, false, true));
    }
}
