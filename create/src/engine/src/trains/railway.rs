//! The railway (`GlobalRailwayManager`): the track, stations and signals the world has, the graph built
//! from them, its trains and the tick that runs them.

use super::assembly::AssemblyLength;
use super::awaited::AwaitedStation;
use super::collision::Crash;
use super::motion::Event;
use super::navigation::Nav;
use super::observers::ObserverBlock;
use super::points::EdgePoint;
use super::signals::{Occupancy, SignalBlock, SignalState};
use super::train::{Paces, Run, TrainOnTrack};
use crate::Block;
use crate::config::Server;
use crate::network::{Laid, Network, Place, SignalType, dot};
use crate::schedule::{Inputs, Known, KnownStation, Order, Schedule, station_matches};
use crate::track::{TrackShape, TrackType};
use crate::track_curves::Curves;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

/// GlobalStation's name until one is given.
pub const DEFAULT_STATION_NAME: &str = "Track Station";

/// The railway (`GlobalRailwayManager`): its track, stations (with their names) and signals as
/// the world has them, the graph built from them (again only when they or the curves change),
/// its trains and its signals' states (worked out after the trains move, and when signals
/// change).
#[derive(Debug, Default)]
pub struct Railway {
    /// The server's settings, given to each train as they tick.
    pub paces: Paces,
    /// The trains whose stall was cancelled (`Train.cancelStall`), for the glue to have their
    /// actors let go too.
    pub unstalled: Vec<u32>,
    pub(super) assembly_length: AssemblyLength,
    pub tracks: HashMap<Place, TrackShape>,
    /// What other mods' track among them is laid from ([`Railway::lay_track`],
    /// [`Railway::set_materials`]).
    pub(super) laid: Laid,
    /// Each portal track and the track in the other level it is bound to (the block entity's
    /// `boundLocation`).
    pub portals: HashMap<Place, Place>,
    /// The tracks a removed portal track was bound to, for the glue to destroy without drops
    /// (`TrackBlockEntity.remove`).
    pub partners_gone: Vec<Place>,
    pub stations: HashMap<Place, String>,
    /// What Create for Java's railway file told of stations that have yet to take it.
    pub awaited: HashMap<Place, AwaitedStation>,
    /// The parts of Create for Java's railway file that were read, by name.
    pub javas_read: BTreeSet<String>,
    /// The trains of that file that came already, by id; none where this world has no such file.
    pub javas_trains: Option<BTreeSet<u128>>,
    pub signals: HashMap<Place, SignalBlock>,
    /// What each station, signal and track observer picked with its item
    /// (`TrackTargetingBehaviour`), as its block entity keeps it; one with none binds to the
    /// track beside it.
    pub targets: HashMap<Place, crate::network::Target>,
    /// The way a pick turned by a structure should point (`rotatedDirection`), until its track is
    /// there to tell; `turned_settled` are those it was told for, whose block entity the glue
    /// writes.
    pub turned: HashMap<Place, crate::bezier::Vec3>,
    pub turned_settled: Vec<Place>,
    /// Stations in assembly mode (`StationBlock.ASSEMBLING`), each with its assembly
    /// direction (a unit along x or z from its track); no train is sent to them.
    pub assembling: HashMap<Place, [i32; 3]>,
    /// The name of the train last taken apart at a station (`lastDisassembledTrainName`),
    /// given to the next one assembled there.
    pub prev_train_names: HashMap<Place, String>,
    /// The schedules older versions kept here for stations (`getAutoSchedule`), until each is in
    /// its station's slot on disk ([`Self::schedule_moved`]).
    pub auto_schedules: HashMap<Place, Schedule>,
    /// Those of `auto_schedules` that are in their station's slot, and whether a save that may
    /// still be writing ended since.
    pub moved_schedules: HashMap<Place, bool>,
    /// Schedules to drop at a station: one it held as it was taken away, or one its own took the
    /// place of on a train.
    pub dropped_schedules: Vec<(Place, Schedule)>,
    /// Stations taken away, for the glue to drop their map markers.
    pub removed_stations: Vec<Place>,
    /// A station's markers on filled maps, by map id (`MapItemSavedDataMixin`'s table).
    pub station_markers: HashMap<i32, Vec<crate::station_map::Marker>>,
    /// The level's day time and the stations with a redstone signal, as the glue read them
    /// before the tick (the schedules' `TimeOfDayCondition`, `StationPoweredCondition`).
    pub day_time: i64,
    pub powered: std::collections::HashSet<Place>,
    pub trains: Vec<TrainOnTrack>,
    /// The order of the trains' ticks by their ids ([`Railway::turns`]).
    pub(super) waiting_trains: Vec<u32>,
    pub(super) moving_trains: Vec<u32>,
    pub net: Network,
    pub occupancy: Occupancy,
    /// Each boundary side's state (`cachedStates`), and each signal block's light as clients
    /// were last told (its side's state); `lights_changed` holds the blocks to tell them of (None: the
    /// signal is gone).
    pub states: Vec<[SignalState; 2]>,
    /// The graph is new: its sides' states haven't been worked out on it yet.
    pub(super) states_new: bool,
    pub lights: HashMap<Place, SignalState>,
    pub lights_changed: Vec<(Place, Option<SignalState>)>,
    /// How many ticks each light that turned green or yellow still doesn't turn red
    /// (`SignalBlockEntity.switchToRedAfterTrainEntered`).
    pub(super) light_holds: HashMap<Place, u8>,
    /// Signal blocks whose `type` may no longer be their side's, for the glue to set.
    pub signal_types_changed: Vec<Place>,
    /// Trains that met this tick (`collideWithOtherTrains`), for the glue's blast and awards.
    pub crashes: Vec<Crash>,
    /// Track observers as the world has them, the observers each train stands over as of its
    /// last move (`occupiedObservers`), and the observers whose `powered` must change.
    pub observers: HashMap<Place, ObserverBlock>,
    pub(super) occupied: HashMap<u32, Vec<Place>>,
    pub observer_changes: Vec<(Place, bool)>,
    /// The trains over a filtered observer whose cargo its filter lets through, as the glue looked
    /// before the tick ([`Railway::observers_asking`]).
    pub observers_passed: HashSet<(u32, Place)>,
    /// Addon edge points (`create::api::trains::points`) as the world has them (loaded or not, as
    /// the save keeps them), with the cost each charges; their picks are in `targets`. Each binds
    /// as a track observer when the graph is built.
    pub points: HashMap<Place, EdgePoint>,
    /// The addon edge points a train stands over, or did until 3 ticks ago, as track observers
    /// know theirs (`TrackObserver.currentTrain`).
    pub(super) passed: HashMap<Place, super::points::Passed>,
    pub(super) observers_active: bool,
    pub(super) dirty: bool,
    /// How often the graph was built.
    pub builds: u64,
    pub(super) signals_dirty: bool,
    /// The stations whose train was present as of `present_changes` last asked.
    pub(super) present_seen: std::collections::HashSet<Place>,
    /// The revision of each level's curves the graph was built from, by level index.
    curves_seen: Vec<u64>,
    /// The last train id given out ([`Railway::next_id`]), kept with the railway so an id is
    /// never reused, even after its train is taken apart.
    pub last_train_id: u32,
    /// Per-world salt and monotonic counter for generating durable [`TrainOnTrack::key`] values.
    pub train_key_salt: u64,
    pub last_train_key: u64,
}

impl Railway {
    pub fn configure(&mut self, rules: &Server) {
        self.paces = rules.into();
        self.assembly_length = AssemblyLength(rules.max_assembly_length);
    }

    /// Create's own track at `pos`.
    pub fn set_track(&mut self, pos: Place, shape: TrackShape) {
        self.lay_track(pos, shape, None);
    }

    /// Track at `pos`, of another mod's `material` or Create's own.
    pub fn lay_track(&mut self, pos: Place, shape: TrackShape, material: Option<Arc<str>>) {
        let was = match material.clone() {
            Some(m) => self.laid.blocks.insert(pos, m),
            None => self.laid.blocks.remove(&pos),
        };
        if self.tracks.insert(pos, shape) != Some(shape) || was != material {
            self.dirty = true;
        }
    }

    /// What the track already known at `pos` is laid from, when that is another mod's `material`.
    pub fn found_material(&mut self, pos: Place, material: &Arc<str>) {
        if self.tracks.contains_key(&pos) && self.laid.blocks.get(&pos) != Some(material) {
            self.laid.blocks.insert(pos, material.clone());
            self.dirty = true;
        }
    }

    /// The other mods' material of each track block that isn't Create's own, in this game or not.
    pub fn track_materials(&self) -> &HashMap<Place, Arc<str>> {
        &self.laid.blocks
    }

    /// The track materials other mods have in this game, with their track types.
    pub fn set_materials(&mut self, materials: HashMap<Arc<str>, TrackType>) {
        if self.laid.materials != materials {
            self.laid.materials = materials;
            self.dirty |= !self.tracks.is_empty();
        }
    }

    /// A portal track bound to a track of another level, or unbound (`bind`).
    pub fn set_portal(&mut self, pos: Place, bound: Option<Place>) {
        let old = match bound {
            Some(b) => self.portals.insert(pos, b),
            None => self.portals.remove(&pos),
        };
        if old != bound {
            self.dirty = true;
        }
    }

    pub fn add_station(&mut self, pos: Place) {
        if !self.stations.contains_key(&pos) {
            let name = self.awaited_name(pos);
            let name = name.unwrap_or_else(|| DEFAULT_STATION_NAME.to_owned());
            self.stations.insert(pos, name);
            self.dirty = true;
        }
    }

    /// A track, station, signal, track observer or addon edge point at `pos` is gone.
    pub fn remove(&mut self, pos: Place) {
        let moved = self.moved_schedules.remove(&pos).is_some();
        if let Some(s) = self.auto_schedules.remove(&pos).filter(|_| !moved) {
            self.dropped_schedules.push((pos, s));
        }
        let point = self.points.remove(&pos).is_some();
        self.remove_points(pos, None);
        self.laid.blocks.remove(&pos);
        self.passed.remove(&pos);
        self.net.set_point_penalty(pos, None);
        let bound = self.portals.remove(&pos);
        self.partners_gone.extend(bound);
        if self.tracks.remove(&pos).is_some() || bound.is_some() || point {
            self.dirty = true;
        }
    }

    /// Whether a station, signal or track observer is known at `pos` whose block isn't the one
    /// that `stands` there.
    pub fn lacks_block(&self, pos: Place, stands: Option<Block>) -> bool {
        (stands != Some(Block::TrackStation) && self.stations.contains_key(&pos))
            || (stands != Some(Block::TrackSignal) && self.signals.contains_key(&pos))
            || (stands != Some(Block::TrackObserver) && self.observers.contains_key(&pos))
    }

    /// The file has a station, signal or track observer at `pos` that the world, in which `stands`
    /// is there, was written without: it goes, and what a station held went with its block.
    pub fn lose_points(&mut self, pos: Place, stands: Option<Block>) {
        if stands != Some(Block::TrackStation) {
            self.schedule_was_moved(pos);
        }
        self.remove_points(pos, stands);
    }

    /// The station, signal and track observer at `pos` go, but the one that `stands`.
    fn remove_points(&mut self, pos: Place, stands: Option<Block>) {
        let point = |b| {
            matches!(
                b,
                Block::TrackStation | Block::TrackSignal | Block::TrackObserver
            )
        };
        if !stands.is_some_and(point) && !self.points.contains_key(&pos) {
            self.targets.remove(&pos);
            self.turned.remove(&pos);
        }
        if stands != Some(Block::TrackSignal) {
            self.light_holds.remove(&pos);
            if self.signals.remove(&pos).is_some() {
                self.dirty = true;
                if self.lights.remove(&pos).is_some() {
                    self.lights_changed.push((pos, None));
                }
            }
        }
        if stands != Some(Block::TrackObserver) && self.observers.remove(&pos).is_some() {
            self.dirty = true;
        }
        if stands != Some(Block::TrackStation) {
            self.assembling.remove(&pos);
            self.prev_train_names.remove(&pos);
            self.awaited.remove(&pos);
            if let Some(name) = self.stations.remove(&pos) {
                self.removed_stations.push(pos);
                self.station_gone(pos, &name);
                self.dirty = true;
            }
        }
    }

    /// The station `name` at `pos` is no longer the one its trains know: one that stands there has
    /// left it, and one on its way there finds none (`Train.getCurrentStation`,
    /// `TrackTargetingBehaviour.destroy`). Another one put there is a new one.
    pub(super) fn station_gone(&mut self, pos: Place, name: &str) {
        for t in &mut self.trains {
            if t.train.at_station == Some(pos) {
                t.train.at_station = None;
            }
            if let Some(nav) = t.train.nav.as_mut().filter(|n| n.bound_for() == Some(pos)) {
                nav.gone = Some(name.to_owned());
            }
        }
    }

    /// Trains loaded at a station that is gone (older versions kept them there) stand at none.
    pub fn leave_lost_stations(&mut self) {
        for t in &mut self.trains {
            if (t.train.at_station).is_some_and(|p| !self.stations.contains_key(&p)) {
                t.train.at_station = None;
            }
        }
    }

    /// The schedule an older version kept for the station at `pos` is in its slot now. It stays
    /// here until the slot is on disk.
    pub fn schedule_moved(&mut self, pos: Place) {
        self.moved_schedules.insert(pos, false);
    }

    /// The station at `pos` was loaded with a slot of its own: what it holds is all it has.
    pub fn schedule_was_moved(&mut self, pos: Place) {
        self.moved_schedules.remove(&pos);
        self.auto_schedules.remove(&pos);
    }

    /// A world save ended, `flushed` to the disk or maybe still being written: the schedules its
    /// stations' slots have on disk go from here. Whether any did.
    pub fn slots_saved(&mut self, flushed: bool) -> bool {
        let before = self.auto_schedules.len();
        self.moved_schedules.retain(|pos, saved| {
            if flushed || std::mem::replace(saved, true) {
                self.auto_schedules.remove(pos);
                return false;
            }
            true
        });
        self.auto_schedules.len() < before
    }

    /// Whether the schedule kept here for the station at `pos` is still to go into its slot.
    pub fn schedule_waits(&self, pos: Place) -> bool {
        self.auto_schedules.contains_key(&pos) && !self.moved_schedules.contains_key(&pos)
    }

    /// A train just assembled: what it stands over is looked at (`StationBlockEntity.assemble`'s
    /// `collectInitiallyOccupiedSignalBlocks`), so that a track observer or an addon edge point
    /// under it knows it before it first moves.
    pub fn add_train(&mut self, train: TrainOnTrack) {
        let id = train.id;
        self.trains.push(train);
        self.occupy_observers(|t| t.id == id);
    }

    /// `Train.invalid`: train `id` goes. The next tick runs even with no train left, so that the
    /// signals and observers it held and the station it stood at hear of it.
    pub fn remove_train(&mut self, id: u32) -> Option<TrainOnTrack> {
        let i = self.trains.iter().position(|t| t.id == id)?;
        self.occupied.remove(&id);
        self.signals_dirty = true;
        Some(self.trains.remove(i))
    }

    /// The next train id: the counter goes up only, so an id is not reused in a session (nor
    /// after a reload, which keeps the counter).
    pub fn next_id(&mut self) -> u32 {
        self.last_train_id = self.last_train_id.wrapping_add(1);
        self.last_train_id
    }

    /// Generates a fresh, non-zero durable train key distinct from every train currently in the
    /// railway. `salt` comes from the glue (the level's random) the first time a key is made; it is
    /// persisted with `last_train_key` so keys remain distinct across reloads as well.
    pub fn next_key(&mut self, salt: u64) -> u128 {
        if self.train_key_salt == 0 {
            // Avoid 0 so a persisted salt is always distinguishable from unset.
            self.train_key_salt = if salt == 0 {
                0x9E37_79B9_7F4A_7C15
            } else {
                salt
            };
        }
        loop {
            self.last_train_key = self.last_train_key.wrapping_add(1);
            if self.last_train_key == 0 {
                self.last_train_key = 1;
            }
            // Mix salt and sequence into a non-zero 128-bit key (v4-style layout).
            let hi =
                self.train_key_salt ^ (self.last_train_key.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let lo = self.last_train_key.wrapping_mul(0xBF58_476D_1CE4_E5B9)
                ^ self.train_key_salt.rotate_left(27);
            let key = (u128::from(hi) << 64) | u128::from(lo);
            if key != 0 && !self.trains.iter().any(|t| t.key == key) {
                return key;
            }
        }
    }

    /// Whether a level's `curves` are not the revision the graph was built from.
    fn curves_changed<'a>(&self, mut curves: impl Iterator<Item = (usize, &'a Curves)>) -> bool {
        curves.any(|(dim, c)| c.revision != self.curves_seen.get(dim).copied().unwrap_or(0))
    }

    /// The trains with a carriage in level `dim` (`Carriage.entities` has it), for the glue's
    /// per-level passes: a train across a portal is in both levels.
    pub fn present_in(&self, dim: usize) -> impl Iterator<Item = &TrainOnTrack> {
        self.trains
            .iter()
            .filter(move |t| t.train.in_levels().any(|d| d == dim))
    }

    /// The trains whose first wheel is in level `dim`, for passes that treat a train once: its
    /// schedule's probes, its signal lead.
    pub fn homed_in(&self, dim: usize) -> impl Iterator<Item = &TrainOnTrack> {
        self.trains
            .iter()
            .filter(move |t| t.level(&self.net) == dim)
    }

    /// Whether [`Railway::ensure`] would build the graph again.
    pub fn stale<'a>(&self, curves: impl Iterator<Item = (usize, &'a Curves)>) -> bool {
        self.dirty || self.curves_changed(curves)
    }

    /// Builds the graph again if track, stations, signals, observers, addon edge points' places
    /// or picks, or `curves` (each level's, by its index) changed (`revision`): trains are found
    /// on it again, and those navigating go on along their path, or look for one where it no longer
    /// leads to their station. An edge point's new cost
    /// alone builds nothing ([`Railway::set_point`]).
    pub fn ensure<'a>(
        &mut self,
        curves: impl Iterator<Item = (usize, &'a Curves)> + Clone,
    ) -> bool {
        if !self.dirty && !self.curves_changed(curves.clone()) {
            return false;
        }
        for t in &mut self.trains {
            t.train.remember(&self.net);
            t.way.forget();
        }
        let known = self.known_states();
        let mut stations: Vec<Place> = self.stations.keys().copied().collect();
        stations.sort_unstable();
        let mut signals: Vec<(Place, SignalType)> =
            self.signals.iter().map(|(p, s)| (*p, s.kind)).collect();
        // A side keeps its type when another signal joins it (`blockEntityAdded`).
        signals.sort_unstable_by_key(|(p, _)| (self.net.signal_side(*p).is_none(), *p));
        let build = |r: &Railway| {
            Network::build_world(
                &r.tracks,
                &r.laid,
                curves.clone(),
                &r.portals,
                &stations,
                &signals,
                &r.targets,
            )
        };
        self.net = build(self);
        if self.settle_turned() {
            self.net = build(self);
        }
        // The points bound on the old graph first (as signals keep their side): a point placed
        // later never pushes one out of its place.
        let points = self.points_to_bind();
        let mut observers: Vec<Place> = self.observers.keys().copied().collect();
        observers.sort_unstable();
        self.net
            .bind_observers(&self.tracks, &observers, &self.targets);
        // Then addon edge points, each with its cost, where no point stands already.
        self.net.bind_points(&self.tracks, &points, &self.targets);
        self.hold_points();
        self.dirty = false;
        self.builds += 1;
        self.signals_dirty = true;
        for (dim, c) in curves {
            if self.curves_seen.len() <= dim {
                self.curves_seen.resize(dim + 1, 0);
            }
            self.curves_seen[dim] = c.revision;
        }
        self.keep_states(&known);
        self.states_new = true;
        self.follow_signal_types();
        self.refresh_forced();
        self.occupancy.fill(&self.net, &[]);
        for i in 0..self.trains.len() {
            let was = self.trains[i].train.bound;
            let navigating = self.trains[i].train.nav.is_some();
            let bound = self.trains[i].train.bind(&self.net);
            if bound != was {
                self.trains[i].fresh = true;
            }
            if !bound {
                if navigating && self.trains[i].train.nav.is_none() {
                    self.trains[i].runtime.interrupted();
                }
                continue;
            }
            let resumed = navigating && self.trains[i].train.resume(&self.net);
            let lost = self.trains[i].train.nav.as_ref().filter(|_| !resumed);
            if let Some(station) = lost.map(|n| n.station) {
                let target: Vec<usize> = self.station_index(station).into_iter().collect();
                let reserved = std::mem::take(&mut self.trains[i].train.reserved);
                if self.navigate(i, &target) {
                    self.trains[i].train.hold_on_route(&self.net, reserved);
                } else {
                    self.trains[i].cancel_navigation();
                }
            }
            self.trains[i].train.settle_announce();
        }
        // `updateSignalBlocks`: what each train stands over on the new graph.
        self.occupy_observers(|_| true);
        true
    }

    /// The turned picks whose track is there now: one that points the other way along it takes
    /// its other direction (`createEdgePoint`). Whether any did.
    fn settle_turned(&mut self) -> bool {
        let mut flipped = false;
        let (net, tracks, targets) = (&self.net, &self.tracks, &mut self.targets);
        let settled = &mut self.turned_settled;
        self.turned.retain(|place, turned| {
            let Some(target) = targets.get_mut(place) else {
                return true;
            };
            let Some(way) = net.pick_direction(tracks, place.dim, target) else {
                return true;
            };
            if dot(way, *turned) < -0.85 {
                target.front = !target.front;
                flipped = true;
            }
            settled.push(*place);
            false
        });
        flipped
    }

    /// The index of a station on the graph.
    pub fn station_index(&self, pos: Place) -> Option<usize> {
        self.net.stations.iter().position(|(p, _)| *p == pos)
    }

    /// The stations whose names match a schedule's filter (none in assembly mode:
    /// `GlobalStation.assembling`).
    pub fn matching(&self, filter: &str) -> Vec<usize> {
        self.net
            .stations
            .iter()
            .enumerate()
            .filter(|(_, (p, _))| {
                !self.assembling.contains_key(p)
                    && self
                        .stations
                        .get(p)
                        .is_some_and(|name| station_matches(filter, name))
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// Tells the owner of train `i` why its schedule's `order` leads nowhere (`start` of
    /// `DestinationInstruction`, `DeliverPackagesInstruction` and `FetchPackagesInstruction`).
    /// One derailed by its couplings has told of that.
    pub(super) fn tell_unanswered(&mut self, i: usize, order: &Order) {
        if self.trains[i].train.derailed {
            return;
        }
        let status = &self.trains[i].train.status;
        let matched = !status.navigation_failing()
            && match order {
                Order::Navigate(filter) => self.names_a_station(i, filter),
                _ => true,
            };
        let status = &mut self.trains[i].train.status;
        match order {
            Order::Navigate(filter) if !matched => status.failed_navigation_no_target(filter),
            Order::Navigate(_) | Order::NavigateTo(_) => status.failed_navigation(),
            Order::NoConductor => status.missing_conductor(),
            Order::NoPackageTarget(address) => status.failed_package_no_target(address),
            Order::Nothing | Order::Throttle(_) => {}
        }
    }

    /// Whether `filter` names a station on the track train `i` is on, open or not.
    fn names_a_station(&self, i: usize, filter: &str) -> bool {
        let named =
            |p: &Place| (self.stations.get(p)).is_some_and(|name| station_matches(filter, name));
        (self.net.stations.iter()).any(|(p, at)| named(p) && self.on_track_of(i, at.edge))
    }

    /// Whether `edge` is of the track train `i` is on (`train.graph`).
    fn on_track_of(&self, i: usize, edge: usize) -> bool {
        self.trains[i].train.points.first().is_some_and(|&here| {
            let there = crate::graph::Point { edge, ..here };
            self.net.graph.joins(&[here, there])
        })
    }

    /// Those of `stations` that are on the track the train `id` is on: all that a delivery or
    /// fetching of packages looks at (`train.graph.getPoints(EdgePointType.STATION)`).
    pub fn stations_of(&self, id: u32, mut stations: Vec<Place>) -> Vec<Place> {
        let train = self.trains.iter().position(|t| t.id == id);
        stations.retain(|p| {
            let at = self.net.stations.iter().find(|(s, _)| s == p);
            train
                .zip(at)
                .is_some_and(|(i, (_, at))| self.on_track_of(i, at.edge))
        });
        stations
    }

    /// The stations on track, for a schedule's editor held at `from`.
    pub fn known_stations(&self, from: [f64; 3]) -> Vec<KnownStation> {
        let networks = self.net.graph.networks();
        (self.net.stations.iter())
            .filter_map(|(p, at)| {
                let d = [0.5, 0.0, 0.5];
                let far: f64 = (0..3)
                    .map(|i| (f64::from(p.pos[i]) + d[i] - from[i]).powi(2))
                    .sum();
                Some(KnownStation {
                    name: self.stations.get(p)?.clone(),
                    distance: far.sqrt() as i32,
                    network: networks[self.net.graph.edges[at.edge].from],
                })
            })
            .collect()
    }

    /// Whether a tick has nothing to do: no trains, no signal changed, and nothing for clients;
    /// with signals or addon edge points, track or curves changed builds the graph (once) for
    /// their states and places.
    pub fn idle<'a>(&self, curves: impl Iterator<Item = (usize, &'a Curves)>) -> bool {
        self.trains.is_empty()
            && !self.signals_dirty
            && !self.observers_active
            && self.light_holds.is_empty()
            && self.lights_changed.is_empty()
            && self.signal_types_changed.is_empty()
            && self.observer_changes.is_empty()
            // Signals and edge points stand on the graph as soon as it is built, trains or not.
            && ((self.signals.is_empty() && self.points.is_empty())
                || (!self.dirty && !self.curves_changed(curves)))
    }

    /// The trains in the order they tick: the longest waiting at a signal first, so that each gets
    /// its turn (`GlobalRailwayManager.tickTrains`).
    fn turns(&mut self) -> Vec<usize> {
        let mut at: HashMap<u32, usize> = (self.trains.iter().enumerate())
            .map(|(i, t)| (t.id, i))
            .collect();
        let mut turns = Vec::with_capacity(self.trains.len());
        for list in [&mut self.waiting_trains, &mut self.moving_trains] {
            list.retain(|id| at.remove(id).map(|i| turns.push(i)).is_some());
        }
        for (i, t) in self.trains.iter().enumerate() {
            if at.contains_key(&t.id) {
                self.moving_trains.push(t.id);
                turns.push(i);
            }
        }
        turns
    }

    /// After the tick: a train past the signal it waited at goes behind the moving ones, one that
    /// began to wait behind the waiting. (Create's stand at the signal itself and pass it as soon as
    /// it lets them; these keep their turn for the bit that is left.)
    fn queue_turns(&mut self, turns: &[usize]) {
        let (was_waiting, was_moving) = turns.split_at(self.waiting_trains.len());
        let split = |of: &[usize], waited: bool| {
            let trains = of.iter().map(|&i| &self.trains[i]);
            let (waiting, moving): (Vec<_>, Vec<_>) = trains.partition(|t| {
                let waits = |n: &Nav| n.signal.is_some() || waited && n.at_signal;
                t.train.nav.as_ref().is_some_and(waits)
            });
            [waiting, moving].map(|l| l.into_iter().map(|t| t.id).collect::<Vec<_>>())
        };
        let [mut waiting, passed] = split(was_waiting, true);
        let [began, mut moving] = split(was_moving, false);
        waiting.extend(began);
        moving.extend(passed);
        (self.waiting_trains, self.moving_trains) = (waiting, moving);
    }

    /// A tick of every train: schedules give orders, navigating trains drive, those whose
    /// controls are held drive by hand, the others coast to a stop; then the signals' states.
    /// Nothing is done without trains unless a signal changed.
    pub fn tick(&mut self, events: &mut Vec<Event>) {
        self.tick_with(events, Known::NONE);
    }

    /// Like [`Self::tick`], with the schedule conditions and instructions of other mods that are
    /// `known`.
    pub fn tick_with(&mut self, events: &mut Vec<Event>, known: Known) {
        events.clear();
        self.tick_light_holds();
        if self.trains.is_empty() && !self.signals_dirty && !self.observers_active {
            return;
        }
        self.signals_dirty = false;
        // Observers: `tickPoints(true)`, then each train keeps those it stands over alive
        // (`tickOccupiedObservers` in `earlyTick`, before it moves).
        let watched = !self.observers.is_empty() || !self.points.is_empty();
        if watched {
            self.tick_observers();
            self.keep_observers_alive();
        }
        for t in &mut self.trains {
            t.train.paces = self.paces;
        }
        self.occupancy.fill(&self.net, &self.trains);
        let turns = self.turns();
        for &i in &turns {
            // `Train.tick`: `graph == null`.
            if !self.trains[i].train.bound || self.trains[i].train.crashed {
                continue;
            }
            let Some(schedule) = self.trains[i].schedule.take() else {
                continue;
            };
            let t = &mut self.trains[i];
            let inputs = Inputs {
                idle_cargo: t.idle,
                day_time: self.day_time,
                players: t.players,
                powered: t
                    .train
                    .at_station
                    .is_some_and(|p| self.powered.contains(&p)),
                conductor: t.has_conductor(true) || t.has_conductor(false),
            };
            let probes = std::mem::take(&mut t.probes);
            // `ScheduleRuntime.tick`: nothing while `train.derailed`.
            let order = if t.train.derailed {
                Order::Nothing
            } else {
                t.runtime
                    .tick_with(&schedule, t.train.nav.is_some(), inputs, &probes, known)
            };
            t.probes = probes;
            // `tickIdleCargoTracker`, once the conditions have looked.
            t.idle = t.idle.saturating_add(1);
            // Whoever holds the throttle drives, also with the schedule resumed by somebody else: it
            // looks for its way once they let go. (Create's sets off each tick and pulls against them.)
            let order = match order {
                Order::Navigate(_) | Order::NavigateTo(_)
                    if t.train.manual.is_some_and(|m| m.throttle != 0.0) =>
                {
                    Order::Nothing
                }
                order => order,
            };
            if let Order::Throttle(p) = order {
                // `ChangeThrottleInstruction`: `train.throttle`.
                t.train.set_throttle(p);
            }
            if matches!(order, Order::NoConductor | Order::NoPackageTarget(_)) {
                self.tell_unanswered(i, &order);
            }
            if let Order::Navigate(filter) = &order {
                let targets = self.matching(filter);
                let here = self.trains[i].train.at_station;
                if here.is_some_and(|h| {
                    self.stations
                        .get(&h)
                        .is_some_and(|n| station_matches(filter, n))
                }) {
                    self.trains[i].train.status.successful_navigation();
                    self.trains[i].runtime.already_there(&schedule);
                    self.trains[i].idle = 0;
                } else if self.navigate(i, &targets) {
                    self.trains[i].train.status.successful_navigation();
                    self.trains[i].runtime.started();
                } else {
                    self.trains[i].runtime.no_path();
                    self.tell_unanswered(i, &order);
                }
            }
            if let Order::NavigateTo(stations) = &order {
                let here = self.trains[i].train.at_station;
                let targets = self.open_stations(stations);
                if here.is_some_and(|h| stations.contains(&h)) {
                    self.trains[i].train.status.successful_navigation();
                    self.trains[i].runtime.already_there(&schedule);
                    self.trains[i].idle = 0;
                } else if self.navigate(i, &targets) {
                    self.trains[i].train.status.successful_navigation();
                    self.trains[i].runtime.started();
                } else {
                    self.trains[i].runtime.no_path();
                    self.tell_unanswered(i, &order);
                }
            }
            // `Navigation.tick`, after the runtime's: a path needs a driver at the end it
            // goes toward, not merely anywhere on the train. Losing that one cancels the
            // trip and interrupts it; a paused driver is exempt.
            let t = &mut self.trains[i];
            let behind = t.train.nav.as_ref().map(|n| n.behind);
            if let Some(behind) = behind.filter(|_| !t.runtime.paused) {
                if t.has_conductor(!behind) {
                    t.train.status.found_conductor();
                } else {
                    if behind && t.has_conductor(true) {
                        t.train.status.missing_correct_conductor();
                    } else {
                        t.train.status.missing_conductor();
                    }
                    t.cancel_navigation();
                }
            }
            self.trains[i].schedule = Some(schedule);
        }
        for &i in &turns {
            let t = &mut self.trains[i];
            let was = t.train.running_speed();
            let probes = std::mem::take(&mut t.probes);
            let to_go = t.train.nav.as_ref().map(|n| (n.distance, n.ticks_waiting));
            let mut run = t.train.tick(&self.net, &mut self.occupancy, t.id);
            // `Train.tick` looks at the track under a train that stands, too.
            if run == Run::Still && t.train.on_other_track(&self.net.graph) {
                if t.train.nav.take().is_some() {
                    t.train.reserved.clear();
                    run = Run::Blocked;
                } else {
                    t.train.status.end_of_track();
                }
            }
            if run != Run::Still || was != 0.0 || t.train.presence.iter().any(|p| p.len() > 1) {
                t.train.manage_entities(&self.net.graph);
            }
            match run {
                Run::Arrived => {
                    t.idle = 0;
                    if let Some(s) = &t.schedule {
                        t.runtime.arrived(s);
                    }
                }
                Run::Blocked | Run::Derailed => t.runtime.interrupted(),
                _ if to_go.is_some() && t.train.nav.is_none() => t.runtime.interrupted(),
                _ => {}
            }
            match run {
                Run::Blocked => t.train.status.end_of_track(),
                Run::Derailed => t.train.status.high_stress(),
                _ if t.train.running_speed() != 0.0 => t.train.status.track_ok(),
                _ => {}
            }
            if run != Run::Still || was != 0.0 {
                events.push(Event {
                    id: t.id,
                    run,
                    started: was == 0.0 && t.train.running_speed() != 0.0,
                    accelerating: was != t.train.running_speed(),
                });
            }
            self.reroute(i, to_go, &probes, known);
        }
        self.queue_turns(&turns);
        self.collide();
        if watched {
            // The listeners as each moving train ran, then `tickPoints(false)`; the blocks
            // whose light changed are told (`TrackObserverBlockEntity.tick`).
            let moved: Vec<u32> = events.iter().map(|e| e.id).collect();
            self.occupy_observers(|t| moved.contains(&t.id));
            self.observers_active = self.tick_observers();
            for (p, o) in self.observers.iter_mut() {
                let lit = o.activated > 0;
                if lit != o.lit {
                    o.lit = lit;
                    self.observer_changes.push((*p, lit));
                }
            }
        } else {
            self.observers_active = false;
        }
        self.tick_signal_states();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::Target;
    use crate::schedule::{Condition, Entry, Instruction, State, TimeUnit};
    use crate::trains::Manual;
    use crate::trains::assembly::layout;
    use crate::trains::carriage::Bogey;
    use crate::trains::dimensional::Dimensional;
    use crate::trains::drawn::Drawn;
    use crate::trains::geometry::{length, sub};
    use crate::trains::motion::Pose;
    use crate::trains::navigation::Control;
    use crate::trains::status::Said;
    use crate::trains::test_support::{
        assemble, at, l_curves, l_shape, portal_railway, push, straight, structure,
    };
    use crate::trains::train::Train;

    #[test]
    fn a_scheduled_train_shuttles_between_stations() {
        let mut r = l_shape();
        r.add_station(at([-30, 64, 1]));
        r.add_station(at([11, 64, 40]));
        r.stations.insert(at([-30, 64, 1]), "West".into());
        r.stations.insert(at([11, 64, 40]), "South".into());
        r.ensure(std::iter::once((0, &l_curves())));
        let i = assemble(&mut r, &[[-30, 64, 0]], [1.0, 0.0, 0.0]);
        r.trains[i].train.at_station = Some(at([-30, 64, 1]));
        r.trains[i].schedule = Some(Schedule {
            entries: vec![
                Entry::station(
                    "South",
                    vec![vec![Condition::Delay {
                        value: 2,
                        unit: TimeUnit::Seconds,
                    }]],
                ),
                Entry::station(
                    "W*",
                    vec![vec![Condition::Delay {
                        value: 2,
                        unit: TimeUnit::Seconds,
                    }]],
                ),
            ],
            cyclic: true,
            saved_progress: 0,
        });
        let mut events = Vec::new();
        let mut visits = Vec::new();
        for _ in 0..3000 {
            r.tick(&mut events);
            if events.iter().any(|e| e.run == Run::Arrived) {
                visits.push(r.trains[i].train.at_station.unwrap());
            }
        }
        assert!(visits.len() >= 4, "{visits:?}");
        assert_eq!(visits[0], at([11, 64, 40]));
        assert_eq!(visits[1], at([-30, 64, 1]));
        assert_eq!(visits[2], at([11, 64, 40]));
    }

    /// Another mod's instruction, asked before each tick it is due in, sends the train to the
    /// station it names, waits there on its conditions, and goes on.
    #[test]
    fn a_scheduled_train_goes_where_another_mod_s_instruction_sends_it() {
        use crate::schedule::{Entry, Instruction, Part, Probes, Start};
        let mut r = l_shape();
        let (west, south) = (at([-30, 64, 1]), at([11, 64, 40]));
        for (station, name) in [(west, "West"), (south, "South")] {
            r.add_station(station);
            r.stations.insert(station, name.into());
        }
        r.ensure(std::iter::once((0, &l_curves())));
        let i = assemble(&mut r, &[[-30, 64, 0]], [1.0, 0.0, 0.0]);
        r.trains[i].train.at_station = Some(west);
        let go = Entry {
            instruction: Instruction::Addon(Part::new("m:go", Vec::new())),
            conditions: vec![vec![Condition::Delay {
                value: 2,
                unit: TimeUnit::Seconds,
            }]],
        };
        r.trains[i].schedule = Some(Schedule {
            entries: vec![go],
            ..Schedule::default()
        });
        let known = Known {
            instruction: &|id: &str| (id == "m:go").then_some(true),
            ..Known::NONE
        };
        let (mut events, mut visits, mut asked) = (Vec::new(), Vec::new(), 0);
        for _ in 0..3000 {
            r.trains[i].probes = Probes::default();
            if r.trains[i].start_wanted(known) {
                asked += 1;
                let south_next =
                    r.trains[i].train.at_station != Some(south) && visits.last() != Some(&south);
                r.trains[i].probes.start = Some(if south_next {
                    Start::Named("Sou*".into())
                } else {
                    Start::To(vec![west])
                });
            }
            r.tick_with(&mut events, known);
            if events.iter().any(|e| e.run == Run::Arrived) {
                visits.push(r.trains[i].train.at_station.unwrap());
            }
        }
        assert!(visits.len() >= 3, "{visits:?}");
        assert_eq!(visits[..3], [south, west, south]);
        assert!(asked >= visits.len() && asked < 200, "{asked}");
        assert!(!r.trains[i].runtime.paused);

        // Asked only when the answer is acted on: not on its way while it isn't to look for it
        // again, nor off the track or crashed.
        let t = &mut r.trains[i];
        t.runtime = crate::schedule::Runtime::for_schedule(t.schedule.as_ref().unwrap(), false);
        let nav = t.train.nav.take();
        assert!(t.start_wanted(known));
        t.train.bound = false;
        assert!(!t.start_wanted(known));
        t.train.bound = true;
        t.train.crashed = true;
        assert!(!t.start_wanted(known));
        t.train.crashed = false;
        t.train.nav = nav;
        if let Some(nav) = &mut t.train.nav {
            nav.distance = 50.0;
            nav.cross = false;
            assert!(!t.start_wanted(known));
        }
    }

    #[test]
    fn a_train_that_crossed_a_portal_stays_the_stations_train_and_departs_by_schedule() {
        let mut r = portal_railway();
        let (home, far) = (
            at([5, 64, 1]),
            Place {
                dim: 1,
                pos: [130, 64, 1],
            },
        );
        r.add_station(home);
        r.add_station(far);
        r.stations.insert(home, "Home".into());
        r.stations.insert(far, "Far".into());
        let curves = Curves::default();
        r.ensure([(0, &curves), (1, &curves)].into_iter());
        let i = assemble(&mut r, &[[30, 64, 0]], [1.0, 0.0, 0.0]);
        let delay = || {
            vec![vec![Condition::Delay {
                value: 2,
                unit: TimeUnit::Seconds,
            }]]
        };
        r.trains[i].schedule = Some(Schedule {
            entries: vec![
                Entry::station("Far", delay()),
                Entry::station("Home", delay()),
            ],
            cyclic: true,
            saved_progress: 0,
        });
        let mut events = Vec::new();
        let mut visits = Vec::new();
        for _ in 0..4000 {
            r.tick(&mut events);
            if events.iter().any(|e| e.run == Run::Arrived) {
                visits.push(r.trains[i].train.at_station.unwrap());
                if visits.len() == 1 {
                    // Track laid elsewhere: the graph is built again with the train across it.
                    r.set_track(at([-60, 64, 30]), TrackShape::Xo);
                    assert!(r.ensure([(0, &curves), (1, &curves)].into_iter()));
                    assert!(r.trains[i].train.bound);
                    assert_eq!(r.present_train(far).map(|p| p.id), Some(r.trains[i].id));
                }
            }
            if visits.len() == 2 {
                break;
            }
        }
        assert_eq!(visits, [far, home]);
        assert_eq!(r.present_train(home).map(|p| p.id), Some(r.trains[i].id));
        assert!(r.present_train(far).is_none());
    }

    fn build(r: &mut Railway) {
        r.ensure(std::iter::once((0, &Curves::default())));
    }

    /// A train standing at a station on a straight track, and that station.
    fn train_at_a_station() -> (Railway, usize, Place) {
        let station = at([10, 64, 2]);
        let mut r = straight(80);
        r.add_station(station);
        r.set_target(station, Some(pick([10, 64, 0])));
        build(&mut r);
        let i = assemble(&mut r, &[[10, 64, 0]], [1.0, 0.0, 0.0]);
        r.trains[i].train.at_station = Some(station);
        assert!(r.present_train(station).is_some());
        (r, i, station)
    }

    fn pick(track: [i32; 3]) -> Target {
        Target {
            track,
            front: false,
            bezier: None,
        }
    }

    fn put_back(r: &mut Railway, station: Place) {
        r.add_station(station);
        r.set_target(station, Some(pick([10, 64, 0])));
    }

    #[test]
    fn a_station_put_back_has_no_train_until_one_arrives() {
        for built_between in [false, true] {
            let (mut r, i, station) = train_at_a_station();
            r.remove(station);
            if built_between {
                build(&mut r);
            }
            put_back(&mut r, station);
            build(&mut r);
            assert_eq!(r.trains[i].train.at_station, None);
            assert!(r.present_train(station).is_none() && r.imminent_train(station).is_none());
            // Driven off a little, it finds the station again.
            let mut events = Vec::new();
            for back in [-1.0, 0.0] {
                r.trains[i].train.double_ended = true;
                r.trains[i].train.manual = Some(Manual {
                    throttle: back,
                    ..Manual::default()
                });
                for _ in 0..40 {
                    r.tick(&mut events);
                }
            }
            assert_eq!(r.trains[i].train.speed, 0.0);
            let s = r.station_index(station).unwrap();
            assert!(r.approach(i, &[s]));
            for _ in 0..200 {
                r.tick(&mut events);
            }
            assert_eq!(r.present_train(station).map(|t| t.id), Some(r.trains[i].id));
        }
    }

    #[test]
    fn a_station_picked_onto_other_track_loses_its_train() {
        let (mut r, i, station) = train_at_a_station();
        let turned = Target {
            front: true,
            ..pick([10, 64, 0])
        };
        r.set_target(station, Some(turned));
        assert_eq!(r.trains[i].train.at_station, Some(station));
        r.set_target(station, Some(pick([14, 64, 0])));
        assert_eq!(r.trains[i].train.at_station, None);
    }

    #[test]
    fn a_station_keeps_its_train_while_its_track_is_laid_again() {
        let (mut r, i, station) = train_at_a_station();
        r.remove(at([10, 64, 0]));
        build(&mut r);
        assert!(r.present_train(station).is_none());
        r.set_track(at([10, 64, 0]), TrackShape::Xo);
        build(&mut r);
        assert_eq!(r.present_train(station).map(|t| t.id), Some(r.trains[i].id));
    }

    #[test]
    fn a_train_loaded_at_a_station_that_is_gone_stands_at_none() {
        let (mut r, i, station) = train_at_a_station();
        r.leave_lost_stations();
        assert_eq!(r.trains[i].train.at_station, Some(station));
        r.stations.remove(&station);
        r.leave_lost_stations();
        assert_eq!(r.trains[i].train.at_station, None);
    }

    #[test]
    fn a_train_drives_on_to_where_its_station_was() {
        let mut stops = Vec::new();
        for (put, relaid) in [(false, false), (true, false), (true, true)] {
            let station = at([70, 64, 2]);
            let mut r = straight(120);
            r.add_station(station);
            r.set_target(station, Some(pick([70, 64, 0])));
            build(&mut r);
            let i = assemble(&mut r, &[[5, 64, 0]], [1.0, 0.0, 0.0]);
            r.trains[i].schedule = Some(Schedule {
                entries: vec![Entry {
                    instruction: Instruction::Destination("Track Station".to_owned()),
                    conditions: Vec::new(),
                }],
                cyclic: true,
                saved_progress: 0,
            });
            let s = r.station_index(station).unwrap();
            assert!(r.navigate(i, &[s]));
            r.trains[i].runtime.started();
            let mut events = Vec::new();
            for _ in 0..40 {
                r.tick(&mut events);
            }
            r.remove(station);
            if put {
                build(&mut r);
                r.add_station(station);
                r.set_target(station, Some(pick([70, 64, 0])));
                r.stations.insert(station, "Another".to_owned());
            }
            build(&mut r);
            if relaid {
                r.set_track(at([-60, 64, 30]), TrackShape::Xo);
                build(&mut r);
            }
            assert_eq!(
                r.trains[i].train.nav.as_ref().unwrap().gone.as_deref(),
                Some("Track Station")
            );
            let mut ticks = 0;
            while r.trains[i].train.nav.is_some() {
                assert!(r.imminent_train(station).is_none());
                r.tick(&mut events);
                assert!(!events.iter().any(|e| e.run == Run::Arrived));
                ticks += 1;
                assert!(ticks < 2000, "it never gives up");
            }
            assert_eq!(r.trains[i].runtime.state, State::PreTransit);
            assert_eq!(r.trains[i].train.at_station, None);
            stops.push(r.trains[i].train.points[0].at(&r.net.graph)[0]);
        }
        // 10 blocks past the middle of the station's track.
        assert!(stops.iter().all(|x| (80.0..81.5).contains(x)), "{stops:?}");
    }

    #[test]
    fn a_train_whose_station_went_at_the_end_of_the_track_stops_there() {
        for (last, says) in [(73, "end_of_track"), (120, "")] {
            let station = at([70, 64, 2]);
            let mut r = straight(last);
            r.add_station(station);
            r.set_target(station, Some(pick([70, 64, 0])));
            build(&mut r);
            let i = assemble(&mut r, &[[5, 64, 0]], [1.0, 0.0, 0.0]);
            r.trains[i].train.status.owner = Some(7);
            r.trains[i].schedule = Some(Schedule {
                entries: vec![Entry {
                    instruction: Instruction::Destination("Track Station".to_owned()),
                    conditions: Vec::new(),
                }],
                cyclic: true,
                saved_progress: 0,
            });
            let s = r.station_index(station).unwrap();
            assert!(r.navigate(i, &[s]));
            r.trains[i].runtime.started();
            let mut events = Vec::new();
            for _ in 0..40 {
                r.tick(&mut events);
            }
            r.remove(station);
            build(&mut r);
            for _ in 0..1500 {
                r.tick(&mut events);
            }
            let t = &mut r.trains[i];
            assert_eq!((t.train.speed, t.train.at_station), (0.0, None));
            assert!(t.train.nav.is_none() && !t.train.derailed);
            assert_eq!(t.runtime.state, State::PreTransit);
            let mut said = t.train.status.take();
            assert_eq!(
                said.pop(),
                Some(Said::About("no_match", "Track Station".to_owned()))
            );
            assert_eq!(
                said.contains(&Said::Bad(says)),
                !says.is_empty(),
                "{said:?}"
            );
        }
    }

    #[test]
    fn trains_are_found_again_when_the_graph_is_built_anew() {
        let mut r = l_shape();
        r.add_station(at([11, 64, 40]));
        r.ensure(std::iter::once((0, &l_curves())));
        let i = assemble(&mut r, &[[-30, 64, 0]], [1.0, 0.0, 0.0]);
        let south = r.station_index(at([11, 64, 40])).unwrap();
        assert!(r.navigate(i, &[south]));
        let mut events = Vec::new();
        // Into the turn.
        while r.net.graph.edges[r.trains[i].train.points[0].edge]
            .turn
            .is_none()
        {
            r.tick(&mut events);
        }
        let before = r.trains[i].train.points[0].at(&r.net.graph);
        // Track laid elsewhere: the graph is built again, the train found on it.
        r.set_track(at([-60, 64, 30]), TrackShape::Xo);
        assert!(r.ensure(std::iter::once((0, &l_curves()))));
        let t = &r.trains[i].train;
        assert!(t.bound);
        let after = t.points[0].at(&r.net.graph);
        assert!(length(sub(before, after)) < 1e-6, "{before:?} {after:?}");
        assert!(r.trains[i].train.nav.is_some());
        // Saved and loaded: unbound until the graph is built, then on the curve again.
        r.trains[i].train.remember(&r.net);
        let saved = r.trains[i].clone();
        r.trains.clear();
        r.load_trains(vec![saved], 0x1234_5678_9abc_def0);
        r.ensure(std::iter::once((0, &l_curves())));
        let t = &r.trains[0].train;
        assert!(t.bound);
        let again = t.points[0].at(&r.net.graph);
        assert!(length(sub(before, again)) < 1e-6);
        while !r.trains[0].train.points.is_empty() {
            r.tick(&mut events);
            if events.iter().any(|e| e.run == Run::Arrived) {
                break;
            }
        }
        assert_eq!(r.trains[0].train.at_station, Some(at([11, 64, 40])));
    }

    #[test]
    fn a_train_id_is_never_given_out_twice() {
        let mut r = Railway::default();
        assert_eq!((r.next_id(), r.next_id()), (1, 2));
        // The counter is what the railway saved, not the highest train left.
        r.last_train_id = 41;
        assert_eq!(r.next_id(), 42);
    }

    #[test]
    fn removing_a_portal_track_names_the_track_it_was_bound_to() {
        let mut r = portal_railway();
        let (a, b) = (
            at([40, 64, 0]),
            Place {
                dim: 1,
                pos: [100, 64, 0],
            },
        );
        r.remove(at([10, 64, 0]));
        assert!(r.partners_gone.is_empty());
        r.remove(a);
        assert_eq!(r.partners_gone, [b]);
        assert!(!r.portals.contains_key(&a));
        // The other end's own removal names the first again; the glue finds nothing there.
        r.remove(b);
        assert_eq!(r.partners_gone, [b, a]);
        assert!(r.portals.is_empty());
    }

    const CROSSED: [(TrackShape, TrackShape); 4] = [
        (TrackShape::Xo, TrackShape::Zo),
        (TrackShape::Zo, TrackShape::Xo),
        (TrackShape::Zo, TrackShape::Pd),
        (TrackShape::Pd, TrackShape::Nd),
    ];

    /// A railway with a straight line of `shape` through [8, 64, 8], and that line's step.
    fn line_of(shape: TrackShape) -> (Railway, impl Fn(i32) -> [i32; 3]) {
        let mut r = Railway::default();
        let a = shape.axes()[0].map(|v| v as i32);
        let cell = move |n: i32| [8 + a[0] * n, 64, 8 + a[2] * n];
        for n in -20..=20 {
            r.set_track(at(cell(n)), shape);
        }
        (r, cell)
    }

    #[test]
    fn a_parked_trains_wheels_stay_on_their_line_when_another_crosses_it() {
        for (own, over) in CROSSED {
            let (mut r, cell) = line_of(own);
            let curves = Curves::default();
            r.ensure(std::iter::once((0, &curves)));
            // Wheels at the centres of the cells beside the bogey's.
            let i = assemble(&mut r, &[cell(1)], own.axes()[0]);
            let stood = |r: &Railway| -> Vec<_> {
                let g = &r.net.graph;
                let points = r.trains[i].train.points.iter();
                points
                    .map(|p| (p.at(g), g.direction(p.edge, true)))
                    .collect()
            };
            let before = stood(&r);
            r.set_track(at(cell(0)), own.overlay(over));
            r.ensure(std::iter::once((0, &curves)));
            assert!(r.trains[i].train.bound, "{own:?} {over:?}");
            for (was, is) in before.iter().zip(stood(&r)) {
                assert!(
                    length(sub(was.0, is.0)) < 1.0e-3 && length(sub(was.1, is.1)) < 1.0e-3,
                    "{own:?} {over:?}: {was:?} {is:?}"
                );
            }
        }
    }

    #[test]
    fn a_station_on_a_crossing_serves_the_line_of_its_first_axis() {
        for (own, over) in CROSSED {
            let crossing = own.overlay(over);
            let (mut r, cell) = line_of(own);
            r.set_track(at(cell(0)), crossing);
            let station = at([100, 64, 100]);
            r.add_station(station);
            r.set_target(
                station,
                Some(crate::network::Target {
                    track: cell(0),
                    front: false,
                    bezier: None,
                }),
            );
            r.ensure(std::iter::once((0, &Curves::default())));
            let s = r.station_index(station).expect("bound to the crossing");
            let i = assemble(&mut r, &[cell(-12)], own.axes()[0]);
            let first = crossing.axes()[0] == own.axes()[0];
            assert_eq!(r.navigate(i, &[s]), first, "{own:?} {over:?}");
            for _ in 0..400 {
                r.tick(&mut Vec::new());
            }
            assert_eq!(r.trains[i].train.at_station.is_some(), first);
        }
    }

    const EAST: [f64; 3] = [1.0, 0.0, 0.0];

    fn ensure(r: &mut Railway) {
        let none = Curves::default();
        r.ensure([(0, &none), (1, &none)].into_iter());
    }

    /// Where the level's clients have each carriage.
    fn poses(r: &Railway, i: usize, dim: usize) -> Vec<Option<Pose>> {
        let m = r.trains[i].motion(&r.net, 0, false, dim);
        m.cars.iter().map(|c| c.map(|c| c.pose)).collect()
    }

    /// Where they stand and face, to a thousandth.
    fn stands(r: &Railway, i: usize, dim: usize) -> Vec<Option<[i64; 4]>> {
        poses(r, i, dim)
            .into_iter()
            .map(|p| {
                let Pose { at, yaw, .. } = p?;
                Some([at[0], at[1], at[2], yaw.into()].map(|v| (v * 1000.0).round() as i64))
            })
            .collect()
    }

    #[test]
    fn a_crashed_train_stands_for_its_clients_and_is_not_sent_again() {
        let mut r = straight(100);
        ensure(&mut r);
        let a = assemble(&mut r, &[[20, 64, 0]], EAST);
        assemble(&mut r, &[[50, 64, 0]], EAST);
        r.trains[a].train.speed = 1.0;
        let mut events = Vec::new();
        let mut drawn = Drawn::new(poses(&r, a, 0)[0].unwrap(), 0.0, None);
        let (mut since, mut sends, mut standing) = (0.0, 0, 0);
        for tick in 1..400 {
            r.tick(&mut events);
            since += 1.0;
            let due = (events.iter()).any(|e| e.id == 1 && r.trains[a].due(&r.net, tick, e));
            if due {
                let m = r.trains[a].motion(&r.net, tick, false, 0);
                r.trains[a].sent(tick, &m);
                drawn.correct(m.cars[0].unwrap().pose, 0.0, None, None);
                since = 0.0;
            }
            drawn.tick(since, None);
            if r.trains[a].train.crashed {
                sends += i32::from(due);
                standing += 1;
            }
        }
        assert!(standing > 300);
        assert_eq!(r.trains[a].train.speed, -0.5, "as `Train.crash` leaves it");
        assert_eq!(sends, 1);
        let at = r.trains[a].position(&r.net);
        assert!(length(sub(drawn.at(1.0).at, at)) < 1e-6, "{drawn:?} {at:?}");
    }

    #[test]
    fn a_train_whose_track_is_gone_stands_until_it_is_laid_again() {
        let mut r = straight(100);
        ensure(&mut r);
        let a = assemble(&mut r, &[[20, 64, 0], [16, 64, 0]], EAST);
        r.trains[a].train.speed = 0.5;
        let stood = stands(&r, a, 0);
        let at_track = r.trains[a].position(&r.net);
        r.trains[a].fresh = false;
        for x in 10..30 {
            r.remove(at([x, 64, 0]));
        }
        ensure(&mut r);
        let t = &r.trains[a];
        assert!(t.train.off_track() && t.fresh, "its clients are told");
        assert_eq!(t.position(&r.net), at_track);
        assert_eq!(stands(&r, a, 0), stood);
        assert!(
            poses(&r, a, 0)[0]
                .unwrap()
                .steps
                .iter()
                .all(|s| s.by == [0.0; 3])
        );
        assert_eq!(r.present_in(0).count(), 1);
        let mut events = Vec::new();
        r.tick(&mut events);
        assert!(events.is_empty());
        // Saved and loaded without the track.
        let saved = r.trains_to_save().to_vec();
        let mut saved = saved[0].clone();
        saved.train.points.clear();
        saved.train.presence.clear();
        r.trains.clear();
        r.load_trains(vec![saved], 0x1234_5678_9abc_def0);
        ensure(&mut r);
        assert_eq!(stands(&r, 0, 0), stood);
        assert_eq!(r.present_in(0).count(), 1);
        // Laid again in halves that don't join, then whole.
        for x in (10..30).filter(|x| *x != 18) {
            r.set_track(at([x, 64, 0]), TrackShape::Xo);
        }
        ensure(&mut r);
        assert!(r.trains[0].train.off_track());
        assert_eq!(stands(&r, 0, 0), stood);
        r.set_track(at([18, 64, 0]), TrackShape::Xo);
        ensure(&mut r);
        assert!(!r.trains[0].train.off_track());
        assert_eq!(stands(&r, 0, 0), stood);
        r.tick(&mut events);
        assert!(r.trains[0].train.running_speed() > 0.4, "it runs on");
    }

    #[test]
    fn a_train_half_off_the_track_keeps_its_section() {
        let mut r = straight(200);
        r.add_signal(at([50, 64, 1]), SignalType::Entry, false);
        ensure(&mut r);
        assemble(&mut r, &[[120, 64, 0], [110, 64, 0]], EAST);
        for x in 116..125 {
            r.remove(at([x, 64, 0]));
        }
        ensure(&mut r);
        let t = &r.trains[0].train;
        assert!(t.off_track());
        let section = r.net.section(t.points[0].edge, t.points[0].position);
        r.tick(&mut Vec::new());
        assert!(r.occupancy.occupied_unless(section, 0));
    }

    #[test]
    fn a_train_derailed_by_stress_is_on_the_track_again_once_it_is_relaid_and_a_crashed_one_is_not()
    {
        for crashed in [false, true] {
            let mut r = straight(100);
            ensure(&mut r);
            let a = assemble(&mut r, &[[20, 64, 0]], EAST);
            if crashed {
                r.trains[a].train.crash();
            } else {
                assert!(r.trains[a].train.derail_by_stress(5.0));
            }
            r.remove(at([20, 64, 0]));
            ensure(&mut r);
            assert!(r.trains[a].train.off_track());
            r.set_track(at([20, 64, 0]), TrackShape::Xo);
            ensure(&mut r);
            assert_eq!(r.trains[a].train.off_track(), crashed);
        }
    }

    /// `ScheduleRuntime.tick`: nothing `if (train.derailed)`.
    #[test]
    fn a_derailed_train_s_schedule_rests_and_goes_on_once_it_is_back() {
        use crate::schedule::{Entry, Schedule, State};
        let mut r = straight(600);
        for (x, name) in [(300, "Near"), (500, "Far")] {
            r.add_station(at([x, 64, 1]));
            r.stations.insert(at([x, 64, 1]), name.into());
        }
        ensure(&mut r);
        let a = assemble(&mut r, &[[20, 64, 0]], EAST);
        r.trains[a].conductors = vec![[true, true]];
        let schedule = Schedule {
            entries: vec![Entry::station("Near", Vec::new())],
            cyclic: false,
            saved_progress: 0,
        };
        r.trains[a].set_schedule(schedule, false);
        let mut events = Vec::new();
        for _ in 0..60 {
            r.tick(&mut events);
        }
        assert_eq!(r.trains[a].runtime.state, State::InTransit);
        assert!(r.trains[a].train.derail_by_stress(5.0));
        for _ in 0..300 {
            if r.trains[a].train.speed == 0.0 {
                break;
            }
            r.tick(&mut events);
        }
        let rested = r.trains[a].runtime.clone();
        for _ in 0..200 {
            r.tick(&mut events);
        }
        assert_eq!(r.trains[a].runtime, rested);
        let id = r.trains[a].id;
        let target = crate::network::Target {
            track: [40, 64, 0],
            front: false,
            bezier: None,
        };
        let start = r.net.relocation_start(&r.tracks, 0, &target, EAST);
        assert!(r.relocate(id, start.unwrap()));
        let arrives = (0..2000).any(|_| {
            r.tick(&mut events);
            r.trains[a].train.at_station == Some(at([300, 64, 1]))
        });
        assert!(arrives);
    }

    #[test]
    fn a_train_meets_one_whose_track_is_gone() {
        let mut r = straight(60);
        ensure(&mut r);
        let a = assemble(&mut r, &[[20, 64, 0]], EAST);
        let b = assemble(&mut r, &[[40, 64, 0]], EAST);
        // Track laid across it in its place.
        r.remove(at([40, 64, 0]));
        ensure(&mut r);
        assert!(r.trains[b].train.off_track());
        r.trains[a].train.speed = 0.5;
        r.trains[b]
            .train
            .placed
            .iter_mut()
            .for_each(|p| p.at[0] -= 5.0);
        let mut events = Vec::new();
        for _ in 0..40 {
            r.tick(&mut events);
        }
        assert!(r.trains[a].train.crashed);
        // It has no graph to leave (`Train.crash` on a derailed train): it can still go back.
        assert!(!r.trains[b].train.crashed);
    }

    #[test]
    fn a_train_across_a_portal_stands_in_both_levels_once_its_track_is_gone() {
        let mut r = portal_railway();
        let l = layout(&[0, 3], |_| structure(6, &[0, 3], true)).unwrap();
        let west = [-1.0, 0.0, 0.0];
        let train = Train::assembled(&r.net, 0, [30.5, 64.0, 0.5], west, &l, &[Bogey::SMALL; 2]);
        let a = push(&mut r, train.unwrap());
        let g = r.net.graph.clone();
        r.trains[a]
            .train
            .travel(&g, 12.25, &mut Control::Steer(0), false);
        let stood = [0, 1].map(|dim| stands(&r, a, dim));
        r.remove(at([40, 64, 0]));
        ensure(&mut r);
        assert!(r.trains[a].train.off_track());
        assert_eq!([0, 1].map(|dim| stands(&r, a, dim)), stood);
        // As loaded: the portal it crosses by, and where its wheels stood.
        let t = &mut r.trains[a].train;
        for d in t.presence.iter_mut().flatten() {
            *d = Dimensional::across(d.dim, d.pivot);
        }
        let saved = r.trains.remove(a);
        r.load_trains(vec![saved], 0x1234_5678_9abc_def0);
        ensure(&mut r);
        assert_eq!([0, 1].map(|dim| stands(&r, 0, dim)), stood);
    }
}
