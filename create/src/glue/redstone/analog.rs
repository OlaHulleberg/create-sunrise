//! What comparators read of Create's blocks (`hasAnalogOutputSignal`, `getAnalogOutputSignal`),
//! as each block's class computes it.
//!
//! The game asks from inside its update, where only the block's own state may be read: a block
//! whose output is in the engine's state (a tank, a gauge, a burner's heat) answers from it at
//! once; one whose output is its item slots (a vault, a depot, a basin, a toolbox) answers from
//! the level last read of its slots, read again when its contents change (before the game tells
//! its comparators) and after each level tick for the blocks marked (`analog_touched`), when the
//! comparators beside them are told (`Comparators`, last in the level tick).
//!
//! Packagers, repackagers, redstone requesters, frogports and postboxes keep their packages
//! typed: their output is the packages port's.

use super::detectors::slot_stack;
use super::info;
use super::parts::dim_of;
use crate::glue::config;
use crate::glue::logistics::items::max_stack;
use crate::glue::server::ServerLevel;
use crate::glue::states;
use crate::glue::subsystem::Subsystem;
use crate::glue::world::{try_with_world, with_world};
use crate::platform::{
    AnalogOutputEvent, BlockPart, ContentsChangedEvent, HasAnalogOutputEvent, LevelHost, Registrar,
    ServerHost,
};
use create_engine::Block;
use create_engine::comparator as cmp;
use create_engine::network::Place;
use create_engine::parts::StateInfo;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// Whether the packages port answers for `b`.
fn packaged(b: Block) -> bool {
    matches!(
        b,
        Block::Packager | Block::Repackager | Block::RedstoneRequester | Block::PackageFrogport
    ) || create_engine::dye::is_postbox(b)
}

pub(super) fn register(r: &mut dyn Registrar) {
    for &block in Block::ALL.iter() {
        if cmp::has_analog_output(block) && !packaged(block) {
            states::block_part(r, block, AnalogBlock);
        }
        if create_engine::world::keeps_state(block) {
            states::block_part(r, block, ContentsBlock);
        }
    }
}

/// A slot's count and its stack's max stack size.
type SlotLevel = Option<(u32, u32)>;
type Slots = Vec<SlotLevel>;

thread_local! {
    /// The level last read of each slot block's items, by level and position.
    static LEVELS: RefCell<HashMap<(usize, [i32; 3]), u8>> = RefCell::new(HashMap::new());
    /// The slots last read of each vault block.
    static VAULTS: RefCell<HashMap<(usize, [i32; 3]), Slots>> =
        RefCell::new(HashMap::new());
    /// Blocks asked for before their slots were read, and blocks whose contents changed: read
    /// (and their detectors told) after the level's tick.
    static TOUCHED: RefCell<Vec<(usize, [i32; 3])>> = const { RefCell::new(Vec::new()) };
}

/// Forgets every reading (the world closed).
pub(super) fn forget() {
    LEVELS.with_borrow_mut(HashMap::clear);
    VAULTS.with_borrow_mut(HashMap::clear);
    TOUCHED.with_borrow_mut(Vec::clear);
}

/// The block at `pos` of level `dim` may read differently to comparators: looked at after the
/// level's tick.
pub fn analog_touched(dim: usize, pos: [i32; 3]) {
    if try_with_world(|_| ()).is_some() {
        with_world(|w| w.dims[dim].analog_checks.push(pos));
    } else {
        TOUCHED.with_borrow_mut(|t| t.push((dim, pos)));
    }
}

/// What the block's own state gives, read without its slots.
enum Typed {
    Level(i32),
    /// Its slots: read with the host.
    Slots,
}

/// The output of `block` at `pos` that the engine's state gives (`Typed::Slots`: its slots').
fn typed(dim: usize, pos: [i32; 3], block: Block, info: &StateInfo) -> Option<Typed> {
    if !cmp::has_analog_output(block) || packaged(block) {
        return None;
    }
    try_with_world(|w| {
        let d = &w.dims[dim];
        match block {
            Block::FluidTank => Typed::Level(d.tanks.get(pos).map_or(0, |(_, m)| {
                cmp::fluid_tank(m.tank.amount, m.capacity(d.tanks.a_block))
            })),
            // A creative tank reads full of its fluid, or empty.
            Block::CreativeFluidTank => {
                let full = d.plumbing.creative_fluid(pos).flatten().is_some();
                let cap = d.tanks.a_block;
                Typed::Level(cmp::fluid_tank(if full { cap } else { 0 }, cap))
            }
            Block::Spout => Typed::Level(cmp::smart_tank(
                d.spouts.get(&pos).and_then(|s| s.fluid).map_or(0, |f| f.1),
                create_engine::spout::CAPACITY,
            )),
            Block::ItemDrain => Typed::Level(cmp::smart_tank(
                d.drains.get(&pos).and_then(|s| s.fluid).map_or(0, |f| f.1),
                create_engine::drain::CAPACITY,
            )),
            Block::CopperBacktank | Block::NetheriteBacktank => Typed::Level(
                d.backtanks
                    .get(&pos)
                    .map_or(0, |t| t.comparator(&config::rules())),
            ),
            Block::Speedometer | Block::Stressometer => Typed::Level(
                d.gauges
                    .get(&pos)
                    .map_or(0, |g| create_engine::gauge::analog_output(g.shown.dial)),
            ),
            Block::SequencedGearshift => Typed::Level(i32::from(info.sequence)),
            Block::BlazeBurner => Typed::Level(info.heat.map_or(0, cmp::blaze_burner)),
            Block::LitBlazeBurner => Typed::Level(cmp::lit_blaze_burner(info.soul)),
            Block::TrackSignal => Typed::Level(cmp::full(
                w.railway.lights.get(&Place { dim, pos })
                    == Some(&create_engine::trains::SignalState::Red),
            )),
            // `StationBlock.getAnalogOutputSignal`: `trainPresent`.
            Block::TrackStation => Typed::Level(cmp::full(
                w.railway.present_train(Place { dim, pos }).is_some(),
            )),
            // `LecternControllerBlock.getAnalogOutputSignal`: always 15.
            Block::LecternController => Typed::Level(15),
            // `ControllerRailBlock.getAnalogOutputSignal`: its power.
            Block::ControllerRail => Typed::Level(i32::from(info.power)),
            // `PortableStorageInterfaceBlock`: 15 while connected.
            Block::PortableStorageInterface | Block::PortableFluidInterface => Typed::Level(
                cmp::full(d.psis.get(&pos).is_some_and(|s| s.is_connected())),
            ),
            _ => Typed::Slots,
        }
    })
}

/// The output of a vault of `blocks`. Those `again` picks have their slots read by `read`; the
/// others as they were last: reading a slot copies all its item holds.
fn vault_level(
    dim: usize,
    blocks: &[[i32; 3]],
    mut again: impl FnMut([i32; 3]) -> bool,
    read: impl Fn([i32; 3]) -> Slots,
) -> i32 {
    for &p in blocks {
        if again(p) || !VAULTS.with_borrow(|v| v.contains_key(&(dim, p))) {
            let slots = read(p);
            VAULTS.with_borrow_mut(|v| v.insert((dim, p), slots));
        }
    }
    VAULTS.with_borrow(|v| {
        let slots = blocks.iter().filter_map(|p| v.get(&(dim, *p)));
        cmp::inventory(slots.flatten().copied(), 64)
    })
}

/// The output of the slot block `block` at `pos`, from its slots; `again`: [`vault_level`].
fn slots_level(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    block: Block,
    again: impl FnMut([i32; 3]) -> bool,
) -> i32 {
    let dim = lv.dim;
    let read = |lv: &ServerLevel<'_>, pos, range: std::ops::Range<usize>| -> Slots {
        range
            .map(|i| slot_stack(lv, pos, i as u32).map(|s| (s.count(), max_stack(&*lv.host, &s))))
            .collect()
    };
    // `calcRedstoneFromInventory` over the slots `range`, 64 to a slot.
    let inventory = |lv: &ServerLevel<'_>, range| cmp::inventory(read(lv, pos, range), 64);
    // `DepotBehaviour.getPresentStackSize`: the held stack and the outputs.
    let present = |lv: &ServerLevel<'_>| -> u32 {
        (0..create_engine::depot::SLOTS as u32)
            .filter_map(|i| slot_stack(lv, pos, i))
            .map(|s| s.count())
            .sum()
    };
    match block {
        Block::ItemVault => {
            let blocks = try_with_world(|w| w.dims[dim].vaults.inventory(pos))
                .flatten()
                .unwrap_or_else(|| vec![pos]);
            vault_level(dim, &blocks, again, |p| {
                read(lv, p, 0..create_engine::vault::SLOTS)
            })
        }
        Block::WeightedEjector => {
            let max = try_with_world(|w| {
                w.dims[dim]
                    .ejectors
                    .get(&pos)
                    .map(|e| u32::from(e.max_stack))
            })
            .flatten()
            .unwrap_or(0);
            cmp::depot(present(lv), max)
        }
        // A depot: its items over the held stack's max stack size, 64 when it holds none.
        Block::Depot => {
            let held = slot_stack(lv, pos, 0).map_or(64, |s| max_stack(&*lv.host, &s));
            cmp::depot(present(lv), held)
        }
        Block::Basin => inventory(lv, create_engine::basin::INPUTS),
        b if create_engine::dye::is_toolbox(b) => inventory(lv, 0..create_engine::toolbox::STORED),
        _ => 0,
    }
}

/// The output of the Create block at `pos` of `lv` that has one, as its class computes it,
/// reading its slots (`again`: [`vault_level`]); None for any other block.
pub(in crate::glue) fn analog_level(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    again: impl FnMut([i32; 3]) -> bool,
) -> Option<i32> {
    let (block, info) = super::block_at(lv, pos)?;
    match typed(lv.dim, pos, block, &info)? {
        Typed::Level(l) => Some(l),
        Typed::Slots => {
            let level = slots_level(lv, pos, block, again).clamp(0, 15) as u8;
            LEVELS.with_borrow_mut(|m| m.insert((lv.dim, pos), level));
            Some(i32::from(level))
        }
    }
}

struct AnalogBlock;

#[crate::platform::sunrise_part]
impl BlockPart for AnalogBlock {
    fn has_analog_output(&self, _level: &dyn LevelHost, event: &mut HasAnalogOutputEvent) {
        if states::id(event.state).is_some() {
            event.output = true;
        }
    }

    /// `getAnalogOutputSignal`: no Create block reads differently by side.
    fn analog_output(
        &self,
        _level: &mut dyn crate::platform::LevelRandomHost,
        event: &mut AnalogOutputEvent,
    ) {
        let Some((block, info)) = states::id(event.state).and_then(info) else {
            return;
        };
        let Some(dim) = dim_of(event.dimension.key().id()) else {
            return;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        match typed(dim, pos, block, &info) {
            Some(Typed::Level(l)) => event.output = l,
            Some(Typed::Slots) => match LEVELS.with_borrow(|m| m.get(&(dim, pos)).copied()) {
                Some(l) => event.output = i32::from(l),
                None => {
                    // Not read yet: read after the tick, its comparators told then.
                    event.output = 0;
                    TOUCHED.with_borrow_mut(|t| t.push((dim, pos)));
                }
            },
            None => {}
        }
    }
}

/// A Create block's contents changed (`setChanged`), before the game tells its comparators:
/// its level is read again now; smart observers and threshold switches watching it look again,
/// and a vault's other blocks' comparators read the whole vault again
/// (`ItemVaultBlockEntity.updateComparators`), after the tick.
struct ContentsBlock;

#[crate::platform::sunrise_part]
impl BlockPart for ContentsBlock {
    fn contents_changed(&self, host: &mut dyn ServerHost, event: &mut ContentsChangedEvent) {
        let Some((block, _)) = states::id(event.state).and_then(info) else {
            return;
        };
        let Some(dimension) = event.level.dimension().id(&*host).map(str::to_owned) else {
            return;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        let Some(mut lv) = ServerLevel::new(host, &dimension) else {
            return;
        };
        let dim = lv.dim;
        TOUCHED.with_borrow_mut(|t| t.push((dim, pos)));
        if cmp::has_analog_output(block) && !packaged(block) {
            analog_level(&mut lv, pos, |p| p == pos);
        }
    }
}

/// The blocks touched since the last tick: the detectors watching them look again, their slots
/// are read after the tick.
pub(super) fn take_touched(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    if TOUCHED.with_borrow(Vec::is_empty) {
        return;
    }
    let mine: Vec<[i32; 3]> = TOUCHED.with_borrow_mut(|t| {
        let (mine, rest): (Vec<_>, Vec<_>) =
            std::mem::take(t).into_iter().partition(|e| e.0 == dim);
        *t = rest;
        mine.into_iter().map(|e| e.1).collect()
    });
    with_world(|w| {
        for pos in mine {
            w.detectors_contents_changed(dim, pos);
            w.dims[dim].analog_checks.push(pos);
        }
    });
}

/// A block of `dim` changed: its slots' level is read again when asked.
pub(super) fn block_changed(dim: usize, pos: [i32; 3]) {
    LEVELS.with_borrow_mut(|m| m.remove(&(dim, pos)));
    VAULTS.with_borrow_mut(|m| m.remove(&(dim, pos)));
}

/// A column left: its readings go.
pub(super) fn column_unloaded(dim: usize, chunk: [i32; 2]) {
    let stays = |(d, p): &(usize, [i32; 3])| *d != dim || [p[0] >> 4, p[2] >> 4] != chunk;
    LEVELS.with_borrow_mut(|m| m.retain(|at, _| stays(at)));
    VAULTS.with_borrow_mut(|m| m.retain(|at, _| stays(at)));
}

/// Comparators, last in a level's tick.
pub struct Comparators;

impl Subsystem for Comparators {
    /// After a level's tick: the blocks whose comparator output may have changed are read again
    /// and comparators beside them told (`updateNeighbourForOutputSignal`); fluid blocks only
    /// when it moved. Nothing runs while no block changed.
    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        tick_comparators(lv);
    }
}

fn tick_comparators(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let Some(blocks) = with_world(|w| {
        if w.dims[dim].analog_checks.is_empty() {
            return None;
        }
        let checks = std::mem::take(&mut w.dims[dim].analog_checks);
        let mut all: Vec<[i32; 3]> = checks
            .into_iter()
            .flat_map(|p| w.analog_unit(dim, p))
            .collect();
        all.sort_unstable();
        all.dedup();
        Some(all)
    })
    .flatten() else {
        return;
    };
    let mut read = HashSet::new();
    for pos in blocks {
        if !lv.is_loaded(pos) {
            continue;
        }
        let Some(level) = analog_level(lv, pos, |p| read.insert(p)) else {
            continue;
        };
        let level = level.clamp(0, 15) as u8;
        let state = lv.block(pos);
        let tell = with_world(|w| {
            let fluid = w.table.get(state).is_some_and(|(b, _)| {
                matches!(b, Block::FluidTank | Block::Spout | Block::ItemDrain)
            });
            !fluid || w.dims[dim].analog_levels.insert(pos, level) != Some(level)
        })
        .unwrap_or(false);
        if tell {
            lv.update_output_signal(pos);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::world::with_test_world;
    use create_engine::trains::{Bogey, CarriageShape, Train, TrainOnTrack};
    use create_engine::world::{CreateWorld, StateTable};

    fn train_at(station: Place) -> TrainOnTrack {
        TrainOnTrack::new(
            1,
            Train {
                paces: Default::default(),
                points: Vec::new(),
                bogeys: vec![Bogey::SMALL],
                carriages: vec![CarriageShape {
                    first: 0,
                    two: false,
                    bogey_spacing: 0,
                }],
                spacing: Vec::new(),
                double_ended: false,
                speed: 0.0,
                nav: None,
                announce: Default::default(),
                status: Default::default(),
                at_station: Some(station),
                manual: None,
                throttle: 1.0,
                reserved: Vec::new(),
                placed: Vec::new(),
                bound: true,
                stalled: false,
                speed_before_stall: None,
                waiting: false,
                derailed: false,
                crashed: false,
                fuel: Default::default(),
                backwards: false,
                ran_red: false,
                presence: Vec::new(),
            },
        )
    }

    #[test]
    fn a_vault_reads_the_slots_of_changed_blocks_and_after_a_tick_each_once() {
        use std::cell::Cell;
        let blocks: Vec<[i32; 3]> = (0..81).map(|x| [x, 64, 0]).collect();
        let (reads, count) = (Cell::new(0), Cell::new(0));
        let level = |again: &mut dyn FnMut([i32; 3]) -> bool| {
            let level = vault_level(0, &blocks, again, |_| {
                reads.set(reads.get() + 1);
                vec![(count.get() > 0).then(|| (count.get(), 64)); 20]
            });
            (level, reads.take())
        };
        assert_eq!(level(&mut |_| false), (0, 81));
        count.set(64);
        assert_eq!(level(&mut |p| p == blocks[3]), (1, 1));
        let mut read = HashSet::new();
        assert_eq!(level(&mut |p| read.insert(p)), (15, 81));
        assert_eq!(level(&mut |p| read.insert(p)), (15, 0));
        column_unloaded(0, [0, 0]);
        assert_eq!(level(&mut |_| false), (15, 16));
        block_changed(0, blocks[5]);
        assert_eq!(level(&mut |_| false), (15, 1));
        forget();
        assert_eq!(level(&mut |_| false), (15, 81));
    }

    #[test]
    fn a_station_in_the_nether_reads_fifteen_with_a_train_present() {
        let table = StateTable::new(
            0,
            std::iter::empty::<(&str, std::iter::Empty<(&str, &str)>)>(),
        );
        let mut world = CreateWorld::new(table);
        let station = Place {
            dim: 1,
            pos: [3, 64, 1],
        };
        world.railway.trains.push(train_at(station));
        with_test_world(world, || {
            let read = |dim, pos| match typed(dim, pos, Block::TrackStation, &StateInfo::default())
            {
                Some(Typed::Level(l)) => l,
                _ => panic!("a station's output is its level"),
            };
            assert_eq!(read(1, station.pos), 15);
            assert_eq!(read(0, station.pos), 0);
            assert_eq!(read(1, [4, 64, 1]), 0);
        });
    }

    #[test]
    fn an_addon_fuel_interface_reads_fifteen_while_connected() {
        use crate::glue::contraptions::mounted_fluids::fixture::{self, IFACE_NORTH};
        use crate::glue::world::with_test_world;

        fixture::with_server(
            "glue::redstone::analog::tests::an_addon_fuel_interface_reads_fifteen_while_connected",
            |mut s, world| {
                with_test_world(world, || {
                    let pos = [9, 64, 9];
                    s.place(pos, IFACE_NORTH);
                    let mut lv = s.level();
                    assert_eq!(analog_level(&mut lv, pos, |_| false), Some(0));
                    let mut st = create_engine::psi::Stationary::default();
                    st.start_transferring_to([1, 2, 3], 1.0);
                    with_world(|w| w.dims[0].psis.insert(pos, st));
                    assert_eq!(analog_level(&mut lv, pos, |_| false), Some(15));
                });
            },
        );
    }
}
