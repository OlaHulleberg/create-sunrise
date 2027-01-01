//! Analog levers, smart observers (content observers) and threshold switches (stockpile
//! switches): their signals, clicks, looks at their targets and output ticks, the levers'
//! handles to clients, and the debug commands standing in for the switch's screen.

use super::block_at;
use crate::glue::items::filters;
use crate::glue::logistics::items::{max_stack, slot_limit};
use crate::glue::names::Named as _;
use crate::glue::persist;
use crate::glue::server::{ServerLevel, UPDATE_CLIENTS, update_all};
use crate::glue::subsystem::CommandCall;
use crate::glue::world::{try_with_world, with_world};
use crate::glue::{nearby, net};
use crate::platform::{
    BlockClick, Command, CommandArgumentValue, Flow, HostTransaction, InteractionResult, ItemStack,
    PlayerRef, ServerHost, Text,
};
use create_engine::Block;
use create_engine::board::{FilterClick, filter_click};
use create_engine::filter::Filter;
use create_engine::kinetics::Dir;
use create_engine::observe::{self, CENTRE_REACH, Seen, Slot, Watch};
use create_engine::parts::StateInfo;

/// `getSignal` / `getDirectSignal` of an analog lever (its block entity's state), a smart
/// observer (15 while `powered`) or a threshold switch (15 after its delay), none into an
/// observer's or switch's target. `side` is vanilla's direction. Read without borrowing a world
/// a write of the glue holds.
pub(super) fn detector_signal(
    dim: usize,
    pos: [i32; 3],
    block: Block,
    info: &StateInfo,
    side: Dir,
    direct: bool,
) -> i32 {
    use create_engine::lever;
    let facing = info.facing.unwrap_or(Dir::North);
    let read = |f: &dyn Fn(&create_engine::world::Dimension) -> i32| {
        try_with_world(|w| f(&w.dims[dim])).unwrap_or(0)
    };
    let target = || {
        observe::target_direction(
            info.target.unwrap_or(create_engine::steam::Face::Wall),
            facing,
        )
    };
    match block {
        Block::AnalogLever => {
            let face = info.face.unwrap_or(create_engine::steam::Face::Floor);
            let connected = lever::connected(face, facing);
            read(&|d| lever::signal(d.levers.state(pos), connected, side, direct))
        }
        _ if direct => 0,
        Block::ContentObserver => observe::observer_signal(info.powered, target(), side),
        _ => {
            let target = target();
            read(&|d| {
                d.detectors
                    .switches
                    .get(&pos)
                    .map_or(0, |s| s.signal(target, side))
            })
        }
    }
}

/// `AnalogLeverBlock.useItemOn`, which the lever does not override: `BlockBehaviour.useItemOn`
/// answers `PASS_TO_DEFAULT_BLOCK_INTERACTION` whatever the hand holds, so a click with an item
/// goes on to `useWithoutItem` for the main hand (`ServerPlayerGameMode.useItemOn`). Only the
/// wrench gets here with an item: `ItemUseOverrides` takes every other click first, and a
/// sneaking player's item skips the block. None for an empty hand, whose click is the lever's own.
pub(crate) fn lever_use_item_on(held: Option<&str>) -> Option<InteractionResult> {
    held.map(|_| InteractionResult::TryWithEmptyHand)
}

/// `AnalogLeverBlock.useWithoutItem`: one up, or down while sneaking; the click's sound at the
/// new state's pitch. True when it was taken.
pub(crate) fn use_lever(lv: &mut ServerLevel<'_>, pos: [i32; 3], back: bool) -> bool {
    let dim = lv.dim;
    let now = lv.game_time();
    let Some(state) = with_world(|w| w.dims[dim].levers.click(pos, back, now)).flatten() else {
        return true;
    };
    persist::mark_pos_unsaved(dim, pos);
    lv.play_block_sound(
        "minecraft:block.lever.click",
        pos,
        0.2,
        create_engine::lever::click_pitch(state),
    );
    true
}

/// A click on a smart observer or threshold switch: on its filter slot
/// (`FilteredDetectorFilterSlot`, `FilteringBehaviour.onShortInteract`) the held stack becomes
/// its filter (`filters::swap_filter`), an empty hand clears it; elsewhere a switch opens its
/// screen (`switch_screen`). True when it was taken.
pub(super) fn use_detector(
    lv: &mut ServerLevel<'_>,
    click: &BlockClick<'_>,
    switch: bool,
    info: &StateInfo,
    held: Option<&str>,
    back: bool,
    may_build: bool,
) -> bool {
    let Some(player) = crate::glue::clicker(&*lv.host, click) else {
        return false;
    };
    let fake = crate::glue::is_fake(&*lv.host, player);
    let pos = click.pos;
    let side = Dir::from_offset(click.hit.face);
    // `ValueSettingsInputHandler.canInteract`: a builder, not sneaking, no clipboard in hand.
    let may_use_value_box = may_build && !back && held != Some("create:clipboard");
    let slot = match (side, info.target, info.facing) {
        (Some(side), Some(t), Some(f)) if may_use_value_box => {
            observe::filter_side(t, f, side, switch).then(|| observe::filter_slot(side))
        }
        _ => None,
    };
    let on_slot = filter_click(
        slot,
        crate::glue::aim(&*lv.host, player, click),
        crate::glue::items::wrench::engine_held(held),
    );
    // `canShortInteract`: a wrench or an arm changes nothing, the click is still the slot's.
    if on_slot == FilterClick::Keep {
        return true;
    }
    if crate::glue::items::is_wrench_opt(held) {
        return false;
    }
    if on_slot == FilterClick::Set {
        filters::swap_filter(lv, player, click.hand, pos, |lv, filter| {
            let dim = lv.dim;
            match with_world(|w| w.dims[dim].detectors.set_filter(pos, filter)) {
                Some(Ok(old)) => {
                    persist::mark_pos_unsaved(dim, pos);
                    old
                }
                // No detector there: the filter taken goes back.
                Some(Err(back)) => back,
                None => None,
            }
        });
        return true;
    }
    // ThresholdSwitchBlock.useItemOn: SUCCESS, and the screen.
    if switch && !fake {
        super::switch_screen::open(lv, player, pos);
    }
    switch
}

/// Whether an observer watches Create's `block` though it may be no item or fluid handler: a belt,
/// depot, ejector, funnel or anything with a pipe behaviour.
fn observed_block(block: Option<Block>) -> bool {
    matches!(
        block,
        Some(
            Block::Belt
                | Block::Depot
                | Block::TrackStation
                | Block::WeightedEjector
                | Block::AndesiteFunnel
                | Block::BrassFunnel
                | Block::AndesiteBeltFunnel
                | Block::BrassBeltFunnel
        )
    ) || block.is_some_and(crate::glue::fluids::is_pipe)
}

/// [`detects`] while the block is being placed, but for other mods' fluid handlers, which no view
/// of a level tells of there.
pub(super) fn detects_placing(
    level: &dyn crate::platform::LevelHost,
    at: [i32; 3],
    observer: bool,
) -> bool {
    let block = crate::glue::states::level_info_at(level, at).map(|(b, _)| b);
    matches!(block, Some(Block::ItemVault))
        || block.is_some_and(crate::glue::fluids::holds_fluids)
        || observer && observed_block(block)
        || level.block_entity(at).is_some() && level.has_item_capability(at, None) == Some(true)
}

/// Whether a smart observer (`observer`) or threshold switch placed beside `at` would look at it
/// (`getStateForPlacement`): an item or fluid handler, and for the observer a belt, depot,
/// ejector, pipe (anything with a pipe behaviour) or funnel too.
pub(super) fn detects(lv: &mut ServerLevel<'_>, at: [i32; 3], observer: bool) -> bool {
    let block = block_at(lv, at).map(|(b, _)| b);
    if matches!(block, Some(Block::ItemVault))
        || crate::glue::fluids::fluid_handler_tanks(lv, at).is_some()
    {
        return true;
    }
    if observer && observed_block(block) {
        return true;
    }
    lv.level
        .capability(&mut *lv.host, &crate::platform::ITEMS, at, None)
        .is_some()
        || lv
            .level
            .capability(&mut *lv.host, &crate::platform::FLUIDS, at, None)
            .is_some()
}

fn observed_target(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<([i32; 3], Option<Filter>)> {
    let (Block::ContentObserver, info) = block_at(lv, pos)? else {
        return None;
    };
    let target = observe::target_pos(pos, info.target?, info.facing?);
    let filter = with_world(|w| w.dims[lv.dim].detectors.filter(pos).cloned()).flatten();
    Some((target, filter))
}

/// A smart observer's display link reads the matching stacks and counts from its target's
/// inventory, keeping components for `CountedItemStackList` and the observer's filter.
pub(crate) fn observed_items(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
) -> Option<Vec<(ItemStack, u32)>> {
    let (target, filter) = observed_target(lv, pos)?;
    let (slots, _) = seen_at(lv, target, false).0.inventory?;
    Some(
        slots
            .into_iter()
            .filter_map(|s| Some((s.item?, s.count)))
            .filter(|(s, count)| *count > 0 && filters::passes(&*lv.host, filter.as_ref(), s))
            .collect(),
    )
}

/// The matching fluids a smart observer's display link reads from its target's tanks.
pub(crate) fn observed_fluids(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
) -> Option<Vec<(create_engine::tank::Fluid, u32)>> {
    let (target, filter) = observed_target(lv, pos)?;
    let tanks = seen_at(lv, target, false).0.tanks?;
    let passes = filters::Detector {
        host: &*lv.host,
        filter: filter.as_ref(),
    };
    use create_engine::filter::Passes;
    Some(
        tanks
            .into_iter()
            .filter_map(|t| Some((t.fluid?, t.amount)))
            .filter(|(f, n)| *n > 0 && passes.fluid(*f))
            .collect(),
    )
}

/// The stack in slot `slot` of the block entity at `pos`.
pub(crate) fn slot_stack(lv: &ServerLevel<'_>, pos: [i32; 3], slot: u32) -> Option<ItemStack> {
    let entity = lv.host.block_entity(lv.level, pos)?;
    entity.item_slot(&*lv.host, slot).ok().flatten()
}

/// The item id of `stack`.
pub(crate) fn item_id(lv: &ServerLevel<'_>, stack: &ItemStack) -> String {
    stack.item().name(&*lv.host)
}

/// Every slot of the item handler at `pos`, whatever its sides (`bypassSidedness`): each one's
/// item, count and largest stack there. None when there is none.
fn container_slots(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> Option<Vec<Slot<ItemStack>>> {
    let handler = lv
        .level
        .capability(&mut *lv.host, &crate::platform::ITEMS, pos, None)?;
    let size = handler.size(&mut *lv.host);
    let mut slots = Vec::with_capacity(size);
    for i in 0..size {
        let amount = handler.amount(&mut *lv.host, i);
        let slot = match handler.resource(&mut *lv.host, i) {
            Some(r) if amount > 0 => Slot {
                item: Some(r.as_stack().clone()),
                count: amount,
                max_stack: max_stack(&*lv.host, r.as_stack())
                    .min(handler.capacity(&mut *lv.host, i, Some(&r)).max(1)),
            },
            _ => Slot {
                item: None,
                count: 0,
                max_stack: 64,
            },
        };
        slots.push(slot);
    }
    Some(slots)
}

/// What the detector at `pos` finds at `target`, and how it is watched from now on. The
/// target's own item id is read only for an observer with a filter.
fn seen_at(
    lv: &mut ServerLevel<'_>,
    target: [i32; 3],
    block_item: bool,
) -> (Seen<ItemStack>, Watch) {
    let dim = lv.dim;
    let mut seen = Seen {
        // `new ItemStack(block)`: the block's item (a carrot crop's carrot, redstone wire's
        // redstone), none for a block without one.
        block_item: if block_item {
            lv.block_state(target)
                .and_then(|s| lv.host.block_item(s.block()))
                .map(|k| k.name(&*lv.host))
                .filter(|n| n != "minecraft:air")
        } else {
            None
        },
        ..Seen::default()
    };
    let block = block_at(lv, target).map(|(b, _)| b);
    match block {
        // `TransportedItemStackHandlerBehaviour.handleCenteredProcessingOnAllItems(.45)`: the
        // items within .45 of the segment's centre.
        Some(Block::Belt) => {
            let items = with_world(|w| {
                let d = &w.dims[dim];
                let c = d.belt_of.get(&target)?;
                let belt = d.belts.get(c)?;
                let index = belt.chain.iter().position(|q| *q == target)? as f32;
                Some(
                    belt.items
                        .items
                        .iter()
                        .filter(|i| (index + 0.5 - i.position).abs() < CENTRE_REACH)
                        .map(|i| i.item.to_string())
                        .collect::<Vec<_>>(),
                )
            })
            .flatten()
            .unwrap_or_default();
            seen.transported = Some(items);
            (seen, Watch::Belt)
        }
        // `DepotBehaviour.applyToAllItems`: the held stack once within .45 of the centre (a
        // stack still sliding in is looked at again each tick).
        Some(Block::Depot | Block::TrackStation | Block::WeightedEjector) => {
            let held = with_world(|w| w.dims[dim].depots.get(&target).copied().flatten()).flatten();
            let item = slot_stack(lv, target, 0).map(|s| item_id(lv, &s));
            let near = held.is_none_or(|h| 0.5 - h.position <= CENTRE_REACH);
            seen.transported = Some(item.filter(|_| near).into_iter().collect());
            (seen, if near { Watch::Notified } else { Watch::Belt })
        }
        // An item vault's whole inventory (`getSlotLimit` 64).
        Some(Block::ItemVault) => {
            if let Some(parts) = with_world(|w| w.dims[dim].vaults.inventory(target)).flatten() {
                let mut slots = Vec::with_capacity(parts.len() * create_engine::vault::SLOTS);
                for p in parts {
                    for i in 0..create_engine::vault::SLOTS as u32 {
                        slots.push(match slot_stack(lv, p, i) {
                            Some(s) => Slot {
                                max_stack: slot_limit(&*lv.host, &s),
                                count: s.count(),
                                item: Some(s),
                            },
                            None => Slot {
                                item: None,
                                count: 0,
                                max_stack: 64,
                            },
                        });
                    }
                }
                seen.inventory = Some((slots, 64));
            }
            (seen, Watch::Notified)
        }
        // `FluidTransportBehaviour`: a pipe's flows, and nothing more.
        _ if let Some(flows) = crate::glue::fluids::pipe_inflows(lv, target) => {
            seen.flows = Some(flows);
            (seen, Watch::Tick)
        }
        // `ChainConveyorBlockEntity.getLoopingPackages`, and nothing more.
        Some(Block::ChainConveyor) => {
            let packages = crate::glue::packages::looping_packages(dim, target);
            seen.looping = Some(packages.iter().map(|s| item_id(lv, s)).collect());
            (seen, Watch::Tick)
        }
        // A fluid tank's fluid handler: the whole tank, telling of its changes.
        Some(Block::FluidTank) => {
            seen.tanks = crate::glue::fluids::fluid_handler_tanks(lv, target);
            (seen, Watch::Notified)
        }
        // Another Create block's slots tell of their changes; a vanilla container does not,
        // nor do the other fluid handlers' tanks.
        other => {
            seen.inventory = container_slots(lv, target).map(|slots| (slots, 64));
            seen.tanks = match other {
                Some(_) => crate::glue::fluids::fluid_handler_tanks(lv, target),
                None => capability_tanks(lv, target),
            };
            // What a portable interface hands on changes with its contraption, unannounced.
            let watch = if other == Some(Block::PortableStorageInterface)
                || other.is_some() && seen.tanks.is_some()
            {
                Watch::Tick
            } else if (seen.inventory.is_some() || seen.tanks.is_some()) && other.is_none() {
                Watch::Lazy
            } else {
                Watch::Notified
            };
            (seen, watch)
        }
    }
}

/// The tanks of another block's fluid handler (`FLUIDS`, whatever its sides): each one's fluid
/// (none for one the port has no fluid for), amount and capacity, and whether a simulated drain
/// of it gives any. None when it has none.
fn capability_tanks(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
) -> Option<Vec<create_engine::observe::TankSlot>> {
    let handler = lv
        .level
        .capability(&mut *lv.host, &crate::platform::FLUIDS, pos, None)?;
    let size = handler.size(&mut *lv.host);
    let mut tanks = Vec::with_capacity(size);
    for i in 0..size {
        let amount = handler.amount(&mut *lv.host, i);
        let resource = handler.resource(&mut *lv.host, i).filter(|_| amount > 0);
        let Some(r) = resource else {
            // An empty tank's capacity for nothing in particular: water's.
            let water = lv.host.fluid_key("minecraft:water").map(|k| {
                crate::platform::FluidResource::of(&crate::platform::FluidStack::new(k, 1))
            });
            let capacity = water.map_or(0, |w| handler.capacity(&mut *lv.host, i, Some(&w)));
            tanks.push(create_engine::observe::TankSlot::of(None, capacity));
            continue;
        };
        let capacity = handler.capacity(&mut *lv.host, i, Some(&r));
        let fluid = crate::glue::fluids::handler::fluid_of(&*lv.host, &r);
        // `drain(fluidInTank, SIMULATE)`: taken in a transaction that is then dropped.
        let drained = match lv.host.transaction(|host, tx| {
            Err::<(), u32>(handler.extract_at(host, tx, i, &r, amount).unwrap_or(0))
        }) {
            Err(crate::platform::TransactionError::Aborted(n)) => n,
            _ => 0,
        };
        tanks.push(create_engine::observe::TankSlot {
            fluid,
            amount,
            capacity,
            drains: drained > 0,
        });
    }
    Some(tanks)
}

/// What a threshold switch finds at `target` (`updateCurrentLevel`), and how it is watched: a
/// rope pulley is a `ThresholdSwitchObservable` (its rope's end from the bottom of the world
/// up to the pulley), read every `lazyTick` as it moves, and so is a block another mod
/// [registered](super::observables); a belt segment's item handler
/// (`ItemHandlerBeltSegment`) is one slot holding the stack over that segment, also read every
/// `lazyTick` (it has no inventory version); else what a smart observer sees.
pub(crate) fn switch_seen(lv: &mut ServerLevel<'_>, target: [i32; 3]) -> (Seen, Watch) {
    let dim = lv.dim;
    match block_at(lv, target) {
        Some((block @ (Block::RopePulley | Block::ElevatorPulley), _)) => {
            let seen = Seen {
                custom: Some(pulley_reading(lv, target, block)),
                ..Seen::default()
            };
            (seen, Watch::Lazy)
        }
        // `BeltBlock.canTransportObjects`: not a vertical or sideways belt.
        Some((Block::Belt, info)) => {
            let transports = info.belt.is_some_and(|b| {
                !matches!(
                    b.slope,
                    create_engine::belt::Slope::Vertical | create_engine::belt::Slope::Sideways
                )
            });
            if !transports {
                return (Seen::default(), Watch::Notified);
            }
            // `BeltInventory.getStackAtOffset`: the first stack past the segment's start and
            // not past its end.
            let stack = with_world(|w| {
                let d = &w.dims[dim];
                let c = d.belt_of.get(&target)?;
                let belt = d.belts.get(c)?;
                let offset = belt.chain.iter().position(|q| *q == target)? as f32;
                belt.items
                    .items
                    .iter()
                    .find(|i| i.position <= offset + 1.0 && i.position > offset)
                    .map(|i| (i.item.to_string(), u32::from(i.count)))
            })
            .flatten();
            let slot = match stack {
                Some((item, count)) => Slot {
                    max_stack: u32::from(crate::glue::logistics::items::stack_limit(
                        &*lv.host, &item,
                    )),
                    item: Some(item),
                    count,
                },
                None => Slot {
                    item: None,
                    count: 0,
                    max_stack: 64,
                },
            };
            let seen = Seen {
                inventory: Some((vec![slot], 64)),
                ..Seen::default()
            };
            (seen, Watch::Lazy)
        }
        _ => {
            let (mut seen, watch) = seen_at(lv, target, false);
            seen.custom = super::observables::reading(lv, target);
            // `lazyTick`: what a portable interface hands on can be a whole vault.
            let watch = match lv.create_block(target) {
                Some(Block::PortableStorageInterface | Block::PortableFluidInterface) => {
                    Watch::Lazy
                }
                // Nothing tells of its data changing, a value it has yet to give included.
                _ if super::observables::is_registered(lv, target) => Watch::Lazy,
                _ => watch,
            };
            (seen.map_inventory(|stack| item_id(lv, &stack)), watch)
        }
    }
}

/// `PulleyBlockEntity` as a `ThresholdSwitchObservable`: (the level's lowest y, the pulley's y
/// less its offset, the pulley's y). A running pulley's offset is where it is
/// (`getInterpolatedOffset(.5)`), a still one's its own rope and magnet hanging from it, or none
/// where it is an elevator's (`ElevatorPulleyBlockEntity.disassemble`).
fn pulley_reading(lv: &ServerLevel<'_>, pos: [i32; 3], block: Block) -> (i32, i32, i32) {
    let dim = lv.dim;
    let min = lv.level.height(&*lv.host).map_or(-64, |h| h.0);
    let running = with_world(|w| {
        let lifts = &w.dims[dim].lifts;
        match block {
            Block::ElevatorPulley if !lifts.pulleys.contains_key(&pos) => {
                lifts.elevators.get(&pos).map(|e| e.offset)
            }
            // One that mirrors another stays at what it hung as it started.
            _ => lifts.pulleys.get(&pos).map(|p| match p.mirrors {
                Some(_) => p.initial as f32,
                None => p.offset,
            }),
        }
    });
    let offset = match running.flatten() {
        Some(offset) => offset as i32,
        None if block == Block::ElevatorPulley => 0,
        None => crate::glue::contraptions::hanging_rope(lv, pos),
    };
    (min, pos[1] - offset, pos[1])
}

/// A smart observer's or threshold switch's look at its target (`SmartObserverBlockEntity
/// .tick`, `ThresholdSwitchBlockEntity.updateCurrentLevel`).
fn look(lv: &mut ServerLevel<'_>, pos: [i32; 3], now: i64) {
    let dim = lv.dim;
    let Some((block, info)) = block_at(lv, pos) else {
        return;
    };
    let (Some(t), Some(f)) = (info.target, info.facing) else {
        return;
    };
    let target = observe::target_pos(pos, t, f);
    if !lv.is_loaded(target) {
        // It stays as it is until its target is there to look at, which no notice tells: Create's
        // switch loads it (`updateCurrentLevel`'s `getBlockEntity`).
        with_world(|w| w.dims[dim].detectors.watch(pos, Watch::Lazy, now));
        return;
    }
    let filter = with_world(|w| w.dims[dim].detectors.filter(pos).cloned()).flatten();
    match block {
        Block::ContentObserver => {
            let (seen, watch) = seen_at(lv, target, filter.is_some());
            let passes = filters::Detector {
                host: &*lv.host,
                filter: filter.as_ref(),
            };
            let found = observe::observe(&passes, &seen.map_inventory(|stack| item_id(lv, &stack)));
            let effect = with_world(|w| {
                let d = &mut w.dims[dim].detectors;
                d.watch(pos, watch, now);
                d.observer_look(pos, found, now, info.powered)
            })
            .unwrap_or_default();
            if effect.power_on {
                // `activate`: `setBlockAndUpdate`, then `updateNeighborsAt`.
                lv.set_flags(pos, &[("powered", true)], update_all());
                lv.update_signal_neighbors(pos);
            }
        }
        Block::StockpileSwitch => {
            let (seen, watch) = switch_seen(lv, target);
            let passes = filters::Detector {
                host: &*lv.host,
                filter: filter.as_ref(),
            };
            let reading = observe::fill_level(&passes, &seen);
            let Some((u, changed)) = with_world(|w| {
                let d = &mut w.dims[dim];
                d.detectors.watch(pos, watch, now);
                let s = d.detectors.switches.get_mut(&pos)?;
                let before = (s.level, s.state);
                let u = s.update_level(reading);
                let changed = (s.level, s.state) != before;
                if u.schedule {
                    d.detectors.schedule_switch(pos, now);
                }
                Some((u, changed))
            })
            .flatten() else {
                return;
            };
            if changed {
                persist::mark_pos_unsaved(dim, pos);
            }
            if let Some(level) = u.display
                && level != info.level
            {
                let flags = if u.update {
                    update_all()
                } else {
                    UPDATE_CLIENTS
                };
                const LEVELS: [&str; 6] = ["0", "1", "2", "3", "4", "5"];
                lv.set_property(pos, "level", LEVELS[usize::from(level.min(5))], flags);
            }
        }
        _ => {}
    }
}

/// Analog levers whose neighbours are due to hear of them, smart observers and threshold
/// switches whose targets changed (or whose lazy interval came round, or whose belt or depot
/// carries items), their turn-offs and output ticks. Nothing runs without any of these.
pub(super) fn tick_detectors(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let now = lv.game_time();
    let Some((due, removed, shown)) = with_world(|w| {
        w.detectors_tanks_changed(dim);
        let l = &mut w.dims[dim].levers;
        (
            l.take_due(now),
            std::mem::take(&mut l.removed),
            std::mem::take(&mut l.shown),
        )
    }) else {
        return;
    };
    // `AnalogLeverBlockEntity.tick` (`lastChange` ran out) and `onRemove`: `updateNeighbors`.
    for pos in due.into_iter().chain(removed) {
        lv.update_signal_neighbors(pos);
    }
    if !shown.is_empty() {
        for (players, seen) in nearby::by_watchers(lv, &shown) {
            send_levers(lv, &players, &seen);
        }
    }
    let Some((checks, ticks)) = with_world(|w| {
        let d = &mut w.dims[dim];
        let mut checks = d.detectors.take_checks(now);
        let ticks = d.detectors.take_switch_ticks(now);
        if !d.detectors.belt_watch.is_empty() {
            // Observers on a belt (or a depot a stack slides onto) that holds items look
            // each tick.
            for p in &d.detectors.belt_watch {
                let busy = d.detectors.target_of.get(p).is_some_and(|t| {
                    d.belt_of
                        .get(t)
                        .and_then(|c| d.belts.get(c))
                        .is_some_and(|b| !b.items.items.is_empty())
                        || d.depots.get(t).is_some_and(|h| h.is_some())
                });
                if busy {
                    checks.push(*p);
                }
            }
            checks.sort_unstable();
            checks.dedup();
        }
        (checks, ticks)
    }) else {
        return;
    };
    // `ThresholdSwitchBlock.tick` -> `updatePowerAfterDelay`: the output follows, then
    // `blockUpdated`.
    for pos in ticks {
        let follows = with_world(|w| {
            w.dims[dim]
                .detectors
                .switches
                .get_mut(&pos)
                .map(|s| s.power_after_delay())
        })
        .flatten();
        if follows == Some(true) {
            persist::mark_pos_unsaved(dim, pos);
            lv.update_signal_neighbors(pos);
        }
    }
    for pos in checks {
        look(lv, pos, now);
    }
    // `SmartObserverBlock.tick`: `powered` false (`setBlock(.., UPDATE_CLIENTS)`), then
    // `updateNeighborsAt`.
    for pos in with_world(|w| w.dims[dim].detectors.take_offs(now)).unwrap_or_default() {
        if lv.set_flags(pos, &[("powered", false)], UPDATE_CLIENTS) {
            lv.update_signal_neighbors(pos);
        }
    }
}

/// Levers' states to `players` (gone ones: their handles hidden).
pub(super) fn send_levers(lv: &mut ServerLevel<'_>, players: &[PlayerRef], levers: &[[i32; 3]]) {
    if players.is_empty() || levers.is_empty() {
        return;
    }
    let dim = lv.dim;
    let mut shown: Vec<create_engine::lever::Shown> = Vec::new();
    for &pos in levers {
        let at = block_at(lv, pos)
            .filter(|(b, _)| *b == Block::AnalogLever)
            .and_then(|(_, i)| Some((i.face?, i.facing?)));
        let lever = with_world(|w| w.dims[dim].levers.levers.get(&pos).map(|l| l.state)).flatten();
        match (at, lever) {
            (Some((face, facing)), Some(s)) => shown.push((pos, Some(s), face, facing)),
            _ => shown.push((pos, None, create_engine::steam::Face::Floor, Dir::North)),
        }
    }
    for chunk in shown.chunks(256) {
        let m = create_engine::lever::encode(chunk);
        net::send_to_players(&mut *lv.host, players, create_engine::lever::CHANNEL, &m);
    }
}

// ---------------------------------------------------------------------------------------------
// Debug commands

const THRESHOLD_USAGE: &str =
    "usage: create_debug threshold <x y z> <offBelow> <onAbove> [inverted] [stacks]";

/// `/create_debug threshold <pos> <offBelow> <onAbove> [inverted] [stacks]`, standing in for
/// the switch's screen (`ConfigureThresholdSwitchPacket.applySettings`), and
/// `/create_debug redstone_state <pos>`: what a lever, observer or switch holds. For tests.
pub(super) fn register_commands(commands: &mut Vec<crate::platform::Command>) {
    commands.push(Command::op(
        "create_debug threshold <pos:block_pos> <values:text>",
        2,
    ));
    commands.push(Command::op(
        "create_debug redstone_state <pos:block_pos>",
        2,
    ));
}

pub(super) fn run_command(host: &mut dyn ServerHost, event: &mut CommandCall<'_>) -> Flow {
    let c = event.command;
    let literals: Vec<&str> = c.literals.iter().map(String::as_str).collect();
    let set = match literals.as_slice() {
        ["create_debug", "threshold"] => true,
        ["create_debug", "redstone_state"] => false,
        _ => return Flow::Continue,
    };
    let arg = |name: &str| {
        c.arguments
            .iter()
            .find(|a| a.name == name)
            .map(|a| &a.value)
    };
    let Some(CommandArgumentValue::BlockPos(pos)) = arg("pos").cloned() else {
        return Flow::Continue;
    };
    let Some(dimension) = c
        .dimension
        .id(&*host)
        .map(str::to_owned)
        .map(|d| d.to_string())
    else {
        return Flow::Cancel;
    };
    let line = match ServerLevel::new(host, &dimension) {
        None => "no Create world here".to_owned(),
        Some(mut lv) => {
            if set {
                let values = match arg("values") {
                    Some(CommandArgumentValue::String(s)) => s.clone(),
                    _ => String::new(),
                };
                set_threshold(&mut lv, pos, &values)
            } else {
                let dim = lv.dim;
                let now = lv.game_time();
                with_world(|w| redstone_state(&w.dims[dim], pos, now)).unwrap_or_default()
            }
        }
    };
    let _ = host.commands().feedback(Text::literal(line), false);
    Flow::Cancel
}

fn set_threshold(lv: &mut ServerLevel<'_>, pos: [i32; 3], values: &str) -> String {
    let tokens: Vec<&str> = values.split_whitespace().collect();
    let num = |n: usize| tokens.get(n).and_then(|t| t.parse::<i32>().ok());
    let flag = |n: usize| tokens.get(n).is_some_and(|t| *t == "true" || *t == "1");
    let (Some(off), Some(on)) = (num(0), num(1)) else {
        return THRESHOLD_USAGE.into();
    };
    if configure(lv, pos, off, on, flag(2), flag(3)) {
        format!("threshold switch: off below {off}, on above {on}")
    } else {
        "no threshold switch there".into()
    }
}

/// `ConfigureThresholdSwitchPacket.applySettings` on the switch at `pos`: its thresholds,
/// `setInverted` (the output follows at once) and `inStacks`; it looks at its target again.
/// False when there is no switch.
pub(super) fn configure(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    off: i32,
    on: i32,
    inverted: bool,
    stacks: bool,
) -> bool {
    let dim = lv.dim;
    let changed = with_world(|w| {
        let d = &mut w.dims[dim];
        let s = d.detectors.switches.get_mut(&pos)?;
        s.off_below = off;
        s.on_above = on;
        s.in_stacks = stacks;
        let follows = inverted != s.inverted && {
            s.inverted = inverted;
            s.power_after_delay()
        };
        d.detectors.checks.push(pos);
        Some(follows)
    })
    .flatten();
    let Some(follows) = changed else {
        return false;
    };
    persist::mark_pos_unsaved(dim, pos);
    if follows {
        lv.update_signal_neighbors(pos);
    }
    true
}

/// `/create_debug redstone_state`'s line.
fn redstone_state(d: &create_engine::world::Dimension, pos: [i32; 3], now: i64) -> String {
    if let Some(l) = d.levers.levers.get(&pos) {
        return format!(
            "analog lever: state {}, neighbours told {}",
            l.state,
            l.due
                .map_or("already".into(), |t| format!("in {} ticks", t - now))
        );
    }
    if let Some(o) = d.detectors.observers.get(&pos) {
        return format!(
            "smart observer: filter {}, target {:?}, sees {}, off {}",
            o.filter.as_ref().map_or("none".into(), Filter::describe),
            d.detectors.target_of.get(&pos),
            o.sustained.is_some(),
            o.off_at
                .map_or("not pending".into(), |t| format!("in {} ticks", t - now))
        );
    }
    if let Some(s) = d.detectors.switches.get(&pos) {
        return format!(
            "threshold switch: level {} of {}..{}, off below {}, on above {}, state {}, inverted \
             {}, powered {}, filter {}",
            s.level,
            s.min,
            s.max,
            s.off_below,
            s.on_above,
            s.state,
            s.inverted,
            s.powered,
            s.filter.as_ref().map_or("none".into(), Filter::describe)
        );
    }
    if let Some(x) = d.diodes.get(&pos) {
        return format!(
            "brass diode: {:?}, state {} of {}, powered {}, powering {}, running {}",
            x.kind, x.state, x.max, x.powered, x.powering, x.running
        );
    }
    "no analog lever, smart observer, threshold switch or brass diode there".into()
}

/// `SmartObserverBlock.onFunnelTransfer`: the funnel at `funnel` moved `item`; each smart
/// observer beside it looking at it, whose filter passes the item, is on for 4 ticks
/// (`activate(4)`).
pub(crate) fn funnel_transfer(lv: &mut ServerLevel<'_>, funnel: [i32; 3], item: &ItemStack) {
    crate::glue::advancements::award_placer(lv, funnel, "funnel");
    let dim = lv.dim;
    let now = lv.game_time();
    for d in Dir::ALL {
        let o = d.offset();
        let pos = [funnel[0] + o[0], funnel[1] + o[1], funnel[2] + o[2]];
        let Some((Block::ContentObserver, info)) = block_at(lv, pos) else {
            continue;
        };
        let (Some(t), Some(f)) = (info.target, info.facing) else {
            continue;
        };
        if observe::target_pos(pos, t, f) != funnel {
            continue;
        }
        let filter = with_world(|w| w.dims[dim].detectors.filter(pos).cloned()).flatten();
        let passes = filters::Detector {
            host: &*lv.host,
            filter: filter.as_ref(),
        };
        if !create_engine::filter::Passes::item(&passes, &item_id(lv, item)) {
            continue;
        }
        let on = with_world(|w| {
            w.dims[dim]
                .detectors
                .observer_activate(pos, 4, now, info.powered)
        })
        .unwrap_or(false);
        if on {
            lv.set_flags(pos, &[("powered", true)], update_all());
            lv.update_signal_neighbors(pos);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue #111: a wrench used on an analog lever without sneaking clicks it. The lever has
    /// no `useItemOn` of its own, so the click goes on to `useWithoutItem` (one up) for any
    /// held item; an empty hand is the lever's own click.
    #[test]
    fn a_held_item_goes_on_to_the_levers_use_without_item() {
        for held in ["create:wrench", "minecraft:stick"] {
            assert_eq!(
                lever_use_item_on(Some(held)),
                Some(InteractionResult::TryWithEmptyHand),
                "{held}"
            );
        }
        assert_eq!(lever_use_item_on(None), None);
    }

    /// Nothing tells a detector when the contraption behind an interface changes.
    #[test]
    fn an_observer_looks_at_a_portable_interface_every_tick_and_a_switch_every_lazy_tick() {
        use crate::glue::trains::test_server::{
            PORTABLE_FLUID_INTERFACE, PORTABLE_STORAGE_INTERFACE, TestServer, isolated_assembly,
        };
        isolated_assembly(
            "glue::redstone::detectors::tests::an_observer_looks_at_a_portable_interface_every_tick_and_a_switch_every_lazy_tick",
            || {
                let (mut s, world) = TestServer::with_create(&[], &[]);
                crate::glue::world::with_test_world(world, || {
                    for interface in [PORTABLE_STORAGE_INTERFACE, PORTABLE_FLUID_INTERFACE] {
                        s.place([5, 64, 5], interface);
                        let (_, watch) = seen_at(&mut s.level(), [5, 64, 5], false);
                        assert!(matches!(watch, Watch::Tick), "{interface}");
                        let (_, watch) = switch_seen(&mut s.level(), [5, 64, 5]);
                        assert!(matches!(watch, Watch::Lazy), "{interface}");
                    }
                });
            },
        );
    }

    #[test]
    fn a_switch_reads_the_value_a_registered_block_has() {
        use crate::api::threshold::{ObservableQuery, Reading, RegisterError, register_observable};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::platform::{Compound, Tag, Text};
        const BATTERY: &str = "mymod:battery";
        fn read(query: &ObservableQuery<'_>) -> Option<Reading> {
            let Some(Tag::Int(current)) = query.data.get(&"Charge".into()) else {
                return None;
            };
            Some(Reading::new(*current, 100).with_min(-5))
        }
        isolated_assembly(
            "glue::redstone::detectors::tests::a_switch_reads_the_value_a_registered_block_has",
            || {
                thread_local!(static KIND: std::cell::Cell<Option<crate::platform::BlockEntityTypeKey>> =
                    const { std::cell::Cell::new(None) });
                let refused = register_observable("create:battery", read, |_| Text::literal(""));
                assert!(matches!(
                    refused,
                    Err(RegisterError::ReservedNamespace { .. })
                ));
                register_observable(BATTERY, read, |v| {
                    assert!(v < 1000, "boom");
                    Text::literal(format!("{v} FE"))
                })
                .unwrap();
                let (mut s, world) = TestServer::with_extra_states(&[], &[(BATTERY, 0)], |r| {
                    r.block_key(BATTERY);
                    KIND.set(Some(
                        r.block_entity_type(BATTERY).blocks(&[BATTERY]).build(),
                    ));
                });
                crate::glue::world::with_test_world(world, || {
                    let at = [5, 64, 5];
                    for (charge, want) in [
                        (Some(40), Some((-5, 40, 100))),
                        (Some(400), Some((-5, 400, 100))),
                        (None, None),
                    ] {
                        let data = charge.map(|c| ("Charge".into(), Tag::Int(c)));
                        s.with_entity(at, BATTERY, KIND.get().unwrap(), Compound::from_iter(data));
                        let (seen, watch) = switch_seen(&mut s.level(), at);
                        assert_eq!(seen.custom, want);
                        // Without a value too: it may have one the next time.
                        assert!(matches!(watch, Watch::Lazy));
                    }
                    // Showing no items either, it would otherwise be waited on for word of a change.
                    let at = [6, 64, 5];
                    s.place(at, BATTERY);
                    assert!(container_slots(&mut s.level(), at).is_none());
                    let (seen, watch) = switch_seen(&mut s.level(), at);
                    assert_eq!((seen.custom, watch), (None, Watch::Lazy));
                });
                let shown = super::super::observables::format;
                assert_eq!(shown(BATTERY, 7), Some(Text::literal("7 FE")));
                assert_eq!(shown("mymod:other", 7), None);
                // Dropped for its panic: a bare number, and no reading from then on.
                assert_eq!(shown(BATTERY, 1000), Some(Text::literal("1000")));
                assert_eq!(shown(BATTERY, 7), Some(Text::literal("7")));
            },
        );
    }

    #[test]
    fn an_observer_looks_again_at_a_target_that_is_not_loaded() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::redstone::detectors::tests::an_observer_looks_again_at_a_target_that_is_not_loaded",
            || {
                let name = "create:content_observer[facing=north,powered=true,target=wall]";
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[(name, 0)],
                    crate::glue::kinetics::register_kinetics,
                );
                crate::glue::world::with_test_world(world, || {
                    let pos = [5, 64, 0];
                    s.place(pos, name);
                    let (_, info) = block_at(&s.level(), pos).unwrap();
                    let target =
                        observe::target_pos(pos, info.target.unwrap(), info.facing.unwrap());
                    s.unloaded.insert([target[0] >> 4, target[2] >> 4]);
                    with_world(|w| w.dims[0].detectors.placed(pos, false, target));
                    let again = |s: &mut TestServer| {
                        look(&mut s.level(), pos, 0);
                        with_world(|w| {
                            let d = &mut w.dims[0].detectors;
                            d.take_checks(0);
                            (1..=100).any(|t| !d.take_checks(t).is_empty())
                        })
                        .unwrap()
                    };
                    assert!(!s.level().is_loaded(target) && again(&mut s));
                });
            },
        );
    }

    /// Create's switch loads the chunk of its block, so it never reads it as none.
    #[test]
    fn a_switch_keeps_its_level_while_its_target_is_not_loaded() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::redstone::detectors::tests::a_switch_keeps_its_level_while_its_target_is_not_loaded",
            || {
                let name = "create:stockpile_switch[facing=north,level=3,target=wall]";
                let (mut s, world) = TestServer::with_create(&[(name, 0)], &[]);
                crate::glue::world::with_test_world(world, || {
                    let pos = [5, 64, 0];
                    s.place(pos, name);
                    let (_, info) = block_at(&s.level(), pos).unwrap();
                    let target =
                        observe::target_pos(pos, info.target.unwrap(), info.facing.unwrap());
                    s.unloaded.insert([target[0] >> 4, target[2] >> 4]);
                    assert!(!s.level().is_loaded(target));
                    let was = with_world(|w| {
                        let d = &mut w.dims[0].detectors;
                        d.placed(pos, true, target);
                        let s = d.switches.get_mut(&pos).unwrap();
                        (s.level, s.max, s.state, s.powered) = (150, 320, true, true);
                        d.take_checks(0);
                        s_of(d, pos)
                    })
                    .unwrap();
                    look(&mut s.level(), pos, 0);
                    let (now, again) = with_world(|w| {
                        let d = &mut w.dims[0].detectors;
                        let now = s_of(d, pos);
                        (now, (1..=100).any(|t| !d.take_checks(t).is_empty()))
                    })
                    .unwrap();
                    assert_eq!((now, again), (was, true));
                });
            },
        );
    }

    fn s_of(d: &create_engine::observe::Detectors, pos: [i32; 3]) -> (i32, i32, bool, bool) {
        let s = &d.switches[&pos];
        (s.level, s.max, s.state, s.powered)
    }

    #[test]
    fn a_switch_reads_the_height_of_an_elevator() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use create_engine::elevator::{ColumnKey, Elevator};
        const PULLEY: &str = "create:elevator_pulley[facing=north]";
        isolated_assembly(
            "glue::redstone::detectors::tests::a_switch_reads_the_height_of_an_elevator",
            || {
                let (mut s, world) = TestServer::with_create(&[(PULLEY, 0)], &[]);
                crate::glue::world::with_test_world(world, || {
                    let at = [0, 70, 0];
                    s.place(at, PULLEY);
                    let min = s.level().level.height(&s).map_or(-64, |h| h.0);
                    let read = |s: &mut TestServer| {
                        let (seen, watch) = switch_seen(&mut s.level(), at);
                        (seen.custom, watch)
                    };
                    assert_eq!(read(&mut s), (Some((min, 70, 70)), Watch::Lazy));
                    let column = ColumnKey {
                        x: 1,
                        z: 0,
                        side: Dir::West,
                    };
                    let e = Elevator::new(70, [0, 66, 0], 3, 20, column, 0, vec![], 384);
                    with_world(|w| w.dims[0].lifts.elevators.insert(at, e));
                    assert_eq!(read(&mut s), (Some((min, 67, 70)), Watch::Lazy));
                });
            },
        );
    }
}
