//! Signals (`SignalBoundary`, `SignalEdgeGroup`, `SignalBlockEntity.SignalState`): which sections are
//! held, each boundary side's state and the light of its blocks.

use super::railway::Railway;
use super::train::TrainOnTrack;
use crate::network::{Network, Place, SignalType};

/// The signal sections in a tick (`SignalEdgeGroup`): which trains stand in each (two distinct
/// ones are enough to tell whether another train than the one asking does), the boundary each is
/// reserved for this tick (`reserved`, cleared every tick as Create's `GlobalRailwayManager.tick`
/// does), and each boundary side held red by redstone (`isForcedRed`).
#[derive(Clone, Debug, Default)]
pub struct Occupancy {
    slots: Vec<[u32; 2]>,
    reserved: Vec<Option<usize>>,
    pub forced: Vec<[bool; 2]>,
}

impl Occupancy {
    pub fn fill(&mut self, net: &Network, trains: &[TrainOnTrack]) {
        self.slots.clear();
        self.slots.resize(net.section_slots(), [0, 0]);
        self.reserved.clear();
        self.reserved.resize(net.section_slots(), None);
        if net.signals.is_empty() {
            return;
        }
        for t in trains.iter().filter(|t| t.train.bound) {
            let sections = t
                .train
                .points
                .iter()
                .map(|p| net.section(p.edge, p.position))
                .chain(t.train.reserved.iter().copied());
            for k in sections {
                let Some(s) = self.slots.get_mut(k) else {
                    continue;
                };
                if s[0] == 0 || s[0] == t.id {
                    s[0] = t.id;
                } else if s[1] == 0 {
                    s[1] = t.id;
                }
            }
        }
    }

    /// `SignalEdgeGroup.isOccupiedUnless(train)`: reserved, or held by another train.
    pub fn occupied_unless(&self, section: usize, me: u32) -> bool {
        self.reserved.get(section).is_some_and(Option::is_some)
            || self
                .slots
                .get(section)
                .is_some_and(|s| (s[0] != 0 && s[0] != me) || (s[1] != 0 && s[1] != me))
    }

    /// `SignalEdgeGroup.isOccupiedUnless(boundary)`: any train in it, or reserved through
    /// another boundary.
    pub fn occupied_unless_boundary(&self, section: usize, boundary: usize) -> bool {
        self.slots.get(section).is_some_and(|s| s[0] != 0)
            || self
                .reserved
                .get(section)
                .is_some_and(|r| r.is_some_and(|r| r != boundary))
    }

    /// `signalEdgeGroup.reserved = signal`.
    pub fn reserve(&mut self, section: usize, boundary: usize) {
        if let Some(r) = self.reserved.get_mut(section) {
            *r = Some(boundary);
        }
    }

    /// `isForcedRed(side)`: a signal block of that side is powered.
    pub fn forced_red(&self, boundary: usize, side: usize) -> bool {
        self.forced.get(boundary).is_some_and(|f| f[side])
    }
}

/// A signal side's state (`SignalBlockEntity.SignalState`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SignalState {
    Red,
    Yellow,
    Green,
    #[default]
    Invalid,
}

/// A signal block's light (`SignalState.light`).
pub const LIGHT_DARK: u8 = 0;

pub const LIGHT_RED: u8 = 1;

pub const LIGHT_BLINK: u8 = 2;

impl SignalState {
    /// What `isRedLight` draws: red (`LIGHT_RED`), the short blink of an invalid signal every
    /// two seconds (`LIGHT_BLINK`, drawn by clients on their clock), or dark.
    pub fn light(self) -> u8 {
        match self {
            SignalState::Red => LIGHT_RED,
            SignalState::Invalid => LIGHT_BLINK,
            _ => LIGHT_DARK,
        }
    }

    /// `isRedLight(renderTime)`: an invalid signal blinks red 3 ticks in 40.
    pub fn red_light_at(self, render_time: f64) -> bool {
        self == SignalState::Red
            || self == SignalState::Invalid && render_time.rem_euclid(40.0) < 3.0
    }

    /// The state as clients get it (its ordinal).
    pub fn index(self) -> u8 {
        self as u8
    }

    /// The state of `index`.
    pub fn from_index(i: u8) -> SignalState {
        match i {
            0 => SignalState::Red,
            1 => SignalState::Yellow,
            2 => SignalState::Green,
            _ => SignalState::Invalid,
        }
    }
}

/// A signal block as the world has it: its type and whether redstone powers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct SignalBlock {
    pub kind: SignalType,
    pub powered: bool,
}

impl Railway {
    /// A signal block placed or changed: a new one or a new type builds the graph again; power
    /// only turns its side red or back (`updateBlockEntityPower`).
    pub fn add_signal(&mut self, pos: Place, kind: SignalType, powered: bool) {
        let block = SignalBlock { kind, powered };
        match self.signals.insert(pos, block) {
            Some(old) if old == block => {}
            Some(old) if old.kind == kind => {
                self.refresh_forced();
                self.signals_dirty = true;
            }
            _ => self.dirty = true,
        }
    }

    /// What the station, signal or track observer at `pos` picked (`TargetTrack`,
    /// `TargetDirection`, `Bezier`), read from its block entity when it is placed or loaded; the
    /// graph is built again when it changes.
    pub fn set_target(&mut self, pos: Place, target: Option<crate::network::Target>) {
        let old = match target {
            Some(t) => self.targets.insert(pos, t),
            None => self.targets.remove(&pos),
        };
        if old != target {
            self.dirty = true;
        }
    }

    /// Which boundary sides redstone holds red, from their blocks' power.
    pub(super) fn refresh_forced(&mut self) {
        let signals = &self.signals;
        self.occupancy.forced = self
            .net
            .signals
            .iter()
            .map(|b| {
                std::array::from_fn(|side| {
                    b.blocks[side]
                        .iter()
                        .any(|p| signals.get(p).is_some_and(|s| s.powered))
                })
            })
            .collect();
    }

    /// `SignalBoundary.tickState`: each side with signal blocks is red while redstone holds it
    /// or the section beyond is held (by a train, or reserved through another signal), invalid
    /// when both sides lead into one section; else an entry signal is green and a cross signal
    /// takes its chain's states (`resolveSignalChain`: all free green, all red red, else
    /// yellow). The blocks whose light changed are kept for clients.
    pub(super) fn tick_signal_states(&mut self) {
        let net = &self.net;
        for b in 0..net.signals.len() {
            for side in 0..2 {
                let boundary = &net.signals[b];
                if boundary.blocks[side].is_empty() {
                    continue;
                }
                let group = net.beyond(b, side);
                let state = if group == net.beyond(b, 1 - side) {
                    SignalState::Invalid
                } else if self.occupancy.forced_red(b, side)
                    || self.occupancy.occupied_unless_boundary(group, b)
                {
                    SignalState::Red
                } else if boundary.types[side] != SignalType::Cross {
                    SignalState::Green
                } else {
                    let (mut all_free, mut none_free) = (true, true);
                    for &(o, k) in &boundary.chain[side] {
                        if net.signals[o].blocks[k].is_empty() {
                            continue;
                        }
                        let s = self.states[o][k];
                        all_free &= matches!(s, SignalState::Green | SignalState::Invalid);
                        none_free &= s == SignalState::Red;
                    }
                    if all_free {
                        SignalState::Green
                    } else if none_free {
                        SignalState::Red
                    } else {
                        SignalState::Yellow
                    }
                };
                self.states[b][side] = state;
                for &p in &boundary.blocks[side] {
                    if self.lights.insert(p, state) != Some(state) {
                        self.lights_changed.push((p, Some(state)));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::track::TrackShape;
    use crate::track_curves::Curves;
    use crate::trains::navigation::{Found, REDSTONE_RED_SIGNAL, SearchContext, search};
    use crate::trains::test_support::{assemble, at, l_curves, l_shape, line, straight};
    use crate::trains::train::Run;
    use std::collections::HashMap;

    #[test]
    fn a_signal_state_gives_both_its_indicator_and_its_nixie_lights() {
        use SignalState::*;
        // The indicator (`SignalRenderer`): red, an invalid signal's blink, else dark.
        let lights = [Red, Yellow, Green, Invalid].map(SignalState::light);
        assert_eq!(lights, [LIGHT_RED, LIGHT_DARK, LIGHT_DARK, LIGHT_BLINK]);
        // The nixie tube's red tube (`isRedLight`): red always, invalid 3 ticks in 40.
        assert!(Red.red_light_at(17.0) && !Green.red_light_at(1.0));
        assert!(Invalid.red_light_at(81.5) && !Invalid.red_light_at(84.0));
        // The whole state reaches clients as its ordinal.
        for s in [Red, Yellow, Green, Invalid] {
            assert_eq!(SignalState::from_index(s.index()), s);
        }
    }

    /// A long line with an entry signal at x = 100 (south side: eastbound), a station at
    /// x = 280, a train at x = 10.
    fn signalled() -> (Railway, usize) {
        let mut r = straight(300);
        r.add_signal(at([100, 64, 1]), SignalType::Entry, false);
        r.add_station(at([280, 64, 1]));
        r.ensure(std::iter::once((0, &Curves::default())));
        let a = assemble(&mut r, &[[10, 64, 0]], [1.0, 0.0, 0.0]);
        (r, a)
    }

    fn search_from(r: &Railway, i: usize, station: usize) -> Option<Found> {
        let none = HashMap::new();
        let present = HashMap::new();
        let cx = SearchContext {
            me: r.trains[i].id,
            penalties: &none,
            present: &present,
            occupancy: &r.occupancy,
            ticks_waiting: 0,
        };
        search(
            &r.net,
            r.trains[i].train.leading(&r.net.graph, true),
            &[station],
            &cx,
        )
    }

    #[test]
    fn a_signal_only_lets_trains_through_from_its_side() {
        // The station lies west of a signal standing for eastbound trains only: no way there
        // from the east.
        let mut r = straight(300);
        r.add_signal(at([100, 64, 1]), SignalType::Entry, false);
        r.add_station(at([20, 64, 1]));
        r.ensure(std::iter::once((0, &Curves::default())));
        let a = assemble(&mut r, &[[200, 64, 0]], [-1.0, 0.0, 0.0]);
        r.trains[a].train.double_ended = false;
        let west = r.station_index(at([20, 64, 1])).unwrap();
        assert!(
            !r.navigate(a, &[west]),
            "the wrong way past a one-sided signal"
        );
        // A signal block on the other side too: one boundary, both ways.
        r.add_signal(at([100, 64, -1]), SignalType::Entry, false);
        r.ensure(std::iter::once((0, &Curves::default())));
        assert_eq!(r.net.signals.len(), 1);
        assert!(r.navigate(a, &[west]));
        // An eastbound train passes the first one.
        let (mut r, a) = signalled();
        let station = r.station_index(at([280, 64, 1])).unwrap();
        assert!(r.navigate(a, &[station]));
    }

    #[test]
    fn redstone_holds_a_signal_red() {
        let (mut r, a) = signalled();
        let station = r.station_index(at([280, 64, 1])).unwrap();
        let mut events = Vec::new();
        r.tick(&mut events);
        assert_eq!(
            r.lights.get(&at([100, 64, 1])),
            Some(&SignalState::Green),
            "green: dark"
        );
        let free = search_from(&r, a, station).unwrap();
        // Powered: red, and a search weighs it as Create does (`REDSTONE_RED_SIGNAL`).
        r.add_signal(at([100, 64, 1]), SignalType::Entry, true);
        let red = search_from(&r, a, station).unwrap();
        assert_eq!(red.cost - free.cost, f64::from(REDSTONE_RED_SIGNAL));
        r.lights_changed.clear();
        r.tick(&mut events);
        assert_eq!(
            r.lights_changed,
            [(at([100, 64, 1]), Some(SignalState::Red))]
        );
        assert!(r.navigate(a, &[station]));
        for _ in 0..1500 {
            r.tick(&mut events);
        }
        let front = r.trains[a].train.points[0].at(&r.net.graph);
        assert!(
            front[0] < 100.5 && front[0] > 99.0,
            "waits at the red signal: {front:?}"
        );
        // Power off: it goes on, the light goes dark.
        r.lights_changed.clear();
        r.add_signal(at([100, 64, 1]), SignalType::Entry, false);
        r.tick(&mut events);
        assert_eq!(
            r.lights_changed,
            [(at([100, 64, 1]), Some(SignalState::Green))]
        );
        for _ in 0..1500 {
            r.tick(&mut events);
            if events.iter().any(|e| e.run == Run::Arrived) {
                break;
            }
        }
        assert_eq!(r.trains[a].train.at_station, Some(at([280, 64, 1])));
    }

    #[test]
    fn signals_without_trains_work_once_per_change() {
        let mut r = straight(40);
        let curves = Curves::default();
        assert!(
            r.idle(std::iter::once((0, &curves))),
            "no track work without signals or trains"
        );
        r.add_signal(at([10, 64, 1]), SignalType::Entry, false);
        assert!(
            !r.idle(std::iter::once((0, &curves))),
            "a new signal: the graph and its state"
        );
        r.ensure(std::iter::once((0, &curves)));
        let mut events = Vec::new();
        r.tick(&mut events);
        assert_eq!(
            r.lights_changed,
            [(at([10, 64, 1]), Some(SignalState::Green))]
        );
        r.lights_changed.clear();
        assert!(
            r.idle(std::iter::once((0, &curves))),
            "then nothing per tick"
        );
        r.add_signal(at([10, 64, 1]), SignalType::Entry, true);
        assert!(!r.idle(std::iter::once((0, &curves))));
        r.ensure(std::iter::once((0, &curves)));
        r.tick(&mut events);
        assert_eq!(
            r.lights_changed,
            [(at([10, 64, 1]), Some(SignalState::Red))]
        );
        r.lights_changed.clear();
        r.remove(at([10, 64, 1]));
        assert_eq!(
            r.lights_changed,
            [(at([10, 64, 1]), None)],
            "clients drop its light"
        );
    }

    #[test]
    fn a_cross_signal_waits_for_its_whole_chain() {
        // Eastbound: a signal at x = 100, entry signals at x = 150 and 200; another train stands
        // between 150 and 200. Behind an entry signal at 100 the train runs on to wait at 150;
        // behind a cross signal it waits at 100 for the chain up to 200 to be free.
        for (kind, waits_at) in [(SignalType::Entry, 150.5), (SignalType::Cross, 100.5)] {
            let mut r = straight(300);
            r.add_signal(at([100, 64, 1]), kind, false);
            r.add_signal(at([150, 64, 1]), SignalType::Entry, false);
            r.add_signal(at([200, 64, 1]), SignalType::Entry, false);
            r.add_station(at([280, 64, 1]));
            r.ensure(std::iter::once((0, &Curves::default())));
            let a = assemble(&mut r, &[[10, 64, 0]], [1.0, 0.0, 0.0]);
            let b = assemble(&mut r, &[[175, 64, 0]], [1.0, 0.0, 0.0]);
            let station = r.station_index(at([280, 64, 1])).unwrap();
            assert!(r.navigate(a, &[station]));
            let mut events = Vec::new();
            for _ in 0..1500 {
                r.tick(&mut events);
            }
            let front = r.trains[a].train.points[0].at(&r.net.graph);
            assert!(
                front[0] < waits_at && front[0] > waits_at - 1.5,
                "{kind:?}: waits before x = {waits_at}: {front:?}"
            );
            assert!(
                r.lights[&at([150, 64, 1])] == SignalState::Red,
                "the section beyond 150 is held: red"
            );
            if kind == SignalType::Cross {
                assert!(
                    r.lights[&at([100, 64, 1])] == SignalState::Red,
                    "its chain is held: red"
                );
            }
            // The other train leaves: it goes on.
            r.trains.remove(b);
            for _ in 0..2000 {
                r.tick(&mut events);
                if events.iter().any(|e| e.run == Run::Arrived) {
                    break;
                }
            }
            assert_eq!(r.trains[0].train.at_station, Some(at([280, 64, 1])));
        }
    }

    #[test]
    fn a_train_reserves_the_section_it_is_about_to_enter() {
        // Two branches join at x = 3 into the west straight: one along x from the east, the
        // L's turn from the south. Each has a signal before the junction for the trains running
        // toward it; the shared section beyond holds a station.
        let mut r = l_shape();
        let mut t = HashMap::new();
        line(&mut t, [3, 64, 0], [1, 0, 0], 38, TrackShape::Xo);
        for (p, s) in t {
            r.set_track(at(p), s);
        }
        r.add_signal(at([10, 64, -1]), SignalType::Entry, false);
        r.add_signal(at([11, 64, 20]), SignalType::Entry, false);
        r.add_station(at([-30, 64, 1]));
        r.ensure(std::iter::once((0, &l_curves())));
        let a = assemble(&mut r, &[[20, 64, 0]], [-1.0, 0.0, 0.0]);
        let b = assemble(&mut r, &[[10, 64, 45]], [0.0, 0.0, -1.0]);
        let (ida, idb) = (r.trains[a].id, r.trains[b].id);
        let station = r.station_index(at([-30, 64, 1])).unwrap();
        assert!(r.navigate(a, &[station]));
        assert!(r.navigate(b, &[station]));
        let shared = r.net.section(r.net.blocks[&at([0, 64, 0])].edge, 1.0);
        let mut events = Vec::new();
        let mut reserved_seen = false;
        for _ in 0..2000 {
            r.tick(&mut events);
            let inside = |i: usize| {
                r.trains[i]
                    .train
                    .points
                    .iter()
                    .any(|p| r.net.section(p.edge, p.position) == shared)
            };
            assert!(
                !(inside(a) && inside(b)),
                "never both in the shared section"
            );
            if !inside(a) && !inside(b) && r.occupancy.occupied_unless(shared, idb) {
                reserved_seen = true;
                assert!(
                    r.occupancy.occupied_unless(shared, ida),
                    "reserved: held for everyone until the tick ends"
                );
            }
        }
        assert!(reserved_seen, "the first train reserved the shared section");
        assert_eq!(r.trains[a].train.at_station, Some(at([-30, 64, 1])));
        let front = r.trains[b].train.points[0].at(&r.net.graph);
        assert!(
            front[2] > 20.5 && front[2] < 22.0,
            "the second waits at its signal: {front:?}"
        );
    }
}
