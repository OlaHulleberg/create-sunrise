//! Create's trains and minecart contraptions: tracks and their curves, stations, signals and
//! observers, the trains running between them over the railway graph (the engine's `trains`
//! and `network`), the train controls and their HUD (`train_controls`, `train_hud`), and cart
//! assemblers with the contraptions and couplings of minecarts (`cart`, `mounted`, `coupling`).
//!
//! - [`Trains`] (`railway`, `tracks`, `assembly`, `saved`): the railway's tick, the stations'
//!   assembly mode and assembly, the bogeys clicked onto their assembly track, the track item's
//!   placement, the curves and signal lights clients draw (both in the track blocks' own block
//!   entity data), and the railway's save with the level (`railway_data`).
//! - `station_screen`, `schedule_screen` (`gui`): the station's screens (`StationScreen`,
//!   `AssemblyScreen`: its name, assembly, the train's name) and the schedule's editor
//!   (`ScheduleScreen`), drawn as the mod's own screens.
//! - `conductor`: schedules handed to a mob on a carriage seat behind controls, or held by a
//!   station for the trains arriving there; `relocate`: moving a standing train with the
//!   wrench; `section_view`: the signal sections shown with a signal in hand.
//! - `structure_renderer`: carriages and cart contraptions as players see them, drawn by the
//!   client renderer of each level's `create:carriage_contraption` stand-in and of each cart's
//!   `create:contraption` rider: blocks, block entities, actors and a carriage's bogeys
//!   (`CarriageContraptionEntityRenderer`, `CarriageContraptionVisual`, `StandardBogeyVisual`,
//!   `ContraptionEntityRenderer`), a carriage from the train store `client` keeps and a cart from
//!   the pose its rider syncs.
//! - `riding`: carriage seats, a rider, player or mob, sitting on an item display stand-in the server keeps on
//!   the seat, and taken across a portal with the seat's part of the carriage
//!   (`Carriage.DimensionalCarriageEntity.dismountPlayer`).
//! - [`TrainControls`] (`controls`, `client`): clicks on carriages, driving by the controls'
//!   keys and the train HUD.
//! - [`Carts`] (`carts`, `coupling_draw`): cart assemblers acting on the carts that pass them,
//!   contraptions riding carts, their items, couplings (drawn by clients as Create's
//!   `CouplingRenderer` draws them), controller rails turned by the wrench, and their save with
//!   the world.
//! - `tracking`: which players hear how a train moves.
//! - `carriage_draw`: the couplings between carriages, drawn by clients
//!   (`CarriageCouplingRenderer`).
//! - `bogey`: a bogey placed on a track, its wheels and frame (`BogeyBlockEntityRenderer`).
//! - `track_preview`: the join a picked track would make, as the client shows it before the second
//!   click (`TrackPlacement.clientTick`, `TrackPlacementOverlay`).
//! - `station_draw`: a station's flag, its marker on the track and its assembly track
//!   (`StationRenderer`).
//! - `station_map`: a station's marker on a filled map (`StationMapData`, `StationMarker`), kept
//!   with the railway and drawn by clients through `map_decorations`.
//! - `actors`: the drills, saws, harvesters, ploughs, rollers, deployers and contacts a
//!   carriage carries, working where it is each tick and stalling their train.
//! - `horn`: the driver's horn through the train's first steam whistle (`TrainHUD`, `HonkPacket`).
//! - `doors`: carriages' sliding doors opening at stations by their door control.
//! - `portal`: a straight track placed beside a nether portal is joined to a track beside the portal
//!   in the other level (`TrackBlock.connectToPortal`), and removing one end removes the other
//!   (`TrackBlockEntity.remove`).
//! - `signal`: the wrench on a signal.
//! - `bogey_placed`: the wrench and a station's click on a placed bogey, and other mods' placed
//!   bogeys drawn by their styles' renderers.
//! - `bogeys`: other mods' bogey blocks and styles (`create::api::trains::bogeys`): what is
//!   registered, how a block resolves, and what a placed one selects for its carriage.
//! - `points`: other mods' edge points (`create::api::trains::points`), bound to the track as
//!   track observers and costing the route searches that cross them.
//! - `cargo`: what carriages' storage blocks hold, and portable storage interfaces on slow
//!   carriages connecting to the stationary ones at a station.
//!
//! Trains meeting on the track crash and derail (`Train.collideWithOtherTrains`, `crash`), standing
//! where they met until the wrench puts them back; a train hurts the grounded mobs it meets
//! (`handleDamageFromTrain`).
//!
//! Every schedule instruction and condition is offered and run. The package
//! instructions go to the stations whose postboxes (`GlobalPackagePort`, the packages'
//! `station_ports`) take the packages aboard or hold packages to fetch, and a train standing at
//! a station trades packages with its postboxes.
//!
//! Driving a train captures the movement bindings as Create's `ControlsHandler` does: while the
//! controls are held, `set_down(false)` on each movement mapping keeps it from moving the player,
//! and on release the still-held keys are handed back (`contraptions::controller::
//! sync_movement_capture`).

pub mod actors;
mod aloud;
mod arrival;
pub mod assembly;
pub(in crate::glue) mod bogey;
pub(crate) mod bogey_placed;
pub(crate) mod bogeys;
mod cargo;
mod carriage_draw;
pub(super) mod carts;
pub(super) mod changes;
mod client;
pub(crate) mod conductor;
pub(super) mod controls;
mod coupling_draw;
pub mod curve_pick;
pub(crate) mod curve_sections;
pub(crate) mod doors;
mod encoded;
pub(crate) mod fuel;
pub(crate) mod gui;
mod horn;
mod javas;
mod javas_trains;
pub(crate) mod left_over;
pub(crate) mod points;
pub(crate) mod portal;
mod portal_cubes;
pub(super) mod railway;
pub(super) mod railway_data;
mod relocate;
pub(crate) mod riding;
pub(crate) mod saved;
mod schedule_screen;
mod section_view;
mod signal;
mod station_draw;
pub(super) mod station_map;
mod station_screen;
pub(super) mod status;
mod structure;
mod structure_renderer;
pub(crate) use structure_renderer::for_each_cart;
#[cfg(test)]
pub(in crate::glue) mod test_server;
pub(crate) mod track_materials;
mod track_preview;
mod tracking;
pub(in crate::glue) mod tracks;
pub(crate) mod trades;
#[cfg(test)]
pub(in crate::glue) mod trades_tests;
pub use tracks::light_changed;

pub(crate) use actors::{
    carriage_kinds, carriage_switched, put_carriage_carried, take_carriage_carried,
};
#[cfg(test)]
pub(crate) use cargo::tick_interfaces;
pub(crate) use cargo::{carriage_of, key as cargo_key};
pub(crate) use railway::{railway_ready, remove_train};
pub(crate) use railway_data::mark_unsaved as mark_railway_unsaved;
#[cfg(test)]
pub(crate) use railway_data::take_unsaved as take_railway_unsaved;

#[cfg(test)]
pub(in crate::glue) use carts::register_attachments as register_riders;
pub(crate) use carts::{
    CART_INVENTORY, cart_blocks, cart_by_uuid, cart_item_accesses, cart_key_of, cart_lent,
    cart_rider, cart_states, cart_structure, cart_tanks, cart_uuid, is_cart_key, keep_cabins,
    lost_its_structure, put_cart_carried, set_cart_states, set_cart_storage, set_cart_tanks,
    take_cart_carried, with_cart_held, with_cart_storage,
};
pub use carts::{CONTRAPTION, Carts, assembler_mode, assembler_turn, set_assembler_mode};
pub(crate) use carts::{command_couple, couplings_of, uncouple};
pub(crate) use carts::{held_move, hold_stalled, rider_logged_out};
#[cfg(test)]
pub(in crate::glue) use client::tests as client_tests;
pub(crate) use client::{looked_at, standing as carriage_standing};
pub use controls::TrainControls;
pub(crate) use controls::{
    click_carriage, drivers, in_carriage_reach, send_click, wrench_carriage,
};
pub use railway::Trains;
pub(crate) use railway::{send_coming, set_carriage_states};
pub use riding::seats_of;
pub(crate) use signal::{client_state as client_signal_state, state as signal_state};
pub(crate) use structure::turned_state;
pub(crate) use structure_renderer::{carriage_anchor, cart_between, cart_facing, turn_carts};
pub(crate) use tracks::signal_state_of;

pub(crate) fn player_logged_out(host: &mut dyn ServerHost, player: u128) {
    changes::players_save(&*host, Some(player));
    left_over::player_leaves(&*host, player);
    trades::players_save(host, Some(player));
    schedule_screen::player_logged_out(player);
}

use super::states;
use crate::platform::{BlockState, Host, HostBlockStates, PlayerRef, ServerHost, Text};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// Whether the railway has been read into the world (the overworld's first tick does it): the
/// reads of the railway answer nothing before.
pub(crate) fn railway_loaded() -> bool {
    railway_data::loaded()
}

#[cfg(test)]
pub(in crate::glue) use railway_data::mark_loaded as railway_loaded_for_test;
#[cfg(test)]
pub(in crate::glue) use railway_data::tests::straight as test_train;

/// A test world has no attachment to read: its railway counts as loaded.
#[cfg(test)]
pub(crate) fn mark_railway_loaded() {
    railway_data::mark_loaded();
}

#[cfg(test)]
pub(crate) fn flush_railway(lv: &mut crate::glue::server::ServerLevel<'_>) {
    assert!(railway_data::flush(lv));
}

/// `TrainStatusDisplaySource`: the schedule status of the train at the station at `pos`
/// (None: `EMPTY_LINE`).
pub(crate) fn waiting_status(lv: &super::server::ServerLevel<'_>, pos: [i32; 3]) -> Option<String> {
    let dim = lv.dim;
    let id = assembly::present_train(dim, pos)?;
    let day_time = lv.level.day_time(&*lv.host).unwrap_or(0);
    super::world::with_world(|w| {
        let t = w.railway.trains.iter().find(|t| t.id == id)?;
        super::display::with_names(&*lv.host, |lang| {
            create_engine::display::train_status(
                t.schedule.as_ref(),
                &t.runtime,
                t.players,
                day_time,
                lang,
            )
        })
    })
    .flatten()
}

/// `ObservedTrainNameSource`: the name of the train the track observer at `pos` sees
/// (`TrackObserver.getCurrentTrain`), None (`EMPTY_LINE`) when none.
pub(crate) fn observed_train_name(
    lv: &super::server::ServerLevel<'_>,
    pos: [i32; 3],
) -> Option<String> {
    let dim = lv.dim;
    super::world::with_world(|w| {
        let r = &w.railway;
        let id = r
            .observers
            .get(&create_engine::network::Place { dim, pos })?
            .train?;
        let t = r.trains.iter().find(|t| t.id == id)?;
        // `Train.name`: an unnamed train is `train.unnamed`.
        Some(if t.name.is_empty() {
            super::display::with_names(&*lv.host, |lang| lang.get("create.train.unnamed"))
        } else {
            t.name.clone()
        })
    })
    .flatten()
}

/// How carriage `car` of train `train` stands on a client at `partial` into the frames after its
/// last tick.
pub(crate) fn carriage_frame(
    train: u32,
    car: usize,
    partial: f32,
) -> Option<create_engine::train_controls::Frame> {
    Some(client::carriage_now(train, car, partial)?.frame)
}

/// The block states carriages and cart contraptions carry, as the engine numbers them: Create's
/// by their engine id, any other by its place in this side's own palette (`1..`, below Create's
/// ids), so the engine's `([i32; 3], u32)` blocks keep every block a train takes.
#[derive(Default)]
struct Palette {
    states: Vec<BlockState>,
    ids: HashMap<BlockState, u32>,
}

thread_local! {
    static PALETTE: RefCell<Palette> = RefCell::new(Palette::default());
}

/// Items moved in or out of contraption storage `key` through an interface: when it is a
/// carriage's, its train's cargo is not idle (`IdleCargoCondition`).
pub fn cargo_moved(key: [i32; 3]) {
    if let Some(train) = cargo::train_of(key) {
        cargo::moved(train);
    }
}

/// The engine's number for `state` on this side.
pub fn car_id(state: BlockState) -> u32 {
    if let Some(id) = states::id(state) {
        return id;
    }
    PALETTE.with_borrow_mut(|p| {
        if let Some(&id) = p.ids.get(&state) {
            return id;
        }
        p.states.push(state);
        let id = p.states.len() as u32;
        p.ids.insert(state, id);
        id
    })
}

/// The blocks (offsets and state numbers, [`car_state`]) of carriage `car` of train `train`.
pub(crate) fn carriage_blocks(train: u32, car: usize) -> Option<Vec<([i32; 3], u32)>> {
    super::world::with_world(|w| {
        let t = w.railway.trains.iter().find(|t| t.id == train)?;
        t.cars.get(car).cloned()
    })
    .flatten()
}

/// The blocks (offsets and states) of the carriage kept under `key`.
pub(crate) fn carriage_states(key: [i32; 3]) -> Option<Vec<([i32; 3], BlockState)>> {
    let (train, car) = carriage_of(key)?;
    let blocks = carriage_blocks(train, car)?;
    Some(
        blocks
            .into_iter()
            .filter_map(|(o, s)| Some((o, car_state(s)?)))
            .collect(),
    )
}

/// `ConditionContext::blocks` and `StartContext::blocks` of train `train`.
pub(crate) fn carried_blocks(
    cargo: crate::api::trains::schedule::Cargo<'_>,
    train: u32,
    block: &str,
) -> Vec<crate::api::trains::schedule::CarriedBlock> {
    use crate::api::trains::schedule::CarriedBlock;
    cargo.read(|host| {
        let host: &dyn Host = &*host;
        let Some(wanted) = host.block_key(block) else {
            return Vec::new();
        };
        let found: Vec<(usize, [i32; 3], BlockState)> = super::world::with_world(|w| {
            let t = w.railway.trains.iter().find(|t| t.id == train)?;
            let cars = t.cars.iter().enumerate();
            Some(
                cars.flat_map(|(c, blocks)| blocks.iter().map(move |&(at, s)| (c, at, s)))
                    .filter_map(|(c, at, s)| Some((c, at, car_state(s)?)))
                    .filter(|(_, _, s)| s.block() == wanted)
                    .collect(),
            )
        })
        .flatten()
        .unwrap_or_default();
        // The form this port keeps its own blocks in is no addon's to read.
        let own = block.starts_with("create:");
        let data = |carriage, local| {
            let key = cargo_key(train, carriage);
            crate::glue::contraptions::actors::carried_data(host, 0, key, local)
        };
        let block = |(carriage, local, state)| CarriedBlock {
            carriage,
            local,
            state,
            data: (!own).then(|| data(carriage, local)).flatten(),
        };
        found.into_iter().map(block).collect()
    })
}

/// `ConditionContext::items` and `StartContext::items` of train `train`.
pub(crate) fn carried_stacks(
    cargo: crate::api::trains::schedule::Cargo<'_>,
    train: u32,
) -> Vec<crate::platform::ItemStack> {
    cargo.read(|host| cargo::stacks(host, 0, train, cargo.cars))
}

/// `ConditionContext::fluids` and `StartContext::fluids` of train `train`.
pub(crate) fn carried_fluids(
    cargo: crate::api::trains::schedule::Cargo<'_>,
    train: u32,
) -> Vec<crate::platform::FluidStack> {
    let fluids = cargo::fluids(0, train, cargo.cars);
    cargo.read(|host| {
        let stack = |(f, n)| crate::glue::fluids::handler::stack_of(&*host, f, n);
        fluids.into_iter().filter_map(stack).collect()
    })
}

/// The state numbered `id` on this side.
pub fn car_state(id: u32) -> Option<BlockState> {
    if id >= states::FIRST {
        return states::state(id);
    }
    let i = id.checked_sub(1)? as usize;
    PALETTE.with_borrow(|p| p.states.get(i).copied())
}

/// The state numbered `id` as `/setblock` writes it (`minecraft:oak_stairs[facing=east]`).
pub fn car_text(host: &dyn Host, id: u32) -> Option<String> {
    host.block_state_string(car_state(id)?)
}

/// The number of the state `text` names, as saved.
pub fn car_of_text(host: &dyn Host, text: &str) -> Option<u32> {
    host.block_state_id(text).map(car_id)
}

/// The block of `state` and its properties, `("create:controls", [("facing", "north")])`.
pub fn state_parts(host: &dyn Host, state: BlockState) -> Option<(String, Vec<(String, String)>)> {
    let text = host.block_state_string(state)?;
    let (name, props) = states::split(&text);
    Some((
        name.to_owned(),
        props
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
    ))
}

/// `Contraption.removeBlocksFromWorld` for carriage or cart cells at world positions: brittle
/// blocks first, each cleared to `air` or its water with `KNOWN_SHAPE | SUPPRESS_DROPS | MOVE_BY_PISTON` so
/// paired blocks (doors, beds) do not cascade-remove their partner before it is cleared; a
/// tank over a cleared cell reads its boiler's heat again (`markAndNotifyBlock`'s shape update).
/// The cells in `standing` are left alone and count as refused. Returns the positions whose
/// writes were refused.
pub(super) fn remove_car_cells(
    lv: &mut super::server::ServerLevel<'_>,
    cells: &[([i32; 3], u32)],
    air: BlockState,
    standing: &HashSet<[i32; 3]>,
    context: &str,
) -> HashSet<[i32; 3]> {
    let brittle: Vec<bool> = cells
        .iter()
        .map(|&(_, s)| {
            let Some(st) = car_state(s) else {
                return false;
            };
            let Some((name, props)) = state_parts(&*lv.host, st) else {
                return false;
            };
            crate::glue::contraptions::brittle(&*lv.host, st, &name, &props)
        })
        .collect();
    let flags = super::server::update_all()
        | crate::platform::BlockUpdateFlags::KNOWN_SHAPE
        | crate::platform::BlockUpdateFlags::SUPPRESS_DROPS
        | crate::platform::BlockUpdateFlags::MOVE_BY_PISTON;
    let dim = lv.dim;
    let refused = crate::glue::contraptions::remove_cells_with(
        cells,
        &brittle,
        standing,
        |p| {
            let left = crate::glue::contraptions::emptied_at(lv, p, air);
            let cleared = lv.set_state(p, left, flags);
            if cleared {
                super::persist::mark_pos_unsaved(dim, p);
            }
            cleared
        },
        |p| crate::create_log!("[create] refused removing block at {p:?} during {context}"),
    );
    let taken: Vec<[i32; 3]> = cells
        .iter()
        .map(|&(p, _)| p)
        .filter(|p| !refused.contains(p))
        .collect();
    crate::glue::contraptions::log::touch(dim, taken.iter().copied());
    crate::glue::chain_drives::cells_taken(lv, taken.iter().copied());
    crate::glue::fluids::pipes::cells_taken_under_tanks(lv, taken);
    refused
}

/// Property `key` of `state`.
pub fn property(host: &dyn Host, state: BlockState, key: &str) -> Option<String> {
    state
        .property(&host.block_states(), key)
        .ok()
        .flatten()
        .map(str::to_owned)
}

/// `state` with `props` changed; None when it has no such property or value.
pub fn with_props(
    host: &dyn Host,
    state: BlockState,
    props: &[(&str, &str)],
) -> Option<BlockState> {
    let facts = host.block_states();
    props
        .iter()
        .try_fold(state, |s, (k, v)| s.with(&facts, k, v).ok())
}

/// The default state of block `name` (`minecraft:air`).
pub fn default_state(host: &dyn Host, name: &str) -> Option<BlockState> {
    host.block_state_id(name)
}

/// Tells `player` `line` on their action bar.
pub fn action_bar(host: &mut dyn ServerHost, player: PlayerRef, line: Text) {
    let _ = player.action_bar(host, line);
}

/// A fresh random salt for durable train keys, independent of the world's seed (the engine
/// itself draws no randomness).
pub(crate) fn fresh_train_key_salt() -> u64 {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let mut h = RandomState::new().build_hasher();
    h.write_u32(std::process::id());
    let salt = h.finish();
    if salt == 0 {
        0x9E37_79B9_7F4A_7C15
    } else {
        salt
    }
}

/// Whether they are a spectator or in creative.
pub fn player_mode(host: &dyn Host, player: PlayerRef) -> (bool, bool) {
    (
        player.is_spectator(host).unwrap_or(false),
        player.is_creative(host).unwrap_or(false),
    )
}

#[cfg(test)]
mod key_salt_tests {
    #[test]
    fn train_key_salts_are_fresh_and_nonzero() {
        let a = super::fresh_train_key_salt();
        let b = super::fresh_train_key_salt();
        assert_ne!(a, 0);
        assert_ne!(b, 0);
        assert_ne!(a, b);
    }
}
