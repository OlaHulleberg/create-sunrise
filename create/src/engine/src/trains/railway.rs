//! The railway (`GlobalRailwayManager`): the track, stations and signals the world has, the graph built
//! from them, its trains and the tick that runs them.

use super::collision::Crash;
use super::motion::Event;
use super::observers::{OBSERVER_KEEP_ALIVE, ObserverBlock};
use super::signals::{Occupancy, SignalBlock, SignalState};
use super::train::{Run, TrainOnTrack};
use crate::network::{Network, Place, SignalType};
use crate::schedule::{Inputs, Order, Schedule, station_matches};
use crate::track::TrackShape;
use crate::track_curves::Curves;
use std::collections::HashMap;

/// GlobalStation's name until one is given.
pub const DEFAULT_STATION_NAME: &str = "Track Station";

/// The railway (`GlobalRailwayManager`): its track, stations (with their names) and signals as
/// the world has them, the graph built from them (again only when they or the curves change),
/// its trains and its signals' states (worked out after the trains move, and when signals
/// change).
#[derive(Debug, Default)]
pub struct Railway {
    pub tracks: HashMap<Place, TrackShape>,
    /// Each portal track and the track in the other level it is bound to (the block entity's
    /// `boundLocation`).
    pub portals: HashMap<Place, Place>,
    /// The tracks a removed portal track was bound to, for the glue to destroy without drops
    /// (`TrackBlockEntity.remove`).
    pub partners_gone: Vec<Place>,
    pub stations: HashMap<Place, String>,
    pub signals: HashMap<Place, SignalBlock>,
    /// What each station, signal and track observer picked with its item
    /// (`TrackTargetingBehaviour`), as its block entity keeps it; one with none binds to the
    /// track beside it.
    pub targets: HashMap<Place, crate::network::Target>,
    /// Stations in assembly mode (`StationBlock.ASSEMBLING`), each with its assembly
    /// direction (a unit along x or z from its track); no train is sent to them.
    pub assembling: HashMap<Place, [i32; 3]>,
    /// The name of the train last taken apart at a station (`lastDisassembledTrainName`),
    /// given to the next one assembled there.
    pub prev_train_names: HashMap<Place, String>,
    /// The schedule a station holds (`getAutoSchedule`), given to each train arriving there;
    /// those of stations taken away, for the glue to drop.
    pub auto_schedules: HashMap<Place, Schedule>,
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
    pub net: Network,
    pub occupancy: Occupancy,
    /// Each boundary side's state (`cachedStates`), and each signal block's light as clients
    /// were last told (its side's state); `lights_changed` holds the blocks to tell them of (None: the
    /// signal is gone).
    pub states: Vec<[SignalState; 2]>,
    pub lights: HashMap<Place, SignalState>,
    pub lights_changed: Vec<(Place, Option<SignalState>)>,
    /// Signal blocks whose `type` may no longer be their side's, for the glue to set.
    pub signal_types_changed: Vec<Place>,
    /// Trains that met this tick (`collideWithOtherTrains`), for the glue's blast and awards.
    pub crashes: Vec<Crash>,
    /// Track observers as the world has them, the observers each train stands over as of its
    /// last move (`occupiedObservers`), and the observers whose `powered` must change.
    pub observers: HashMap<Place, ObserverBlock>,
    pub(super) occupied: HashMap<u32, Vec<Place>>,
    pub observer_changes: Vec<(Place, bool)>,
    pub(super) observers_active: bool,
    pub(super) dirty: bool,
    pub(super) signals_dirty: bool,
    /// The stations whose train was present as of `present_changes` last asked.
    pub(super) present_seen: std::collections::HashSet<Place>,
    /// The revision of each level's curves the graph was built from, by level index.
    curves_seen: Vec<u64>,
    /// The last train id given out ([`Railway::next_id`]), kept with the railway so an id is
    /// never reused, even after its train is taken apart.
    pub last_train_id: u32,
}

impl Railway {
    pub fn set_track(&mut self, pos: Place, shape: TrackShape) {
        if self.tracks.insert(pos, shape) != Some(shape) {
            self.dirty = true;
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
        if let std::collections::hash_map::Entry::Vacant(e) = self.stations.entry(pos) {
            e.insert(DEFAULT_STATION_NAME.to_owned());
            self.dirty = true;
        }
    }

    /// A track, station or signal at `pos` is gone.
    pub fn remove(&mut self, pos: Place) {
        let signal = self.signals.remove(&pos).is_some();
        self.targets.remove(&pos);
        if signal && self.lights.remove(&pos).is_some() {
            self.lights_changed.push((pos, None));
        }
        let observer = self.observers.remove(&pos).is_some();
        self.assembling.remove(&pos);
        self.prev_train_names.remove(&pos);
        if let Some(s) = self.auto_schedules.remove(&pos) {
            self.dropped_schedules.push((pos, s));
        }
        if self.stations.contains_key(&pos) {
            self.removed_stations.push(pos);
        }
        let bound = self.portals.remove(&pos);
        self.partners_gone.extend(bound);
        if self.tracks.remove(&pos).is_some()
            || bound.is_some()
            || self.stations.remove(&pos).is_some()
            || signal
            || observer
        {
            self.dirty = true;
        }
    }

    /// The next train id: the counter goes up only, so an id is not reused in a session (nor
    /// after a reload, which keeps the counter).
    pub fn next_id(&mut self) -> u32 {
        self.last_train_id = self.last_train_id.wrapping_add(1);
        self.last_train_id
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
            .filter(move |t| t.train.bound && t.train.in_levels().any(|d| d == dim))
    }

    /// The trains whose first wheel is in level `dim`, for passes that treat a train once: its
    /// schedule's probes, its signal lead.
    pub fn homed_in(&self, dim: usize) -> impl Iterator<Item = &TrainOnTrack> {
        self.trains
            .iter()
            .filter(move |t| t.level(&self.net) == dim)
    }

    /// Builds the graph again if track, stations, signals or `curves` (each level's, by its
    /// index) changed (`revision`): trains are found on it again, and those navigating look for
    /// their path again.
    pub fn ensure<'a>(
        &mut self,
        curves: impl Iterator<Item = (usize, &'a Curves)> + Clone,
    ) -> bool {
        if !self.dirty && !self.curves_changed(curves.clone()) {
            return false;
        }
        for t in &mut self.trains {
            t.train.remember(&self.net);
        }
        let mut stations: Vec<Place> = self.stations.keys().copied().collect();
        stations.sort_unstable();
        let mut signals: Vec<(Place, SignalType)> =
            self.signals.iter().map(|(p, s)| (*p, s.kind)).collect();
        // A side keeps its type when another signal joins it (`blockEntityAdded`).
        signals.sort_unstable_by_key(|(p, _)| (self.net.signal_side(*p).is_none(), *p));
        self.net = Network::build_world(
            &self.tracks,
            curves.clone(),
            &self.portals,
            &stations,
            &signals,
            &self.targets,
        );
        let mut observers: Vec<Place> = self.observers.keys().copied().collect();
        observers.sort_unstable();
        self.net
            .bind_observers(&self.tracks, &observers, &self.targets);
        self.dirty = false;
        self.signals_dirty = true;
        for (dim, c) in curves {
            if self.curves_seen.len() <= dim {
                self.curves_seen.resize(dim + 1, 0);
            }
            self.curves_seen[dim] = c.revision;
        }
        self.states = vec![[SignalState::Invalid; 2]; self.net.signals.len()];
        self.follow_signal_types();
        self.refresh_forced();
        self.occupancy.fill(&self.net, &[]);
        for i in 0..self.trains.len() {
            let was = self.trains[i].train.bound;
            let bound = self.trains[i].train.bind(&self.net);
            if bound && !was {
                self.trains[i].fresh = true;
            }
            if !bound {
                continue;
            }
            if let Some(station) = self.trains[i].train.nav.as_ref().map(|n| n.station) {
                let target: Vec<usize> = self.station_index(station).into_iter().collect();
                let reserved = std::mem::take(&mut self.trains[i].train.reserved);
                if self.navigate(i, &target) {
                    self.trains[i].train.hold_on_route(&self.net, reserved);
                } else {
                    self.trains[i].train.nav = None;
                    self.trains[i].runtime.interrupted();
                }
            }
        }
        // `updateSignalBlocks`: what each train stands over on the new graph.
        self.occupy_observers(|_| true);
        true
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

    /// Whether a tick has nothing to do: no trains, no signal changed, and nothing for clients;
    /// with signals, track or curves changed builds the graph (once) for their states.
    pub fn idle<'a>(&self, curves: impl Iterator<Item = (usize, &'a Curves)>) -> bool {
        self.trains.is_empty()
            && !self.signals_dirty
            && !self.observers_active
            && self.lights_changed.is_empty()
            && self.signal_types_changed.is_empty()
            && self.observer_changes.is_empty()
            && (self.signals.is_empty() || (!self.dirty && !self.curves_changed(curves)))
    }

    /// A tick of every train: schedules give orders, navigating trains drive, those whose
    /// controls are held drive by hand, the others coast to a stop; then the signals' states.
    /// Nothing is done without trains unless a signal changed.
    pub fn tick(&mut self, events: &mut Vec<Event>) {
        events.clear();
        if self.trains.is_empty() && !self.signals_dirty && !self.observers_active {
            return;
        }
        self.signals_dirty = false;
        // Observers: `tickPoints(true)`, then each train keeps those it stands over alive
        // (`tickOccupiedObservers` in `earlyTick`, before it moves).
        if !self.observers.is_empty() {
            self.tick_observers();
            let trains = &self.trains;
            self.occupied
                .retain(|id, _| trains.iter().any(|t| t.id == *id));
            for (id, over) in &self.occupied {
                for p in over {
                    if let Some(o) = self.observers.get_mut(p)
                        && !o.filtered
                    {
                        o.activated = OBSERVER_KEEP_ALIVE;
                        o.train = Some(*id);
                    }
                }
            }
        }
        self.occupancy.fill(&self.net, &self.trains);
        for i in 0..self.trains.len() {
            if !self.trains[i].train.bound {
                continue;
            }
            self.trains[i].idle = self.trains[i].idle.saturating_add(1);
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
            let order = t
                .runtime
                .tick(&schedule, t.train.nav.is_some(), inputs, &probes);
            if let Order::Throttle(p) = order {
                // `ChangeThrottleInstruction`: `train.throttle`.
                t.train.throttle = f64::from(p.clamp(5, 100)) / 100.0;
            }
            if let Order::Navigate(filter) = &order {
                let targets = self.matching(filter);
                let here = self.trains[i].train.at_station;
                if here.is_some_and(|h| {
                    self.stations
                        .get(&h)
                        .is_some_and(|n| station_matches(filter, n))
                }) {
                    self.trains[i].runtime.already_there(&schedule);
                    self.trains[i].idle = 0;
                } else if self.navigate(i, &targets) {
                    self.trains[i].runtime.started();
                } else {
                    self.trains[i].runtime.no_path();
                }
            }
            if let Order::NavigateTo(stations) = &order {
                let here = self.trains[i].train.at_station;
                let targets: Vec<usize> = stations
                    .iter()
                    .filter(|p| !self.assembling.contains_key(*p))
                    .filter_map(|p| self.station_index(*p))
                    .collect();
                if here.is_some_and(|h| stations.contains(&h)) {
                    self.trains[i].runtime.already_there(&schedule);
                    self.trains[i].idle = 0;
                } else if self.navigate(i, &targets) {
                    self.trains[i].runtime.started();
                } else {
                    self.trains[i].runtime.no_path();
                }
            }
            // `Navigation.tick`, after the runtime's: a path needs a driver at the end it
            // goes toward, not merely anywhere on the train. Losing that one cancels the
            // trip and interrupts it; a paused driver is exempt.
            let t = &mut self.trains[i];
            if !t.runtime.paused
                && t.train
                    .nav
                    .as_ref()
                    .is_some_and(|n| !t.has_conductor(!n.behind))
            {
                t.train.nav = None;
                t.train.reserved.clear();
                t.runtime.interrupted();
            }
            self.trains[i].schedule = Some(schedule);
        }
        for i in 0..self.trains.len() {
            let t = &mut self.trains[i];
            let was = t.train.speed;
            let run = t.train.tick(&self.net, &mut self.occupancy, t.id);
            if t.train.bound
                && (run != Run::Still || was != 0.0 || t.train.presence.iter().any(|p| p.len() > 1))
            {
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
                _ => {}
            }
            if run != Run::Still || was != 0.0 {
                events.push(Event {
                    id: t.id,
                    run,
                    started: was == 0.0 && t.train.speed != 0.0,
                    accelerating: was != t.train.speed,
                });
            }
        }
        self.collide();
        if !self.observers.is_empty() {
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
    use crate::schedule::{Condition, Entry, TimeUnit};
    use crate::trains::geometry::{length, sub};
    use crate::trains::test_support::{assemble, at, l_curves, l_shape, portal_railway};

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
        r.load_trains(vec![saved]);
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
}
