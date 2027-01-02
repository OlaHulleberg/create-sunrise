//! A station (`StationBlock`, `StationBlockEntity`): a click opens its screen
//! (`station_screen`), from which it enters assembly mode (`enterAssemblyMode`, taking apart a
//! train standing at it), assembles the bogeys along its track into a train (`assemble`) and
//! leaves assembly mode (`exitAssemblyMode`). In assembly mode, a click on its track places
//! bogeys (`trackClicked`).

use super::super::server::{ServerLevel, update_all};
use super::super::states;
use super::super::world::with_world;
use super::changes::{self, Landing};
use super::railway::{railway_ready, send_train_clear, send_trains};
use super::structure::{found_carrying, turned_state};
use crate::glue::config;
use crate::glue::contraptions::{Exception, bearings::cells_of, exception, gather_with_windmills};
use crate::glue::logistics::{self, items};
use crate::glue::names::Named as _;
use crate::platform::{
    BlockClick, BlockPart, BlockState, HostBlockStates, InteractionResult, PlayerRef, ServerHost,
    Text, UseItemOnEvent, UseWithoutItemEvent,
};
use create_engine::Block;
use create_engine::block_use;
use create_engine::kept::column;
use create_engine::kinetics::{Axis, Dir};
use create_engine::network::Place;
use create_engine::schedule::{Runtime, Schedule};
use create_engine::track::TrackShape;
use create_engine::trains::{
    AssemblyError, BogeySize, Layout, Status, Structure, Train, TrainOnTrack, layout_spaced,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// The station block's part: its click.
pub struct Station;

/// `StationBlock.useItemOn` on the client: its answer, which is the same for any click it takes.
fn predict_station(
    host: &mut dyn crate::platform::ClientHost,
    click: &BlockClick<'_>,
) -> Option<InteractionResult> {
    let player = host.player(click.player)?;
    let held = click.stack.map(|s| s.item().name(&*host));
    block_use::station(
        crate::glue::items::sneaking(&*host, player),
        crate::glue::items::wrench::engine_held(held.as_deref()),
    )
    .map(crate::glue::click_result)
}

/// `StationBlock.useItemOn`: sneaking, or with a wrench in hand, the click is not the station's;
/// a filled map toggles the station's marker on it and answers `SUCCESS`, or `FAIL` when the
/// station is off the map; else its screen opens.
pub(in crate::glue) fn click_station(
    host: &mut dyn ServerHost,
    click: &BlockClick<'_>,
) -> Option<InteractionResult> {
    let player = crate::glue::clicker(&*host, click)?;
    let fake = crate::glue::is_fake(&*host, player);
    let held = click.stack.map(|s| s.item().name(&*host));
    block_use::station(
        crate::glue::items::sneaking(&*host, player),
        crate::glue::items::wrench::engine_held(held.as_deref()),
    )?;
    let dimension = click.dimension.key().id().to_owned();
    if let Some(id) = held {
        if id == "minecraft:filled_map" {
            let mut lv = ServerLevel::new(host, &dimension)?;
            let toggled = click
                .stack
                .is_some_and(|stack| super::station_map::toggle(&mut lv, click.pos, stack));
            return Some(if toggled {
                InteractionResult::SuccessServer
            } else {
                InteractionResult::Fail
            });
        }
        // `PackagePortTargetSelectionHandler.onUse`: a postbox chooses the station (its client
        // drew the choice), nothing opens.
        if !fake && id.starts_with("create:") && id.ends_with("_postbox") {
            let mut lv = ServerLevel::new(host, &dimension)?;
            crate::glue::packages::choose_station(&mut lv, player, click.pos);
            return Some(InteractionResult::SuccessServer);
        }
    }
    let mut lv = ServerLevel::new(host, &dimension)?;
    // A schedule the station holds comes back to the player first.
    let dim = lv.dim;
    if let Some(held) = items::slot(&lv, click.pos, 0) {
        if items::set_slot(&mut lv, click.pos, 0, None) {
            with_world(|w| w.depot_put(dim, click.pos, None));
            super::conductor::give_back(lv.host, player, held);
        }
        return Some(InteractionResult::SuccessServer);
    }
    if !fake {
        super::station_screen::open(&mut lv, player, click.pos);
    }
    Some(InteractionResult::SuccessServer)
}

#[crate::platform::sunrise_part]
impl BlockPart for Station {
    fn use_item_on(
        &self,
        host: crate::platform::HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        match host {
            crate::platform::HostSide::Server(host) => click_station(host, event.click),
            crate::platform::HostSide::Client(host) => predict_station(host, event.click),
        }
    }

    fn use_without_item(
        &self,
        host: crate::platform::HostSide<'_>,
        event: &mut UseWithoutItemEvent<'_>,
    ) -> Option<InteractionResult> {
        match host {
            crate::platform::HostSide::Server(host) => click_station(host, event.click),
            crate::platform::HostSide::Client(host) => predict_station(host, event.click),
        }
    }

    /// `StationBlock.updateEntityAfterFallOn`: `SharedDepotBlockMethods.onLanded`.
    fn item_after_vertical_collision(
        &self,
        host: crate::platform::HostSide,
        event: &mut crate::platform::ItemAfterVerticalCollisionEvent<'_>,
    ) -> crate::platform::Flow {
        let crate::platform::HostSide::Server(host) = host else {
            return crate::platform::Flow::Continue;
        };
        if event.client {
            return crate::platform::Flow::Continue;
        }
        if let Some(mut lv) = ServerLevel::new(host, event.dimension) {
            lv.land(event, logistics::item_landed);
        }
        crate::platform::Flow::Continue
    }

    fn contents_changed(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        event: &mut crate::platform::ContentsChangedEvent,
    ) {
        if event.observer.is_some() {
            return;
        }
        let Some(dimension) = event.level.dimension().id(&*host).map(str::to_owned) else {
            return;
        };
        if let Some(lv) = ServerLevel::new(host, &dimension) {
            let pos = [event.pos.x, event.pos.y, event.pos.z];
            logistics::contents_changed(&lv, pos);
            super::conductor::slot_changed(&lv, pos);
        }
    }
}

/// The station at `pos`, if it holds nothing, takes `schedule`.
pub(super) fn station_takes(lv: &mut ServerLevel<'_>, pos: [i32; 3], schedule: &Schedule) -> bool {
    let place = Place { dim: lv.dim, pos };
    if with_world(|w| w.railway.stations.contains_key(&place)) != Some(true)
        || items::entity(lv, pos).is_none()
        || !logistics::depot::depot_is_empty(lv, pos)
    {
        return false;
    }
    let Some(stack) = super::conductor::schedule_stack(&*lv.host, schedule) else {
        return false;
    };
    let took = items::set_slot(lv, pos, 0, Some(stack));
    if took {
        let held = create_engine::depot::Held::new(items::random_angle(lv, pos), false);
        with_world(|w| w.depot_put(lv.dim, pos, Some(held)));
    }
    took
}

/// The size of the bogey whose state is engine id `state`, if it is one.
fn bogey_size(state: u32) -> Option<BogeySize> {
    super::bogey::size(with_world(|w| w.table.get(state).map(|(b, _)| b)).flatten()?)
}

/// Why a station last failed to assemble (`lastException`, `failedCarriageIndex`), shown on
/// its assembly screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    /// The message's lang key and its arguments, followed by the name of `block` if it has one.
    pub key: String,
    pub args: Vec<String>,
    pub block: Option<String>,
    /// The carriage, -1 for none.
    pub carriage: i32,
}

thread_local! {
    /// Each station's last failure, by level and position.
    static FAILURES: RefCell<HashMap<(usize, [i32; 3]), Failure>> = RefCell::new(HashMap::new());
}

/// The world closed.
pub fn forget() {
    FAILURES.with_borrow_mut(HashMap::clear);
}

/// The station's last failure.
pub fn failure(dim: usize, pos: [i32; 3]) -> Option<Failure> {
    FAILURES.with_borrow(|f| f.get(&(dim, pos)).cloned())
}

/// `exception`: the station keeps why it failed (`create.train_assembly.*`); `carriage` is the one
/// whose structure was looked at last, from 1.
fn assembly_failed(lv: &ServerLevel<'_>, pos: [i32; 3], e: AssemblyError, carriage: i32) {
    let failure = Failure {
        key: format!("create.train_assembly.{}", e.key()),
        args: e.args(),
        block: None,
        carriage: if e.names_carriage() { carriage } else { -1 },
    };
    let dim = lv.dim;
    FAILURES.with_borrow_mut(|f| f.insert((dim, pos), failure));
}

/// `exception` with the carriage whose structure was refused.
fn carriage_refused(lv: &ServerLevel<'_>, pos: [i32; 3], e: Exception, carriage: i32) {
    let failure = Failure {
        key: format!("create.gui.assembly.exception.{}", e.key),
        args: e.args,
        block: e.block,
        carriage,
    };
    let dim = lv.dim;
    FAILURES.with_borrow_mut(|f| f.insert((dim, pos), failure));
}

pub(super) fn clear_failure(dim: usize, pos: [i32; 3]) {
    FAILURES.with_borrow_mut(|f| f.remove(&(dim, pos)));
}

/// The track a station targets, its shape, and the way it picked along it
/// (`getAssemblyDirection`: the axis times the step) when it picked one; only straight track
/// along x or z, off any curve (`edgePoint.isOrthogonal`).
fn station_track(dim: usize, pos: [i32; 3]) -> Option<([i32; 3], TrackShape, Option<[i32; 3]>)> {
    with_world(|w| {
        let r = &w.railway;
        let place = Place { dim, pos };
        let target = r.net.bound.get(&place)?;
        let shape = *r.tracks.get(&Place {
            dim,
            pos: target.track,
        })?;
        let picked = way(target, shape)?;
        let picked = r.targets.contains_key(&place).then_some(picked);
        Some((target.track, shape, picked))
    })
    .flatten()
}

/// `getAssemblyDirection` at `target` on a track of `shape`: the axis times the step; none on a
/// curve or a track not straight along x or z.
fn way(target: &create_engine::network::Target, shape: TrackShape) -> Option<[i32; 3]> {
    if target.bezier.is_some() || !matches!(shape, TrackShape::Xo | TrackShape::Zo) {
        return None;
    }
    let step = if target.front { 1 } else { -1 };
    Some(along(shape).map(|v| v * step))
}

/// The unit along a straight track.
fn along(shape: TrackShape) -> [i32; 3] {
    if shape == TrackShape::Xo {
        [1, 0, 0]
    } else {
        [0, 0, 1]
    }
}

/// A bogey standing on the track at `p`: one of Create's, another mod's
/// (`create::api::trains::bogeys`), or another mod's that doesn't resolve (none).
fn bogey_at(lv: &ServerLevel<'_>, p: [i32; 3]) -> Option<Option<create_engine::trains::Bogey>> {
    let up = [p[0], p[1] + 1, p[2]];
    if let Some(size) = bogey_size(lv.block(up)) {
        return Some(Some(size.into()));
    }
    let state = lv.block_state(up)?;
    let data = || {
        lv.host
            .block_entity(lv.level, up)
            .and_then(|e| e.data(&*lv.host))
    };
    match super::bogeys::placed(&*lv.host, state, data) {
        super::bogeys::Placed::No => None,
        super::bogeys::Placed::Invalid => Some(None),
        super::bogeys::Placed::Bogey(b) => Some(Some(b)),
    }
}

/// Whether the station has a straight track to assemble on (`edgePoint.isOrthogonal`).
pub fn has_track(dim: usize, pos: [i32; 3]) -> bool {
    station_track(dim, pos).is_some()
}

/// Whether the station picked a curve point (`edgePoint.isOnCurve`).
pub fn on_curve(dim: usize, pos: [i32; 3]) -> bool {
    with_world(|w| {
        w.railway
            .net
            .bound
            .get(&Place { dim, pos })
            .is_some_and(|t| t.bezier.is_some())
    })
    .unwrap_or(false)
}

/// The id of the train at the station (`GlobalStation.getPresentTrain`).
pub fn present_train(dim: usize, pos: [i32; 3]) -> Option<u32> {
    with_world(|w| w.railway.present_train(Place { dim, pos }).map(|t| t.id)).flatten()
}

/// `Train.canDisassemble` for the train at the station: each carriage level and square to the
/// grid.
pub fn can_disassemble(dim: usize, pos: [i32; 3]) -> bool {
    with_world(|w| {
        let r = &w.railway;
        let t = r.present_train(Place { dim, pos })?;
        let g = &r.net.graph;
        Some(t.train.can_disassemble(g, t.heading))
    })
    .flatten()
    .unwrap_or(false)
}

/// `tryDisassembleTrain`: the train standing at the station goes back into the world, each
/// carriage turned to its quarter and counted in whole blocks from the station's track
/// (`Train.disassemble`); its name is kept for the next train assembled there. False when there
/// is none, it is not square to the grid, or the station has no track.
pub fn disassemble(lv: &mut ServerLevel<'_>, pos: [i32; 3], player: Option<PlayerRef>) -> bool {
    let dim = lv.dim;
    railway_ready();
    let tracked = with_world(|w| w.railway.net.bound.contains_key(&Place { dim, pos }));
    if !can_disassemble(dim, pos) || tracked != Some(true) {
        return false;
    }
    // As it is now, for the railway's file to keep until the blocks are on disk.
    let kept = present_train(dim, pos).and_then(|id| super::railway_data::train_to_nbt(lv, id));
    let (mut has_schedule, mut lies) = (None, None);
    // `dropSchedule`: the train's schedule to the player's empty hand, else dropped above the
    // station.
    if let Some(train) = present_train(dim, pos)
        && let Some(Some(s)) = super::conductor::take_schedule(train)
    {
        let empty_hand = player.is_some_and(|p| {
            crate::glue::items::held(&*lv.host, p, crate::platform::Hand::Main)
                .is_none_or(|s| s.count() == 0)
        });
        match player {
            Some(p) if empty_hand => {
                super::conductor::give_schedule(lv.host, p, &s);
                has_schedule = Some(p.uuid());
            }
            _ => {
                lies = super::conductor::drop_schedule(lv, [pos[0], pos[1] + 1, pos[2]], &s);
            }
        }
    }
    let stopped = with_world(|w| {
        let r = &mut w.railway;
        let place = Place { dim, pos };
        let id = r.present_train(place)?.id;
        let i = r.trains.iter().position(|t| t.id == id)?;
        let track = r.net.bound.get(&place)?.track;
        // One with no pick has no way of its own: trains stop at it from either.
        let picked = r.targets.get(&place);
        let shape = r.tracks.get(&Place { dim, pos: track });
        let way = picked.zip(shape).and_then(|(p, shape)| way(p, *shape));
        let g = &r.net.graph;
        let train = &r.trains[i].train;
        // Each carriage's front, for the quarter it lands turned by, and the cell its leading
        // bogey lands in, counted in whole blocks from the station's track
        // (`Train.disassemble`).
        let cells = train.disassembly_cells(g, track, way.map(|[x, _, z]| [x, z]));
        let heading = r.trains[i].heading;
        let lands: Vec<Landing> = (0..train.carriages.len())
            .map(|c| {
                let front = train.carriage_pose(g, c).1;
                let (yaw, _) = create_engine::trains::yaw_pitch(front, heading);
                Landing {
                    cell: cells[c],
                    quarter: ((yaw / 90.0).round() as i32 * 90).rem_euclid(360),
                }
            })
            .collect();
        let t = r.trains.remove(i);
        if t.name.is_empty() {
            r.prev_train_names.remove(&place);
        } else {
            r.prev_train_names.insert(place, t.name.clone());
        }
        Some((t, lands))
    })
    .flatten();
    let Some((mut t, lands)) = stopped else {
        return false;
    };
    // A train taken apart here: its comparators read `trainPresent` again.
    crate::glue::redstone::analog_touched(dim, pos);
    // Its actors stop before its blocks stand again (`disassemble`).
    super::actors::disassembled(lv, t.id, &mut t.cars);
    land(lv, &t, &lands);
    super::railway_data::mark_unsaved();
    super::super::persist::mark_pos_unsaved(dim, pos);
    super::controls::disassembled(lv, t.id);
    // One put away with its carriage is only the train's (Create takes no train apart then).
    let waiting = super::riding::riders_of(t.id);
    super::riding::landed(lv, t.id, |car, o| Some(lands.get(car)?.place(o)));
    send_train_clear(lv, t.id);
    match kept {
        Some(train) => {
            let cells = landing_cells(&t, &lands);
            let columns = cells.iter().map(|(p, _)| column(*p)).collect();
            let schedule = (has_schedule, lies);
            changes::gave_back(lv, train, lands, columns, pos, schedule, waiting);
        }
        None => {
            changes::mobs_wait_unrecorded(dim, waiting, &lands);
            crate::glue::contraptions::log::publish_landed(lv);
        }
    }
    true
}

/// Where each block of `t` lands.
pub(super) fn landing_cells(t: &TrainOnTrack, lands: &[Landing]) -> Vec<([i32; 3], u32)> {
    let cars = t.cars.iter().zip(lands);
    cars.flat_map(|(car, land)| car.iter().map(|(o, s)| (land.place(*o), *s)))
        .collect()
}

/// The carriages of `t`, which left the railway, go back into the world (`Train.disassemble`).
pub(super) fn land(lv: &mut ServerLevel<'_>, t: &TrainOnTrack, lands: &[Landing]) {
    for (c, (car, land)) in t.cars.iter().zip(lands).enumerate() {
        let place = |o: [i32; 3]| land.place(o);
        // Each block from its leading bogey's cell, turned about it.
        let blocks: Vec<([i32; 3], u32)> = car
            .iter()
            .filter_map(|(o, s)| {
                let state = turned_state(&*lv.host, super::car_state(*s)?, land.quarter, Axis::Y);
                Some((place(*o), crate::glue::contraptions::num(state)))
            })
            .collect();
        let planned: HashSet<[i32; 3]> = blocks.iter().map(|&(p, _)| p).collect();
        super::cargo::expect(lv, t.id, c, place, |p| planned.contains(&p));
        // `Train.disassemble` -> `CarriageContraptionEntity.disassemble` -> `Contraption.
        // addBlocksToWorld` (`Train.java:757-777`, `Contraption.java:1104-1206`): sturdy blocks
        // first, one that can't be broken or won't be placed drops, the rest break what stands
        // there.
        let placed = crate::glue::contraptions::put_back_blocks(lv, &blocks);
        // The carriage's storage blocks take their items back, where a block was written.
        super::cargo::release(lv, t.id, c, place, |p| placed.contains(&p));
        // Another mod's bogeys take back the `BogeyData` the train kept (`CarriageBogey`'s
        // `bogeyData`, written into the block entity as the block is placed).
        let shape = t.train.carriages[c];
        let second = [
            -t.heading[0] * shape.bogey_spacing,
            0,
            -t.heading[1] * shape.bogey_spacing,
        ];
        for (b, o) in [(shape.first, [0; 3]), (shape.first + 1, second)]
            .into_iter()
            .take(1 + usize::from(shape.two))
        {
            if let Some(record) = t.train.bogeys.get(b).and_then(|k| k.addon.as_deref())
                && placed.contains(&place(o))
            {
                super::bogeys::landed(lv, place(o), record);
            }
        }
    }
}

/// Whether the station is in assembly mode.
pub fn assembling(dim: usize, pos: [i32; 3]) -> bool {
    with_world(|w| w.railway.assembling.contains_key(&Place { dim, pos })).unwrap_or(false)
}

/// `enterAssemblyMode`: a train standing at the station is taken apart first; the station's
/// track must be straight (`tryEnterAssemblyMode`). Its assembly direction is the way it picked
/// along its track (`getAssemblyDirection`); a station with no pick of its own takes the way
/// along the track bogeys stand on, else the way `player` looks. Trains bound for it look for
/// another way.
pub fn enter_assembly(lv: &mut ServerLevel<'_>, pos: [i32; 3], player: Option<PlayerRef>) -> bool {
    let dim = lv.dim;
    railway_ready();
    if assembling(dim, pos) {
        return false;
    }
    if with_world(|w| w.railway.present_train(Place { dim, pos }).is_some()) == Some(true)
        && !disassemble(lv, pos, player)
    {
        return false;
    }
    let Some((target, shape, picked)) = station_track(dim, pos) else {
        return false;
    };
    let along = along(shape);
    let with_bogeys = [1, -1]
        .into_iter()
        .map(|s| [along[0] * s, 0, along[2] * s])
        .find(|d| bogey_at(lv, [target[0] + d[0], target[1], target[2] + d[2]]).is_some());
    let looked = player
        .and_then(|p| p.entity().rotation(&*lv.host))
        .map_or(1, |[yaw, _]| {
            // The look's unit: yaw 0 faces +z, 90 faces -x.
            let r = f64::from(yaw).to_radians();
            let s = if along[0] != 0 { -r.sin() } else { r.cos() };
            if s < 0.0 { -1 } else { 1 }
        });
    let direction =
        picked.unwrap_or_else(|| with_bogeys.unwrap_or([along[0] * looked, 0, along[2] * looked]));
    with_world(|w| {
        let r = &mut w.railway;
        r.assembling.insert(Place { dim, pos }, direction);
        r.closes(Place { dim, pos }, crate::api::trains::schedule::KNOWN);
    });
    clear_failure(dim, pos);
    super::super::persist::mark_pos_unsaved(dim, pos);
    true
}

/// `exitAssemblyMode` (`cancelAssembly`).
pub fn exit_assembly(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> bool {
    let dim = lv.dim;
    let was =
        with_world(|w| w.railway.assembling.remove(&Place { dim, pos }).is_some()).unwrap_or(false);
    clear_failure(dim, pos);
    if was {
        super::super::persist::mark_pos_unsaved(dim, pos);
    }
    was
}

/// A bogey on an assembly track: its place from the station's track and its block.
#[derive(Clone, Debug)]
pub struct Bogey {
    pub at: i32,
    pub pos: [i32; 3],
    /// The bogey, none for another mod's that doesn't resolve: no train is assembled over it.
    pub kind: Option<create_engine::trains::Bogey>,
}

/// The station's assembly track (`refreshAssemblyInfo`): the track on from the station's in
/// its assembly direction while it runs the same way, and the bogeys on it, each with its place
/// from the station's track, block and size.
pub fn assembly_track(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<(Vec<[i32; 3]>, Vec<Bogey>)> {
    let dim = lv.dim;
    let direction =
        with_world(|w| w.railway.assembling.get(&Place { dim, pos }).copied()).flatten()?;
    let (target, shape, _) = station_track(dim, pos)?;
    let mut run = Vec::new();
    let mut bogeys = Vec::new();
    let rules = config::rules();
    for i in 0..rules.max_assembly_length - 1 {
        let p = [
            target[0] + direction[0] * (i + 1),
            target[1],
            target[2] + direction[2] * (i + 1),
        ];
        if with_world(|w| w.railway.tracks.get(&Place { dim, pos: p }) != Some(&shape))
            != Some(false)
        {
            break;
        }
        run.push(p);
        if bogeys.len() < rules.max_bogey_count as usize
            && let Some(kind) = bogey_at(lv, p)
        {
            bogeys.push(Bogey {
                at: i,
                pos: [p[0], p[1] + 1, p[2]],
                kind,
            });
        }
    }
    Some((run, bogeys))
}

/// `StationBlockEntity.assemble`: the bogeys along the station's track in its assembly
/// direction, and what each carries, become carriages of a train on the track graph, by
/// Create's rules; a failure is kept for the screen (`exception`). True when a train was made.
pub fn assemble(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> bool {
    assemble_by(lv, pos, None)
}

/// [`assemble`] by the player `owner`, whose train it is (`Train.owner`).
pub fn assemble_by(lv: &mut ServerLevel<'_>, pos: [i32; 3], owner: Option<u128>) -> bool {
    let dim = lv.dim;
    railway_ready();
    let Some(direction) =
        with_world(|w| w.railway.assembling.get(&Place { dim, pos }).copied()).flatten()
    else {
        return false;
    };
    let Some((target, _, _)) = station_track(dim, pos) else {
        return false;
    };
    let Some((run, bogeys)) = assembly_track(lv, pos) else {
        return false;
    };
    // Another mod's bogey that doesn't resolve is no bogey to build a train on: nothing is taken
    // from the world, the station says it can't move that block (`unmovableBlock`), and why is
    // in the log, once.
    if let Some(b) = bogeys.iter().find(|b| b.kind.is_none()) {
        let e = Exception {
            key: "unmovableBlock",
            args: b.pos.iter().map(i32::to_string).collect(),
            block: lv.name_props(b.pos).map(|(n, _)| n),
            position: Some(b.pos),
        };
        carriage_refused(lv, pos, e, -1);
        return false;
    }
    let locations: Vec<i32> = bogeys.iter().map(|b| b.at).collect();
    let spacings: Vec<f64> = (bogeys.iter())
        .map(|b| {
            b.kind
                .as_ref()
                .map_or(create_engine::trains::WHEEL_SPACING, |k| k.spacing)
        })
        .collect();
    let dir_name = match direction {
        [1, _, 0] => "east",
        [-1, _, 0] => "west",
        [0, _, 1] => "south",
        _ => "north",
    };
    // The windmills on it come apart before its carriages are laid out; what refuses one does so
    // again there.
    for b in bogeys.iter().map(|b| b.pos) {
        let on_track = |p| run.contains(&p);
        let gather = |lv: &ServerLevel<'_>| {
            create_engine::contraption::gather_from(b, b, on_track, |p| found_carrying(lv, p))
        };
        let _ = gather_with_windmills(lv, gather, |(blocks, _)| cells_of(b, blocks));
    }
    // Each carriage's structure from its first bogey (`CarriageContraption.assemble`): what
    // sticks to it, not the track.
    let mut gathered: HashMap<usize, Vec<([i32; 3], u32)>> = HashMap::new();
    let mut refused = None;
    let controls = states::key(Block::Controls);
    let laid = layout_spaced(&locations, &spacings, |i| {
        let b = bogeys[i].pos;
        let on_track = |p| run.contains(&p);
        let found = |p| found_carrying(lv, p);
        let blocks = match create_engine::contraption::gather_from(b, b, on_track, found) {
            Ok((blocks, _)) => blocks,
            Err(r) => {
                refused = exception(lv, &r).map(|e| (e, gathered.len() as i32 + 1));
                return Structure::default();
            }
        };
        let alone = |k: &create_engine::trains::Bogey| {
            (k.addon.as_ref()).is_none_or(|a| super::bogeys::carries_alone(&a.block))
        };
        let mut s = Structure {
            blocks: blocks.len(),
            needs_two: !bogeys[i].kind.as_ref().is_none_or(alone),
            ..Structure::default()
        };
        for (o, state) in &blocks {
            let p = [b[0] + o[0], b[1] + o[1], b[2] + o[2]];
            if let Some(k) = bogeys.iter().find(|f| f.pos == p) {
                s.bogeys.push(k.at);
            }
            // `CarriageContraption.capture`: train controls by their facing.
            if let Some(st) = super::car_state(*state)
                && st.block() == controls
                && let Some(f) = super::property(&*lv.host, st, "facing")
            {
                let across = match direction[0] {
                    0 => matches!(f.as_str(), "east" | "west"),
                    _ => matches!(f.as_str(), "north" | "south"),
                };
                if across {
                    s.sideways = true;
                } else if f == dir_name {
                    s.forward = true;
                } else {
                    s.backward = true;
                }
            }
        }
        gathered.insert(i, blocks);
        s
    });
    if let Some((e, carriage)) = refused {
        carriage_refused(lv, pos, e, carriage);
        return false;
    }
    let laid = match laid {
        Ok(l) => l,
        Err(e) => {
            assembly_failed(lv, pos, e, gathered.len() as i32);
            return false;
        }
    };
    let cars = laid
        .carriages
        .iter()
        .map(|c| gathered.remove(&c.first).unwrap_or_default())
        .collect();
    commit_assembly(
        lv,
        AssemblyTarget {
            station: pos,
            track: target,
            direction,
            owner,
        },
        &laid,
        &bogeys,
        cars,
    )
}

struct AssemblyTarget {
    station: [i32; 3],
    track: [i32; 3],
    direction: [i32; 3],
    owner: Option<u128>,
}

/// Validates every carriage's removals before taking any cargo, then publishes only the blocks
/// the world cleared.
fn commit_assembly(
    lv: &mut ServerLevel<'_>,
    at: AssemblyTarget,
    laid: &Layout,
    bogeys: &[Bogey],
    mut cars: Vec<Vec<([i32; 3], u32)>>,
) -> bool {
    let AssemblyTarget {
        station: pos,
        track: target,
        direction,
        owner,
    } = at;
    let dim = lv.dim;
    let Some(kinds) = bogeys
        .iter()
        .map(|b| b.kind.clone())
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    let dir = [f64::from(direction[0]), 0.0, f64::from(direction[2])];
    // The end of the station's track block toward the assembly direction.
    let origin = [
        f64::from(target[0]) + 0.5 + dir[0] * 0.5,
        f64::from(target[1]),
        f64::from(target[2]) + 0.5 + dir[2] * 0.5,
    ];
    let heading = [-direction[0], -direction[2]];
    let Some(mut train) =
        with_world(|w| Train::assembled(&w.railway.net, dim, origin, dir, laid, &kinds)).flatten()
    else {
        assembly_failed(lv, pos, AssemblyError::NoBogeys, -1);
        return false;
    };
    // `removeBlocksFromWorld` runs only once every carriage's cells can be cleared: nothing is
    // carried, taken or published for a train that can't leave the world.
    let Some(air) = crate::glue::contraptions::preflight_cells(
        lv,
        laid.carriages.iter().zip(&cars).flat_map(|(shape, car)| {
            let b = bogeys[shape.first].pos;
            car.iter()
                .map(move |(o, _)| [b[0] + o[0], b[1] + o[1], b[2] + o[2]])
        }),
    ) else {
        return false;
    };
    // `Contraption.moveSeat`: whoever sits on one of the carriages' seats rides along.
    let mut riders = Vec::new();
    for (c, (shape, car)) in laid.carriages.iter().zip(&cars).enumerate() {
        let b = bogeys[shape.first].pos;
        for (o, s) in car {
            let p = [b[0] + o[0], b[1] + o[1], b[2] + o[2]];
            if super::car_state(*s).is_some_and(|st| super::riding::is_seat(&*lv.host, st))
                && let Some(rider) = crate::glue::contraptions::seats::rider_on(lv, p)
            {
                riders.push((c, *o, rider));
            }
        }
    }
    let Some(id) = with_world(|w| w.railway.next_id()) else {
        return false;
    };
    // `MountedStorageManager`: the storage blocks' items ride with their carriage.
    let rollbacks: Vec<_> = laid
        .carriages
        .iter()
        .zip(&cars)
        .enumerate()
        .map(|(c, (shape, car))| super::cargo::carry(lv, id, c, bogeys[shape.first].pos, car))
        .collect();
    for (c, (shape, car)) in laid.carriages.iter().zip(cars.iter_mut()).enumerate() {
        let b = bogeys[shape.first].pos;
        let refused = remove_carriage_blocks(lv, b, car, air, &rollbacks[c].failed_storage);
        if !refused.is_empty() {
            super::cargo::drop_refused(lv, id, c, b, &refused, &rollbacks[c].taken_parts, car);
            prune_refused_riders(b, &refused, &mut riders, c);
        }
    }
    if cars.iter().all(Vec::is_empty) {
        // Last carriage first: each took its glue out of what the previous ones left, so the
        // list comes back as it stood.
        for (c, (shape, rollback)) in laid.carriages.iter().zip(rollbacks).enumerate().rev() {
            let b = bogeys[shape.first].pos;
            super::cargo::abort(
                lv,
                id,
                c,
                |o| [b[0] + o[0], b[1] + o[1], b[2] + o[2]],
                rollback.original_glue,
            );
        }
        return false;
    }
    let place = Place { dim, pos };
    train.at_station = Some(place);
    train.status = Status::of(owner);
    // `CarriageContraption.assemble` counts the burners beside controls once.
    let block_conductors = super::conductor::block_conductors(&*lv.host, &cars, heading);
    let key_salt = super::fresh_train_key_salt();
    if with_world(|w| {
        let r = &mut w.railway;
        // `lastDisassembledTrainName`.
        let name = r.prev_train_names.remove(&place).unwrap_or_default();
        let key = r.next_key(key_salt);
        r.add_train(TrainOnTrack {
            id,
            key,
            train,
            cars: cars.clone(),
            heading,
            schedule: None,
            runtime: Runtime::new(),
            idle: 0,
            sent: Default::default(),
            way: Default::default(),
            fresh: true,
            name,
            icon: 0,
            players: 0,
            probes: Default::default(),
            // `Carriage.presentConductors`: counted before its first tick.
            conductors: vec![[false, false]; cars.len()],
            block_conductors,
        });
    })
    .is_none()
    {
        return false;
    }
    super::railway_data::mark_unsaved();
    clear_failure(dim, pos);
    // A train assembled here: its comparators read `trainPresent` again.
    crate::glue::redstone::analog_touched(dim, pos);
    super::super::persist::mark_pos_unsaved(dim, pos);
    send_trains(lv, &[id], true);
    for (c, local, rider) in riders {
        let at = create_engine::train_controls::Target {
            train: id,
            car: c as u16,
            local,
        };
        super::riding::sit_entity(lv.host, dim, rider, at);
        let b = bogeys[laid.carriages[c].first].pos;
        crate::glue::contraptions::seats::vacated(
            lv,
            [b[0] + local[0], b[1] + local[1], b[2] + local[2]],
        );
    }
    let taken = laid.carriages.iter().zip(&cars).flat_map(|(shape, car)| {
        let b = bogeys[shape.first].pos;
        car.iter()
            .map(move |(o, s)| ([b[0] + o[0], b[1] + o[1], b[2] + o[2]], *s))
    });
    // Saved nowhere, it would be lost in a crash once the game wrote the columns without it.
    if !changes::took(lv, taken.collect()) && disassemble(lv, pos, None) {
        let failure = Failure {
            key: crate::glue::lang::NOT_SAVED.to_owned(),
            args: Vec::new(),
            block: None,
            carriage: -1,
        };
        FAILURES.with_borrow_mut(|f| f.insert((dim, pos), failure));
        return false;
    }
    crate::glue::advancements::train_assembled(lv, pos, &cars);
    true
}

/// `Contraption.removeBlocksFromWorld` for a carriage whose blocks (offsets from `origin`) stand
/// in the world: brittle ones first, each left as air with no drops and no shape updates, so the
/// other half of a door taken along doesn't break and drop. The cells in `standing` (storage
/// blocks that kept their items) stay; the cells the world refused, and those, are returned.
fn remove_carriage_blocks(
    lv: &mut ServerLevel<'_>,
    origin: [i32; 3],
    car: &[([i32; 3], u32)],
    air: BlockState,
    standing: &HashSet<[i32; 3]>,
) -> HashSet<[i32; 3]> {
    let cells: Vec<([i32; 3], u32)> = car
        .iter()
        .map(|&(o, s)| ([origin[0] + o[0], origin[1] + o[1], origin[2] + o[2]], s))
        .collect();
    super::remove_car_cells(lv, &cells, air, standing, "train assembly")
}

/// Drops the riders of carriage `car` on seats whose cells the world refused to clear.
fn prune_refused_riders<T>(
    origin: [i32; 3],
    refused: &HashSet<[i32; 3]>,
    riders: &mut Vec<(usize, [i32; 3], T)>,
    car: usize,
) {
    riders.retain(|(c, o, _)| {
        *c != car || !refused.contains(&[origin[0] + o[0], origin[1] + o[1], origin[2] + o[2]])
    });
}

/// The track blocks' part: a click on a station's assembly track (`TrackBlock.useItemOn`).
pub struct TrackClick;

pub(in crate::glue) fn click_track(
    host: &mut dyn ServerHost,
    click: &BlockClick<'_>,
) -> Option<InteractionResult> {
    let player = crate::glue::clicker(&*host, click)?;
    let dimension = click.dimension.key().id().to_owned();
    let mut lv = ServerLevel::new(host, &dimension)?;
    if super::relocate::picking(player)
        && super::relocate::track_clicked(&mut lv, player, click.pos)
    {
        return Some(InteractionResult::SuccessServer);
    }
    track_clicked(&mut lv, player, click.hand, click.stack, click.pos)
        .then_some(InteractionResult::SuccessServer)
}

#[crate::platform::sunrise_part]
impl BlockPart for TrackClick {
    /// `TrackBlock.useItemOn` answers SUCCESS on the client whatever the click.
    fn use_item_on(
        &self,
        host: crate::platform::HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        match host {
            crate::platform::HostSide::Server(host) => click_track(host, event.click),
            crate::platform::HostSide::Client(_) => Some(InteractionResult::Success),
        }
    }

    fn use_without_item(
        &self,
        host: crate::platform::HostSide<'_>,
        event: &mut UseWithoutItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let crate::platform::HostSide::Server(host) = host else {
            return None;
        };
        click_track(host, event.click)
    }

    /// `TrackBlock.getStateForPlacement`.
    fn state_for_placement(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut crate::platform::StateForPlacementEvent<'_>,
    ) -> Option<Option<BlockState>> {
        let (level, _) = states::level_view(level);
        super::tracks::state_for_placement(level, event).map(Some)
    }

    /// `TrackBlock.canSurvive`: a track never stands on another track.
    fn can_survive(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut crate::platform::CanSurviveEvent,
    ) -> Option<bool> {
        let (level, _) = states::level_view(level);
        let below = level.block_state([event.pos.x, event.pos.y.checked_sub(1)?, event.pos.z])?;
        (below.block() == event.state.block()).then_some(false)
    }

    /// `TrackBlock.updateShape`: a portal end turns to air when the portal on its side goes.
    fn update_shape(
        &self,
        level: &mut dyn crate::platform::LevelTicksHost,
        event: &mut crate::platform::UpdateShapeEvent,
    ) -> Option<BlockState> {
        let shape = states::id(event.state)
            .and_then(|id| with_world(|w| w.table.get(id).and_then(|(_, info)| info.track)))
            .flatten()
            .filter(|shape| shape.is_portal())?;
        let side = Dir::ALL[event.direction as usize];
        let o = side.offset();
        let portal = [event.pos.x + o[0], event.pos.y + o[1], event.pos.z + o[2]];
        let there = level
            .block_state(portal)
            .and_then(|s| level.state_block(s))
            .is_some_and(|name| name == "minecraft:nether_portal");
        create_engine::portal::is_gone(shape, side, there)
            .then(|| level.block_state_id("minecraft:air"))
            .flatten()
    }
}

/// `StationBlockEntity.trackClicked` for each station in assembly mode whose assembly area
/// (`assemblyAreas`: its assembly track but the last block, unless it is as long as it may be) holds `pos`: at a place a bogey
/// may stand (`isValidBogeyOffset`: the first right after the station's track, the others
/// three on from it and two clear of each other), a small bogey goes on the track (what stood
/// there broken, one railway casing used outside creative, which needs one); elsewhere a
/// bogey within a block of the click changes size.
fn track_clicked(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    hand: crate::platform::Hand,
    stack: Option<&crate::platform::ItemStack>,
    pos: [i32; 3],
) -> bool {
    railway_ready();
    let mut stations: Vec<([i32; 3], [i32; 3])> = with_world(|w| {
        w.railway
            .assembling
            .iter()
            .map(|(p, d)| (p.pos, *d))
            .collect()
    })
    .unwrap_or_default();
    stations.sort();
    for (station, d) in stations {
        let Some((run, found)) = assembly_track(lv, station) else {
            continue;
        };
        let whole = run.len() as i32 == config::rules().max_assembly_length - 1;
        let area = &run[..run.len().saturating_sub(usize::from(!whole))];
        let Some(offset) = area.iter().position(|p| *p == pos) else {
            continue;
        };
        if bogey_clicked(lv, player, hand, stack, pos, d, offset as i32, &found) {
            return true;
        }
    }
    false
}

/// What a click at place `offset` of a station's assembly track does, `bogeys` standing on it.
#[allow(clippy::too_many_arguments)]
fn bogey_clicked(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    hand: crate::platform::Hand,
    stack: Option<&crate::platform::ItemStack>,
    pos: [i32; 3],
    d: [i32; 3],
    offset: i32,
    found: &[Bogey],
) -> bool {
    let bogeys: Vec<i32> = found.iter().map(|b| b.at).collect();
    let valid = !((offset < 3 || bogeys.is_empty()) && offset != 0)
        && !bogeys.iter().any(|&j| offset >= j - 2 && offset <= j + 2);
    if !valid {
        // A bogey by the click changes size.
        for i in -1..=1 {
            let p = [pos[0] + d[0] * i, pos[1] + 1, pos[2] + d[2] * i];
            if super::bogey_placed::resize(lv, player, p) {
                return true;
            }
        }
        return false;
    }
    let creative = player.is_creative(&*lv.host) == Some(true);
    let casing = stack.is_some_and(|s| s.item().name(&*lv.host) == "create:railway_casing");
    if !creative && !casing {
        super::action_bar(
            lv.host,
            player,
            Text::translate("create.train_assembly.requires_casing", Vec::new()),
        );
        return false;
    }
    let up = [pos[0], pos[1] + 1, pos[2]];
    let unbreakable = lv
        .block_state(up)
        .and_then(|s| lv.host.block_states().destroy_speed(s))
        .is_some_and(|h| h < 0.0);
    if unbreakable {
        return false;
    }
    lv.destroy_block(up, true);
    // `TrackBlock.getBogeyAnchor`: a small bogey along the track.
    let axis = if d[0] != 0 { "x" } else { "z" };
    let Some(bogey) = super::default_state(&*lv.host, "create:small_bogey")
        .and_then(|s| super::with_props(&*lv.host, s, &[("axis", axis)]))
    else {
        return false;
    };
    // `ProperWaterloggedBlock.withWater`, which looks at the track's place.
    let wet = lv
        .block_state(pos)
        .is_some_and(|s| crate::glue::server::is_water_source(&*lv.host, s));
    let bogey = crate::glue::server::with_waterlogged(&*lv.host, bogey, wet);
    if !lv.set_state(up, bogey, update_all()) || !crate::glue::items::use_one(lv.host, player, hand)
    {
        return false;
    }
    super::action_bar(
        lv.host,
        player,
        Text::translate("create.train_assembly.bogey_created", Vec::new()),
    );
    lv.level.play_sound(
        &mut *lv.host,
        "minecraft:block.netherite_block.place",
        pos.map(|v| f64::from(v) + 0.5),
        crate::platform::SoundSource::Blocks,
        1.0,
        0.8,
        None,
    );
    true
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::test_server::{HEIGHT, MIN_Y, TestServer};
    use super::super::{car_id, cargo};
    use super::*;
    use crate::glue::{persist, world::with_test_world};
    use crate::platform::BlockUpdateFlags;
    use crate::platform::{Compound, Tag};
    use create_engine::glue::Glue;
    use create_engine::world::{CreateWorld, StateTable};

    fn at(pos: [i32; 3]) -> Place {
        Place { dim: 0, pos }
    }

    const ALL: [(&str, u16); 5] = [
        ("minecraft:air", 0),
        ("minecraft:stone", 1),
        ("minecraft:torch", 2),
        ("create:small_bogey", 3),
        ("minecraft:barrel", 4),
    ];

    pub(in crate::glue::trains) const STATION: [i32; 3] = TARGET.station;
    const TARGET: AssemblyTarget = AssemblyTarget {
        owner: None,
        station: [14, 64, 1],
        track: [14, 64, 0],
        direction: [1, 0, 0],
    };
    const BOGEYS: [Bogey; 2] = [
        Bogey {
            at: 0,
            pos: [15, 65, 0],
            kind: Some(create_engine::trains::Bogey::SMALL),
        },
        Bogey {
            at: 4,
            pos: [19, 65, 0],
            kind: Some(create_engine::trains::Bogey::SMALL),
        },
    ];

    struct AssemblyState;

    impl AssemblyState {
        fn new() -> Self {
            Self::clear();
            Self
        }

        fn clear() {
            forget();
            cargo::forget();
            persist::clear();
        }
    }

    impl Drop for AssemblyState {
        fn drop(&mut self) {
            Self::clear();
        }
    }

    struct AssemblyFixture {
        world: CreateWorld,
        server: TestServer,
        laid: Layout,
        cars: Vec<Vec<([i32; 3], u32)>>,
        car0_glue: Glue,
    }

    fn assembly_fixture() -> AssemblyFixture {
        let mut world = CreateWorld::new(StateTable::new(
            states::FIRST,
            std::iter::empty::<(&str, std::iter::Empty<(&str, &str)>)>(),
        ));
        for x in 10..=26 {
            world.railway.set_track(at([x, 64, 0]), TrackShape::Xo);
        }
        world.railway.add_station(at(TARGET.station));
        world
            .railway
            .prev_train_names
            .insert(at(TARGET.station), "Express".to_owned());
        world.ensure_railway();
        let d = &mut world.dims[0];
        let car0_glue = Glue::span([14, 65, 0], [15, 65, 0]);
        d.glue.push(car0_glue);

        let laid = create_engine::trains::layout(&[0, 4], |i| Structure {
            blocks: 2,
            bogeys: vec![[0, 4][i]],
            forward: i == 0,
            ..Structure::default()
        })
        .unwrap();
        let mut s = TestServer::with_states(&ALL);
        let stone = s.state("minecraft:stone");
        let torch = s.state("minecraft:torch");
        let (stone_id, torch_id) = (car_id(stone), car_id(torch));
        let cars = vec![
            vec![([-1, 0, 0], stone_id), ([0, 0, 0], torch_id)],
            vec![([0, 0, 0], stone_id), ([1, 0, 0], stone_id)],
        ];
        s.blocks.extend([
            ([14, 65, 0], stone),
            ([15, 65, 0], torch),
            ([19, 65, 0], stone),
            ([20, 65, 0], stone),
        ]);
        assembly_failed(&s.level(), TARGET.station, AssemblyError::NoControls, 1);
        AssemblyFixture {
            world,
            server: s,
            laid,
            cars,
            car0_glue,
        }
    }

    #[test]
    fn commit_assembly_refuses_second_carriage_unloaded_without_carry_or_publish() {
        let _state = AssemblyState::new();
        let AssemblyFixture {
            world,
            server: mut s,
            laid,
            cars,
            car0_glue,
        } = assembly_fixture();
        let standing = s.blocks.clone();
        let station = TARGET.station;
        let prior_failure = failure(0, station).unwrap();
        s.unloaded.insert([1, 0]);

        with_test_world(world, || {
            assert!(!commit_assembly(
                &mut s.level(),
                TARGET,
                &laid,
                &BOGEYS,
                cars
            ));
            assert!(s.writes.is_empty());
            assert_eq!(
                with_world(|w| w.dims[0].glue.clone()),
                Some(vec![car0_glue])
            );
            assert_eq!(with_world(|w| w.railway.trains.is_empty()), Some(true));
            assert_eq!(
                with_world(|w| w.railway.prev_train_names.get(&at(station)).cloned()),
                Some(Some("Express".to_owned()))
            );
            assert_eq!(failure(0, station), Some(prior_failure));
            assert_eq!(s.blocks, standing);
        });
    }

    #[test]
    fn commit_assembly_zero_cleared_bails_out_and_releases_carried_cargo() {
        let _state = AssemblyState::new();
        let AssemblyFixture {
            mut world,
            server: mut s,
            laid,
            cars,
            ..
        } = assembly_fixture();
        let past = Glue::span([12, 65, 0], [15, 65, 0]);
        let apart = Glue::span([24, 65, 0], [25, 65, 0]);
        let one = Glue::span([20, 65, 0], [21, 65, 0]);
        // Each carriage takes one, with an untouched area between them: they unwind last first.
        let glue_standing = vec![past, apart, one];
        world.dims[0].glue.clone_from(&glue_standing);
        let standing = s.blocks.clone();
        let station = TARGET.station;
        let prior_failure = failure(0, station).unwrap();
        s.refuse.extend(standing.keys().copied());

        with_test_world(world, || {
            assert!(!commit_assembly(
                &mut s.level(),
                TARGET,
                &laid,
                &BOGEYS,
                cars
            ));
            assert_eq!(s.writes.len(), 4);
            assert_eq!(s.writes[0].0, [15, 65, 0]);
            assert_eq!(with_world(|w| w.railway.trains.is_empty()), Some(true));
            assert_eq!(
                with_world(|w| w.railway.prev_train_names.get(&at(station)).cloned()),
                Some(Some("Express".to_owned()))
            );
            assert_eq!(failure(0, station), Some(prior_failure));
            assert_eq!(s.glue_at_write, vec![Some(vec![apart]); 4]);
            assert_eq!(with_world(|w| w.dims[0].glue.clone()), Some(glue_standing));
            assert_eq!(s.blocks, standing);
        });
    }

    #[test]
    fn a_station_that_goes_takes_its_failure_with_it() {
        let _state = AssemblyState::new();
        let AssemblyFixture {
            world,
            server: mut s,
            ..
        } = assembly_fixture();
        let station = TARGET.station;
        with_test_world(world, || {
            let run = |lv: &mut ServerLevel<'_>| {
                crate::glue::Subsystem::idle_tick(&crate::glue::trains::railway::Trains, lv);
            };
            run(&mut s.level());
            assert!(failure(0, station).is_some());
            with_world(|w| w.railway.removed_stations.push(at(station)));
            run(&mut s.level());
            assert!(failure(0, station).is_none());
        });
    }

    #[test]
    fn commit_assembly_partial_refusal_publishes_only_cleared_blocks() {
        let _state = AssemblyState::new();
        let AssemblyFixture {
            world,
            server: mut s,
            laid,
            cars,
            ..
        } = assembly_fixture();
        let air = s.state("minecraft:air");
        let stone = s.state("minecraft:stone");
        let (stone_id, torch_id) = (car_id(stone), car_id(s.state("minecraft:torch")));
        let station = TARGET.station;
        assert!(failure(0, station).is_some());
        s.refuse.insert([20, 65, 0]);

        with_test_world(world, || {
            assert!(commit_assembly(
                &mut s.level(),
                TARGET,
                &laid,
                &BOGEYS,
                cars
            ));
            with_world(|w| {
                let d = &w.dims[0];
                let r = &w.railway;
                assert_eq!(r.trains.len(), 1);
                let t = &r.trains[0];
                assert_eq!(t.name, "Express");
                assert!(!r.prev_train_names.contains_key(&at(station)));
                assert_eq!(t.train.at_station, Some(at(station)));
                assert_eq!(
                    t.cars,
                    vec![
                        vec![([-1, 0, 0], stone_id), ([0, 0, 0], torch_id)],
                        vec![([0, 0, 0], stone_id)],
                    ]
                );
                assert!(d.glue.is_empty());
            })
            .unwrap();
            assert!(failure(0, station).is_none());
            assert_eq!(s.blocks[&[14, 65, 0]], air);
            assert_eq!(s.blocks[&[15, 65, 0]], air);
            assert_eq!(s.blocks[&[19, 65, 0]], air);
            assert_eq!(s.blocks[&[20, 65, 0]], stone);
        });
    }

    #[test]
    fn who_sits_on_a_seat_a_train_takes_along_sits_on_the_train() {
        use crate::glue::contraptions::seats;
        use crate::platform::prelude::PlayersHost as _;

        let _state = AssemblyState::new();
        let AssemblyFixture {
            world,
            server: mut s,
            laid,
            cars,
            ..
        } = assembly_fixture();
        s.tag_block("create:seats", "minecraft:stone");
        s.fake.join(7, 107);
        s.standing.push((7, [20.5, 65.5, 0.5]));
        let player = s.player(7).unwrap().entity();
        with_test_world(world, || {
            let lv = s.level();
            let seat = lv
                .level
                .summon(
                    &mut *lv.host,
                    seats::ENTITY_TYPE,
                    [20.5, 65.0, 0.5],
                    crate::platform::Compound::new(),
                )
                .unwrap()
                .unwrap();
            player.start_riding(&mut *lv.host, seat, true).unwrap();
            seats::seat_for_test(0, [20, 65, 0], seat, true);
            assert!(commit_assembly(
                &mut s.level(),
                TARGET,
                &laid,
                &BOGEYS,
                cars
            ));
            let id = with_world(|w| w.railway.trains[0].id).unwrap();
            let riders = super::super::riding::riders_of(id);
            assert_eq!(riders, vec![(1, [1, 0, 0], 7, None)]);
        });
        super::super::riding::forget();
    }

    #[test]
    fn commit_assembly_leaves_a_storage_block_that_kept_its_items_standing() {
        let _state = AssemblyState::new();
        let AssemblyFixture {
            world,
            server: mut s,
            laid,
            mut cars,
            ..
        } = assembly_fixture();
        let air = s.state("minecraft:air");
        let stone_id = car_id(s.state("minecraft:stone"));
        let barrel_at = [20, 65, 0];
        s.handlerless_barrel(barrel_at);
        // The fixture's states share one block; only the barrel has a block entity.
        s.tag_block(create_engine::mounted_menu::SIMPLE_TAG, "minecraft:barrel");
        cars[1][1].1 = car_id(s.state("minecraft:barrel"));

        with_test_world(world, || {
            assert!(commit_assembly(
                &mut s.level(),
                TARGET,
                &laid,
                &BOGEYS,
                cars
            ));
            let carried = with_world(|w| w.railway.trains[0].cars[1].clone()).unwrap();
            assert_eq!(carried, vec![([0, 0, 0], stone_id)]);
            assert_eq!(s.blocks[&[19, 65, 0]], air);
            assert_eq!(s.blocks[&barrel_at], s.state("minecraft:barrel"));
            assert!(s.writes.iter().all(|(p, ..)| *p != barrel_at));
        });
    }

    const TRAIN: u32 = 1;

    fn diamonds(count: i32) -> Compound {
        let mut stack = Compound::new();
        stack.insert("id".into(), Tag::String("minecraft:diamond".into()));
        stack.insert("count".into(), Tag::Int(count));
        stack
    }

    fn cargo_block(offset: [i32; 3], size: i32, items: Vec<Tag>) -> Compound {
        let mut block = Compound::new();
        block.insert("pos".into(), Tag::IntArray(offset.to_vec()));
        block.insert("size".into(), Tag::Int(size));
        block.insert("items".into(), Tag::List(items));
        block
    }

    fn stored_block(offset: [i32; 3], count: i32) -> Tag {
        let mut slot = diamonds(count);
        slot.insert("Slot".into(), Tag::Int(0));
        Tag::Compound(cargo_block(offset, 1, vec![Tag::Compound(slot)]))
    }

    fn held_block(offset: [i32; 3], count: i32) -> Tag {
        let mut data = Compound::new();
        data.insert(
            "Items".into(),
            Tag::List(vec![Tag::Compound(diamonds(count))]),
        );
        let mut held = Compound::new();
        held.insert("data".into(), Tag::Compound(data));
        let mut block = cargo_block(offset, 0, Vec::new());
        block.insert("held".into(), Tag::Compound(held));
        Tag::Compound(block)
    }

    fn carriage_cargo(car: i32, blocks: Vec<Tag>) -> Tag {
        let mut carriage = Compound::new();
        carriage.insert("Car".into(), Tag::Int(car));
        carriage.insert("Storage".into(), Tag::List(blocks));
        Tag::Compound(carriage)
    }

    fn seed_cargo(server: &mut TestServer, carriages: Vec<Tag>) {
        server
            .fake
            .registries
            .resolve_items([crate::platform::Identifier::parse("minecraft:diamond").unwrap()])
            .unwrap();
        cargo::from_nbt(&server.level(), TRAIN, Some(&Tag::List(carriages)));
    }

    fn mounted_counts(server: &mut TestServer) -> Vec<u32> {
        let mut counts: Vec<u32> = cargo::stacks(server, 0, TRAIN, 2)
            .iter()
            .map(crate::platform::ItemStack::count)
            .collect();
        counts.sort();
        counts
    }

    fn held_offsets(server: &mut TestServer, car: usize) -> Vec<[i32; 3]> {
        let shown = crate::glue::contraptions::actors::shown_entities(
            &server.level(),
            cargo::key(TRAIN, car),
        );
        let mut offsets: Vec<[i32; 3]> = shown.into_keys().collect();
        offsets.sort();
        offsets
    }

    #[test]
    fn commit_assembly_partial_refusal_returns_refused_cargo_and_keeps_cleared_cargo() {
        let _state = AssemblyState::new();
        let AssemblyFixture {
            world,
            server: mut s,
            laid,
            mut cars,
            ..
        } = assembly_fixture();
        let stone = s.state("minecraft:stone");
        cars[1].push(([2, 0, 0], car_id(stone)));
        s.blocks.insert([21, 65, 0], stone);
        seed_cargo(
            &mut s,
            vec![
                carriage_cargo(
                    0,
                    vec![stored_block([-1, 0, 0], 3), held_block([0, 0, 0], 2)],
                ),
                carriage_cargo(
                    1,
                    vec![
                        stored_block([0, 0, 0], 5),
                        stored_block([1, 0, 0], 7),
                        held_block([2, 0, 0], 4),
                    ],
                ),
            ],
        );
        s.refuse.extend([[20, 65, 0], [21, 65, 0]]);

        with_test_world(world, || {
            assert!(commit_assembly(
                &mut s.level(),
                TARGET,
                &laid,
                &BOGEYS,
                cars
            ));
            assert_eq!(mounted_counts(&mut s), vec![3, 5]);
            assert_eq!(held_offsets(&mut s, 0), vec![[0, 0, 0]]);
            assert!(held_offsets(&mut s, 1).is_empty());
            assert_eq!(
                s.dropped,
                vec![([21.5, 65.5, 0.5], 4), ([20.5, 65.5, 0.5], 7)]
            );
        });
    }

    #[test]
    fn commit_assembly_zero_cleared_returns_all_cargo_and_mounts_nothing() {
        let _state = AssemblyState::new();
        let AssemblyFixture {
            world,
            server: mut s,
            laid,
            cars,
            ..
        } = assembly_fixture();
        seed_cargo(
            &mut s,
            vec![
                carriage_cargo(
                    0,
                    vec![stored_block([-1, 0, 0], 3), held_block([0, 0, 0], 2)],
                ),
                carriage_cargo(
                    1,
                    vec![stored_block([0, 0, 0], 5), stored_block([1, 0, 0], 7)],
                ),
            ],
        );
        let standing = s.blocks.clone();
        s.refuse.extend(standing.keys().copied());

        with_test_world(world, || {
            assert!(!commit_assembly(
                &mut s.level(),
                TARGET,
                &laid,
                &BOGEYS,
                cars
            ));
            assert!(mounted_counts(&mut s).is_empty());
            assert!(held_offsets(&mut s, 0).is_empty());
            assert!(held_offsets(&mut s, 1).is_empty());
            assert_eq!(
                s.dropped,
                vec![
                    ([15.5, 65.5, 0.5], 2),
                    ([14.5, 65.5, 0.5], 3),
                    ([19.5, 65.5, 0.5], 5),
                    ([20.5, 65.5, 0.5], 7),
                ]
            );
            assert_eq!(s.blocks, standing);
        });
    }

    const BOGEY: &str = "create:small_bogey[axis=x,waterlogged=false]";
    const TRAIN_CONTROLS: &str =
        "create:controls[facing=east,open=false,virtual=false,waterlogged=false]";
    pub(in crate::glue::trains) const SIGN: &str = "minecraft:oak_sign";
    pub(in crate::glue::trains) const PLACARD: &str = "create:placard";
    const HATCH: &str = "create:item_hatch";
    const COPYCAT: &str = "create:copycat_panel[facing=up,waterlogged=false]";
    pub(in crate::glue::trains) const SIGN_AT: [i32; 3] = [15, 67, 0];
    const CLOTH: &str = "create:white_table_cloth";
    /// Another mod's block whose actor reads its data as it stops ([`PLATE_READ`]).
    pub(in crate::glue::trains) const PLATE: &str = "example:plate";
    thread_local! {
        static PLATE_READ: std::cell::RefCell<Vec<Option<Compound>>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }
    pub(in crate::glue::trains) const KEPT: [([i32; 3], &str, Block); 4] = [
        ([16, 66, 0], PLACARD, Block::Placard),
        ([17, 66, 0], HATCH, Block::ItemHatch),
        ([18, 66, 0], COPYCAT, Block::CopycatPanel),
        ([19, 66, 0], CLOTH, Block::WhiteTableCloth),
    ];
    static SIGN_KIND: std::sync::OnceLock<crate::platform::BlockEntityTypeKey> =
        std::sync::OnceLock::new();
    static OWN_KIND: std::sync::OnceLock<crate::platform::BlockEntityTypeKey> =
        std::sync::OnceLock::new();

    pub(in crate::glue::trains) fn sign_kind() -> crate::platform::BlockEntityTypeKey {
        *SIGN_KIND.get().unwrap()
    }

    pub(in crate::glue::trains) fn own_kind() -> crate::platform::BlockEntityTypeKey {
        *OWN_KIND.get().unwrap()
    }

    pub(in crate::glue::trains) fn sign_text() -> Compound {
        Compound::from([("front_text".into(), Tag::String("Platform 9".into()))])
    }

    /// What the subsystems keep for each block of [`KEPT`], as a structure takes it.
    pub(in crate::glue::trains) fn kept(i: usize) -> Compound {
        let stack = || Tag::Compound(diamonds(1));
        let mut stone = diamonds(1);
        stone.insert("id".into(), Tag::String("minecraft:stone".into()));
        match i {
            0 => Compound::from([("PlacardItem".into(), stack())]),
            1 => Compound::from([("HatchFilter".into(), stack())]),
            3 => crate::glue::stock::carried_cloth(KEPT[3].0, stack()),
            _ => Compound::from([
                (
                    "CopycatMaterial".into(),
                    Tag::String("minecraft:stone".into()),
                ),
                ("CopycatItem".into(), Tag::Compound(stone)),
            ]),
        }
    }

    pub(in crate::glue::trains) fn give_kept(lv: &mut ServerLevel<'_>) {
        for (i, (p, _, block)) in KEPT.into_iter().enumerate() {
            for s in crate::glue::SUBSYSTEMS {
                let turn = create_engine::contraption::Transform::NONE;
                s.carry_in(lv, p, block, &kept(i), turn);
            }
        }
    }

    pub(in crate::glue::trains) fn take_kept(lv: &mut ServerLevel<'_>) -> Vec<Compound> {
        KEPT.into_iter()
            .map(|(p, _, block)| {
                let mut out = Compound::new();
                for s in crate::glue::SUBSYSTEMS {
                    s.carry_out(lv, p, block, &mut out);
                }
                out
            })
            .collect()
    }

    /// A station in assembly mode, and on its track a carriage of a bogey, controls, a written
    /// sign and the blocks of [`KEPT`] with what they hold.
    pub(in crate::glue::trains) fn kept_rig() -> (TestServer, CreateWorld) {
        let (mut s, mut world) = TestServer::with_extra_states_and_items(
            &[
                (BOGEY, 0),
                (TRAIN_CONTROLS, 0),
                (SIGN, 0),
                (PLACARD, 0),
                (HATCH, 0),
                (COPYCAT, 0),
                (CLOTH, 0),
                (PLATE, 0),
                ("create:track_station", 0),
            ],
            &["create:schedule", "minecraft:stone"],
            |r| {
                crate::glue::persist::register(r);
                r.block_key(SIGN);
                let _ = SIGN_KIND.set(
                    r.block_entity_type("mymod:sign")
                        .blocks(&[SIGN, PLATE])
                        .build(),
                );
                r.block_key(PLATE);
                crate::api::contraptions::register_seat(r, PLATE).unwrap();
                use crate::api::contraptions::{MovementEvent, register_movement_behaviour};
                register_movement_behaviour(r, PLATE, |host, c, event| {
                    if event == MovementEvent::StopMoving {
                        PLATE_READ.with_borrow_mut(|seen| seen.push(c.block_data(host)));
                    }
                })
                .unwrap();
                let own = r
                    .block_entity_type("create:placard")
                    .blocks(&[PLACARD, HATCH, COPYCAT, CLOTH])
                    .build();
                let _ = OWN_KIND.set(own);
            },
        );
        for x in 10..=26 {
            world.railway.set_track(at([x, 64, 0]), TrackShape::Xo);
        }
        s.place(TARGET.station, "create:track_station");
        let station = at(TARGET.station);
        world.railway.add_station(station);
        world.railway.set_target(
            station,
            Some(create_engine::network::Target {
                track: TARGET.track,
                front: true,
                bezier: None,
            }),
        );
        world.ensure_railway();
        world.railway.assembling.insert(station, TARGET.direction);
        world.dims[0]
            .glue
            .push(Glue::span([15, 65, 0], [19, 67, 0]));
        s.place([15, 65, 0], BOGEY);
        s.place([15, 66, 0], TRAIN_CONTROLS);
        s.with_entity(SIGN_AT, SIGN, *SIGN_KIND.get().unwrap(), sign_text());
        for (p, name, _) in KEPT {
            s.with_entity(p, name, *OWN_KIND.get().unwrap(), Compound::new());
        }
        (s, world)
    }

    /// `Contraption.stop` before `addBlocksToWorld`: an addon's actor still reads its block
    /// entity's data as its train comes apart.
    #[test]
    fn a_train_taken_apart_stops_its_actors_before_its_blocks_get_their_data_back() {
        use crate::glue::trains::test_server::isolated_assembly;
        isolated_assembly(
            "glue::trains::assembly::tests::a_train_taken_apart_stops_its_actors_before_its_blocks_get_their_data_back",
            || {
                let (mut s, world) = kept_rig();
                s.with_entity(SIGN_AT, PLATE, *SIGN_KIND.get().unwrap(), sign_text());
                with_test_world(world, || {
                    let mut lv = s.level();
                    assert!(assemble(&mut lv, TARGET.station));
                    crate::glue::trains::actors::tick(&mut lv);
                    assert!(disassemble(&mut lv, TARGET.station, None));
                });
                let seen = PLATE_READ.take();
                assert_eq!(seen.len(), 1);
                let text = seen[0].as_ref().and_then(|d| d.get(&"front_text".into()));
                assert_eq!(text, sign_text().get(&"front_text".into()));
                assert_eq!(s.entity_data[&SIGN_AT], sign_text());
            },
        );
    }

    /// `StationBlockEntity.assemble`'s `collectInitiallyOccupiedSignalBlocks`.
    #[test]
    fn a_track_observer_under_a_train_just_assembled_is_lit() {
        use crate::glue::trains::test_server::isolated_assembly;
        isolated_assembly(
            "glue::trains::assembly::tests::a_track_observer_under_a_train_just_assembled_is_lit",
            || {
                let (mut s, mut world) = kept_rig();
                let observer = at([15, 64, 1]);
                world.railway.add_observer(observer, false);
                world.ensure_railway();
                with_test_world(world, || {
                    assert!(assemble(&mut s.level(), TARGET.station));
                    let lit = with_world(|w| {
                        w.railway.tick(&mut Vec::new());
                        w.railway.observers[&observer].lit
                    });
                    assert_eq!(lit, Some(true));
                });
            },
        );
    }

    /// `refreshAssemblyInfo` stops at `maxAssemblyLength` with the last block still its own.
    #[test]
    fn the_longest_assembly_track_takes_a_bogey_on_its_last_block() {
        use crate::glue::trains::test_server::isolated_assembly;
        isolated_assembly(
            "glue::trains::assembly::tests::the_longest_assembly_track_takes_a_bogey_on_its_last_block",
            || {
                let (mut s, mut world) = kept_rig();
                let most = config::rules().max_assembly_length;
                let last = TARGET.track[0] + most - 1;
                for x in 10..=last + 20 {
                    world.railway.set_track(at([x, 64, 0]), TrackShape::Xo);
                }
                world.ensure_railway();
                with_test_world(world, || {
                    s.fake.join(1, 1);
                    let player = (&s as &dyn ServerHost).player(1).unwrap();
                    s.set_game_mode(1, crate::platform::GameMode::Creative);
                    let hand = crate::platform::Hand::Main;
                    for (x, takes) in [(last, true), (last + 1, false)] {
                        let clicked = track_clicked(&mut s.level(), player, hand, None, [x, 64, 0]);
                        assert_eq!(clicked, takes, "{x}");
                    }
                });
            },
        );
    }

    #[test]
    fn a_bogey_that_changes_size_keeps_its_axis_and_its_water() {
        use crate::glue::trains::test_server::isolated_assembly;
        isolated_assembly(
            "glue::trains::assembly::tests::a_bogey_that_changes_size_keeps_its_axis_and_its_water",
            || {
                const WET: &str = "create:small_bogey[axis=x,waterlogged=true]";
                let states = [
                    (BOGEY, 0),
                    (WET, 1),
                    ("create:large_bogey[axis=x,waterlogged=false]", 0),
                    ("create:large_bogey[axis=x,waterlogged=true]", 1),
                ];
                let (mut s, world) = TestServer::with_extra_states(&[], &states, |_| {});
                with_test_world(world, || {
                    s.fake.join(1, 1);
                    let player = (&s as &dyn ServerHost).player(1).unwrap();
                    for wet in [true, false] {
                        s.place([15, 65, 0], if wet { WET } else { BOGEY });
                        for size in ["large", "small"] {
                            let hand = crate::platform::Hand::Main;
                            let (at, along) = ([15, 64, 0], [1, 0, 0]);
                            let lv = &mut s.level();
                            assert!(bogey_clicked(lv, player, hand, None, at, along, 1, &[]));
                            let now = lv.block_state([15, 65, 0]).unwrap();
                            let read = |key| super::super::property(&*lv.host, now, key);
                            assert_eq!(read("waterlogged"), Some(wet.to_string()), "{size}");
                            assert_eq!(read("axis").as_deref(), Some("x"));
                        }
                    }
                });
            },
        );
    }

    #[test]
    fn a_train_keeps_what_its_signs_placards_hatches_and_copycats_hold() {
        use crate::glue::contraptions::actors;
        use crate::glue::trains::test_server::{AIR, isolated_assembly};
        isolated_assembly(
            "glue::trains::assembly::tests::a_train_keeps_what_its_signs_placards_hatches_and_copycats_hold",
            || {
                let (mut s, world) = kept_rig();
                with_test_world(world, || {
                    let mut lv = s.level();
                    give_kept(&mut lv);
                    assert!(assemble(&mut lv, TARGET.station));
                    for p in KEPT.map(|k| k.0).into_iter().chain([SIGN_AT]) {
                        assert_eq!(lv.block_name(p).as_deref(), Some(AIR), "{p:?}");
                    }
                    assert!(take_kept(&mut lv).iter().all(Compound::is_empty));
                    let id = with_world(|w| w.railway.trains[0].id).unwrap();

                    // Saved, and read again by the next run of the server.
                    let saved = cargo::to_nbt(&lv, id, 1);
                    actors::retain_storage(0, |_| false);
                    cargo::forget();
                    cargo::from_nbt(&lv, id, saved.as_ref());
                    assert_eq!(cargo::to_nbt(&lv, id, 1), saved);

                    // Both levels a train in a portal stands in show the same.
                    let shown = actors::shown_entities(&lv, cargo::key(id, 0));
                    assert_eq!(
                        shown[&[0, 2, 0]].get(&"front_text".into()),
                        sign_text().get(&"front_text".into())
                    );
                    for i in 0..KEPT.len() {
                        let at = [i as i32 + 1, 1, 0];
                        let carried = shown[&at].get(&actors::SHOWN_CARRIED.into());
                        assert_eq!(carried, Some(&Tag::Compound(kept(i))), "{at:?}");
                    }

                    assert!(disassemble(&mut lv, TARGET.station, None));
                    for (i, (p, name, _)) in KEPT.into_iter().enumerate() {
                        assert_eq!(lv.block_name(p).as_deref(), Some(states::split(name).0));
                        assert_eq!(take_kept(&mut lv)[i], kept(i), "{name}");
                        give_kept(&mut lv);
                    }
                    assert!(actors::shown_entities(&lv, cargo::key(id, 0)).is_empty());
                });
                assert_eq!(s.entity_data[&SIGN_AT], sign_text());
                assert!(s.dropped.is_empty());
                assert!(s.dropped_items.is_empty());
            },
        );
    }

    #[test]
    fn blocks_a_train_could_not_take_keep_what_they_hold() {
        use crate::glue::trains::test_server::isolated_assembly;
        isolated_assembly(
            "glue::trains::assembly::tests::blocks_a_train_could_not_take_keep_what_they_hold",
            || {
                let (mut s, world) = kept_rig();
                s.refuse
                    .extend(KEPT.map(|k| k.0).into_iter().chain([SIGN_AT]));
                with_test_world(world, || {
                    let mut lv = s.level();
                    give_kept(&mut lv);
                    assert!(assemble(&mut lv, TARGET.station));
                    assert_eq!(
                        take_kept(&mut lv),
                        (0..KEPT.len()).map(kept).collect::<Vec<_>>()
                    );
                    let id = with_world(|w| w.railway.trains[0].id).unwrap();
                    let held =
                        crate::glue::contraptions::actors::shown_entities(&lv, cargo::key(id, 0));
                    assert!(
                        held.keys().all(|o| *o == [0, 0, 0] || *o == [0, 1, 0]),
                        "{held:?}"
                    );
                });
                assert_eq!(s.entity_data[&SIGN_AT], sign_text());
                assert!(s.dropped.is_empty());
            },
        );
    }

    fn preflight(server: &mut TestServer, cells: &[[i32; 3]]) -> Option<BlockState> {
        let lv = server.level();
        crate::glue::contraptions::preflight_cells(&lv, cells.iter().copied())
    }

    #[test]
    fn preflight_checks_all_carriages_through_server_level() {
        let mut s = TestServer::with_states(&ALL);
        let (air, stone, torch) = (
            s.state("minecraft:air"),
            s.state("minecraft:stone"),
            s.state("minecraft:torch"),
        );
        let front = [[0, 64, 0], [1, 64, 0]];
        let back = [[10, 64, 0], [11, 64, 0]];
        for (p, st) in front
            .iter()
            .zip([stone, torch])
            .chain(back.iter().zip([stone, stone]))
        {
            s.blocks.insert(*p, st);
        }
        let cells: Vec<[i32; 3]> = front.into_iter().chain(back).collect();
        assert_eq!(preflight(&mut s, &cells), Some(air));

        let twice: Vec<[i32; 3]> = cells.iter().copied().chain([front[0]]).collect();
        assert_eq!(preflight(&mut s, &twice), None);

        for y in [MIN_Y - 1, MIN_Y + HEIGHT] {
            s.blocks.insert([20, y, 0], stone);
            assert_eq!(preflight(&mut s, &[[20, y, 0]]), None, "y = {y}");
        }
        s.blocks.insert([20, MIN_Y, 0], stone);
        assert_eq!(preflight(&mut s, &[[20, MIN_Y, 0]]), Some(air));

        s.blocks.insert([100, 64, 100], stone);
        s.unloaded.insert([6, 6]);
        assert_eq!(preflight(&mut s, &[[100, 64, 100]]), None);

        s.blocks.insert([30, 64, 0], air);
        assert_eq!(preflight(&mut s, &[[30, 64, 0]]), None);

        let mut missing = TestServer::with_states(&ALL[1..]);
        let stone = missing.state("minecraft:stone");
        missing.blocks.insert([0, 64, 0], stone);
        assert_eq!(preflight(&mut missing, &[[0, 64, 0]]), None);
    }

    /// `Contraption.removeBlocksFromWorld` for a carriage: a cell taken from under a boiler that
    /// stays makes it read its heat again (`FluidTankBlock.updateShape` from below, by air).
    #[test]
    fn a_carriage_cell_taken_from_under_a_boiler_makes_it_read_its_heat() {
        use crate::glue::fluids::pipes::tests::{TANK_AT, boiler_rig, build_boiler};
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::glue::world::{with_test_world, with_world};
        isolated_assembly(
            "glue::trains::assembly::tests::a_carriage_cell_taken_from_under_a_boiler_makes_it_read_its_heat",
            || {
                let (mut s, world) = boiler_rig();
                with_test_world(world, || {
                    build_boiler(&mut s);
                    let (air, stone) = (s.state("minecraft:air"), s.state("minecraft:stone"));
                    let [x, y, z] = TANK_AT;
                    let car = [([0, 0, 0], car_id(stone))];
                    // Beside the tank: nothing read.
                    s.blocks.insert([x + 1, y, z], stone);
                    let refused = remove_carriage_blocks(
                        &mut s.level(),
                        [x + 1, y, z],
                        &car,
                        air,
                        &HashSet::new(),
                    );
                    assert!(refused.is_empty());
                    assert_eq!(with_world(|w| w.take_heat_checks(0)), Some(vec![]));
                    // Under it, refused (left standing): nothing read either.
                    let below = [x, y - 1, z];
                    let standing = HashSet::from([below]);
                    let refused =
                        remove_carriage_blocks(&mut s.level(), below, &car, air, &standing);
                    assert_eq!(refused, standing);
                    assert_eq!(with_world(|w| w.take_heat_checks(0)), Some(vec![]));
                    // Under it, taken: the boiler reads its heat.
                    let refused =
                        remove_carriage_blocks(&mut s.level(), below, &car, air, &HashSet::new());
                    assert!(refused.is_empty());
                    assert_eq!(s.blocks[&below], air);
                    assert_eq!(
                        with_world(|w| w.take_heat_checks(0)),
                        Some(vec![(TANK_AT, 1)])
                    );
                });
            },
        );
    }

    #[test]
    fn remove_carriage_blocks_clears_brittle_first_and_records_refusals() {
        let mut s = TestServer::with_states(&ALL);
        let (air, stone, torch) = (
            s.state("minecraft:air"),
            s.state("minecraft:stone"),
            s.state("minecraft:torch"),
        );
        let (stone_id, torch_id) = (car_id(stone), car_id(torch));
        let origin = [10, 64, 10];
        let car = vec![
            ([0, 0, 0], stone_id),
            ([1, 0, 0], torch_id),
            ([2, 0, 0], stone_id),
        ];
        for (o, id) in &car {
            let st = if *id == torch_id { torch } else { stone };
            s.blocks
                .insert([origin[0] + o[0], origin[1], origin[2]], st);
        }
        s.refuse.insert([12, 64, 10]);

        let refused = remove_carriage_blocks(&mut s.level(), origin, &car, air, &HashSet::new());

        let flags = update_all()
            | BlockUpdateFlags::KNOWN_SHAPE
            | BlockUpdateFlags::SUPPRESS_DROPS
            | BlockUpdateFlags::MOVE_BY_PISTON;
        assert_eq!(
            s.writes,
            vec![
                ([11, 64, 10], air, flags),
                ([10, 64, 10], air, flags),
                ([12, 64, 10], air, flags),
            ]
        );
        assert_eq!(refused, HashSet::from([[12, 64, 10]]));
        assert_eq!(s.blocks[&[10, 64, 10]], air);
        assert_eq!(s.blocks[&[11, 64, 10]], air);
        assert_eq!(s.blocks[&[12, 64, 10]], stone);
        super::super::super::persist::clear();
    }

    #[test]
    fn prune_refused_riders_drops_only_matching_carriage_refused_seats() {
        let origin = [10, 64, 10];
        let mut riders = vec![
            (0, [0, 0, 0], "refused seat"),
            (0, [1, 0, 0], "kept seat"),
            (1, [0, 0, 0], "same offset, other carriage"),
        ];
        prune_refused_riders(origin, &HashSet::from([[10, 64, 10]]), &mut riders, 0);
        assert_eq!(
            riders,
            vec![
                (0, [1, 0, 0], "kept seat"),
                (1, [0, 0, 0], "same offset, other carriage"),
            ]
        );
    }
}
