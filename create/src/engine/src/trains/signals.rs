//! Signals (`SignalBoundary`, `SignalEdgeGroup`, `SignalBlockEntity.SignalState`): which sections are
//! held, each boundary side's state and the light of its blocks.

use super::railway::Railway;
use super::train::TrainOnTrack;
use crate::network::crossings::ring_of;
use crate::network::{Network, Place, SignalType};
use std::collections::HashMap;
use std::sync::Arc;

/// The signal sections in a tick (`SignalEdgeGroup`): which trains stand in each (two distinct
/// ones are enough to tell whether another train than the one asking does), the boundary each is
/// reserved for this tick (`reserved`, cleared every tick as Create's `GlobalRailwayManager.tick`
/// does), the sections that cross each other (`intersecting`), held together, and each boundary
/// side held red by redstone (`isForcedRed`).
#[derive(Clone, Debug, Default)]
pub struct Occupancy {
    slots: Vec<[u32; 2]>,
    reserved: Vec<Option<usize>>,
    crossing: Arc<[usize]>,
    pub forced: Vec<[bool; 2]>,
}

impl Occupancy {
    pub fn fill(&mut self, net: &Network, trains: &[TrainOnTrack]) {
        self.slots.clear();
        self.slots.resize(net.section_slots(), [0, 0]);
        self.reserved.clear();
        self.reserved.resize(net.section_slots(), None);
        self.crossing.clone_from(&net.crossing);
        if net.signals.is_empty() {
            return;
        }
        for t in trains {
            // `Train.earlyTick`: one off the graph holds nothing ahead, nor one that can't move.
            let runs = t.train.bound && !t.train.immobile();
            let held = t.train.reserved.iter().filter(|_| runs);
            let sections = t
                .train
                .points
                .iter()
                .map(|p| net.section(p.edge, p.position))
                .chain(held.filter_map(|p| {
                    let (b, side) = net.signal_side(*p)?;
                    Some(net.beyond(b, side))
                }));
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

    /// `SignalEdgeGroup.isOccupiedUnless(train)`: it or one that crosses it is reserved, or held
    /// by another train.
    pub fn occupied_unless(&self, section: usize, me: u32) -> bool {
        ring_of(&self.crossing, section).any(|section| {
            self.reserved.get(section).is_some_and(Option::is_some)
                || self
                    .slots
                    .get(section)
                    .is_some_and(|s| (s[0] != 0 && s[0] != me) || (s[1] != 0 && s[1] != me))
        })
    }

    /// `SignalEdgeGroup.isOccupiedUnless(boundary)`: any train in it or in one that crosses it, or
    /// reserved through another boundary.
    pub fn occupied_unless_boundary(&self, section: usize, boundary: usize) -> bool {
        ring_of(&self.crossing, section).any(|section| {
            self.slots.get(section).is_some_and(|s| s[0] != 0)
                || self
                    .reserved
                    .get(section)
                    .is_some_and(|r| r.is_some_and(|r| r != boundary))
        })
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

/// `SignalBlockEntity.enterState`: the ticks a light that turned green or yellow doesn't turn
/// red, so that it doesn't flash as a train enters.
const RED_HOLD: u8 = 15;

/// A signal block's light (`SignalState.light`).
pub const LIGHT_DARK: u8 = 0;

pub const LIGHT_RED: u8 = 1;

pub const LIGHT_BLINK: u8 = 2;

impl SignalState {
    /// The constant Create saves as `name` (`NBTHelper.readEnum`: the first for an unknown name).
    pub fn named(name: &str) -> Self {
        match name {
            "YELLOW" => SignalState::Yellow,
            "GREEN" => SignalState::Green,
            "INVALID" => SignalState::Invalid,
            _ => SignalState::Red,
        }
    }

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
    /// only turns its side red or back (`updateBlockEntityPower`). A signal on the graph keeps
    /// its side's type whatever its block says (`SignalBlockEntity.tick`).
    pub fn add_signal(&mut self, pos: Place, kind: SignalType, powered: bool) {
        let mut block = SignalBlock { kind, powered };
        if let Some(old) = self.signals.get(&pos).filter(|s| s.kind != kind) {
            self.signal_types_changed.push(pos);
            if self.net.signal_side(pos).is_some() {
                block.kind = old.kind;
            }
        }
        match self.signals.insert(pos, block) {
            Some(old) if old == block => {}
            Some(old) if old.kind == kind => {
                self.refresh_forced();
                self.signals_dirty = true;
            }
            _ => self.dirty = true,
        }
    }

    /// A new `SignalBlockEntity` at `pos`: it shows nothing (`INVALID`) until its first tick, so a
    /// light it turns green or yellow then is held from red as any other.
    pub fn signal_placed(&mut self, pos: Place) {
        self.lights.entry(pos).or_default();
    }

    /// `SignalBoundary.cycleSignalType`: the side of the signal at `pos` changes between entry
    /// and cross signal, all its blocks with it. Its new type, None off the graph.
    pub fn cycle_signal_type(&mut self, pos: Place) -> Option<SignalType> {
        let (b, side) = self.net.signal_side(pos)?;
        let kind = match self.net.signals[b].types[side] {
            SignalType::Entry => SignalType::Cross,
            SignalType::Cross => SignalType::Entry,
        };
        self.net.set_signal_type(b, side, kind);
        self.follow_signal_types();
        self.signals_dirty = true;
        Some(kind)
    }

    /// `SignalBlockEntity.tick`: each signal takes its side's type (`getTypeFor`).
    pub(super) fn follow_signal_types(&mut self) {
        for b in &self.net.signals {
            for (blocks, kind) in b.blocks.iter().zip(b.types) {
                for p in blocks {
                    if let Some(s) = self.signals.get_mut(p).filter(|s| s.kind != kind) {
                        s.kind = kind;
                        self.signal_types_changed.push(*p);
                    }
                }
            }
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
        let moved = |(a, b): (crate::network::Target, crate::network::Target)| {
            (a.track, a.bezier) != (b.track, b.bezier)
        };
        if old.zip(target).is_some_and(moved)
            && let Some(name) = self.stations.get(&pos).cloned()
        {
            self.station_gone(pos, &name);
        }
    }

    /// The way the pick at `pos` points, for a structure taking it: the way it was turned to
    /// when its track hasn't been there since.
    pub fn pick_direction(&self, pos: Place) -> Option<crate::bezier::Vec3> {
        let turned = self.turned.get(&pos).copied();
        let target = self.targets.get(&pos)?;
        turned.or_else(|| self.way_of(pos.dim, target))
    }

    /// The way a pick of `target` in level `dim` points along its track; none off the graph.
    pub fn way_of(
        &self,
        dim: usize,
        target: &crate::network::Target,
    ) -> Option<crate::bezier::Vec3> {
        self.net.pick_direction(&self.tracks, dim, target)
    }

    /// A pick turned by a structure, read with its target: which way it should point.
    pub fn set_turned(&mut self, pos: Place, way: Option<crate::bezier::Vec3>) {
        let old = match way {
            Some(w) => self.turned.insert(pos, w),
            None => self.turned.remove(&pos),
        };
        self.dirty |= way.is_some() && old != way;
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

    /// Each signal block's side's state (`SignalBoundary.cachedStates`), for the next graph.
    pub(super) fn known_states(&self) -> HashMap<Place, SignalState> {
        let sides = self.net.signals.iter().zip(&self.states);
        sides
            .flat_map(|(b, states)| b.blocks.iter().zip(states))
            .flat_map(|(blocks, state)| blocks.iter().map(move |p| (*p, *state)))
            .collect()
    }

    /// A new graph's signals: a side keeps the state its blocks were `known` by, so that a cross
    /// signal doesn't take the ones after it for free (a new one is `INVALID`); a block that is
    /// on no track now has an invalid light (`SignalBlockEntity.tick` without a boundary).
    pub(super) fn keep_states(&mut self, known: &HashMap<Place, SignalState>) {
        let net = &self.net;
        let state = |blocks: &Vec<Place>| blocks.iter().find_map(|p| known.get(p).copied());
        self.states = (net.signals.iter())
            .map(|b| std::array::from_fn(|side| state(&b.blocks[side]).unwrap_or_default()))
            .collect();
        for (&p, light) in &mut self.lights {
            if *light != SignalState::Invalid && net.signal_side(p).is_none() {
                *light = SignalState::Invalid;
                self.light_holds.remove(&p);
                self.lights_changed.push((p, Some(SignalState::Invalid)));
            }
        }
    }

    /// `SignalBlockEntity.enterState`'s count down, each tick: a light held from turning red may
    /// again after its last, so the signals are looked at then.
    pub(super) fn tick_light_holds(&mut self) {
        let held = self.light_holds.len();
        self.light_holds.retain(|_, ticks| {
            *ticks -= 1;
            *ticks > 0
        });
        self.signals_dirty |= self.light_holds.len() != held;
    }

    /// `SignalBoundary.tickState`: each side with signal blocks is red while redstone holds it
    /// or the section beyond is held (by a train, or reserved through another signal), invalid
    /// when both sides lead into one section; else an entry signal is green and a cross signal
    /// takes its chain's states (`resolveSignalChain`: all free green, all red red, else
    /// yellow). The blocks whose light changed are kept for clients.
    pub(super) fn tick_signal_states(&mut self) {
        let mut changed = self.tick_states();
        // Create saves the states a cross signal reads ahead (`SignalBoundary.write`); on a new
        // graph they are worked out before a light shows them.
        if std::mem::take(&mut self.states_new) {
            for _ in 0..self.net.signals.len() {
                if !changed {
                    break;
                }
                changed = self.tick_states();
            }
        }
        self.show_states();
        // A cross signal reads states set after its own: it looks again next tick.
        let mut chains = self.net.signals.iter().flat_map(|b| &b.chain);
        if changed && chains.any(|c| !c.is_empty()) {
            self.signals_dirty = true;
        }
    }

    /// Each side's state, once over; whether one changed.
    fn tick_states(&mut self) -> bool {
        let net = &self.net;
        let mut changed = false;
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
                changed |= self.states[b][side] != state;
                self.states[b][side] = state;
            }
        }
        changed
    }

    /// `SignalBlockEntity.tick`: each signal block enters its side's state.
    fn show_states(&mut self) {
        for (boundary, states) in self.net.signals.iter().zip(&self.states) {
            for (blocks, &state) in boundary.blocks.iter().zip(states) {
                for &p in blocks {
                    let shown = self.lights.get(&p).copied();
                    let held = state == SignalState::Red && self.light_holds.contains_key(&p);
                    if shown == Some(state) || held {
                        continue;
                    }
                    self.lights.insert(p, state);
                    self.lights_changed.push((p, Some(state)));
                    // The first light since the railway loaded is the one it had: not held.
                    let frees = matches!(state, SignalState::Green | SignalState::Yellow);
                    if frees && shown.is_some() {
                        self.light_holds.insert(p, RED_HOLD);
                    } else {
                        self.light_holds.remove(&p);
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

    /// The trains a pick faces run the way they were turned to along the track it finds.
    #[test]
    fn a_turned_pick_faces_the_trains_it_was_turned_to() {
        use crate::bezier::Vec3;
        use crate::contraption::{Transform, rotate};
        use crate::kinetics::Axis;
        use crate::network::{Bezier, Target};

        let ensure = |r: &mut Railway, c: &Curves| r.ensure(std::iter::once((0, c)));
        let close = |a: Vec3, b: Vec3| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6);
        // The way the trains it faces run (`determineGraphLocation`'s edge).
        let run = |r: &Railway, p: Place| {
            let front = r.targets[&p].front;
            let way = r.pick_direction(p).unwrap();
            way.map(|v| if front { -v } else { v })
        };
        let here = at([0, 65, 0]);
        let mut flips = 0;
        for quarter in [90, 180, 270] {
            let turn = Transform::from_place(|o| rotate(o, quarter, Axis::Y));
            for front in [false, true] {
                let mut r = straight(40);
                r.add_signal(at([10, 64, 1]), SignalType::Entry, false);
                let track = [10, 64, 0];
                let picked = |track, front| Target {
                    track,
                    front,
                    bezier: None,
                };
                r.set_target(at([10, 64, 1]), Some(picked(track, front)));
                ensure(&mut r, &Curves::default());
                let way = turn.way(r.pick_direction(at([10, 64, 1])).unwrap());
                let runs = turn.way(run(&r, at([10, 64, 1])));

                let mut r = Railway::default();
                r.add_signal(here, SignalType::Entry, false);
                r.set_target(here, Some(picked([0, 64, 5], front)));
                r.set_turned(here, Some(way));
                ensure(&mut r, &Curves::default());
                assert!(r.turned_settled.is_empty(), "its track is not there");
                assert_eq!(
                    r.pick_direction(here),
                    Some(way),
                    "taken again before it is"
                );
                let shape = match quarter {
                    180 => TrackShape::Xo,
                    _ => TrackShape::Zo,
                };
                r.set_track(at([0, 64, 5]), shape);
                ensure(&mut r, &Curves::default());
                assert_eq!(r.turned_settled, [here]);
                assert!(close(run(&r, here), runs), "{quarter} {front}");
                let flipped = r.targets[&here].front != front;
                flips += usize::from(flipped);
                assert!(r.net.signal_side(here).is_some());
                r.set_track(at([0, 64, 6]), shape);
                ensure(&mut r, &Curves::default());
                assert_eq!(r.targets[&here].front != front, flipped, "told once");
            }
        }

        assert_eq!(flips, 4, "half a turn, and a quarter one way");

        let (mut r, curves) = (l_shape(), l_curves());
        let target = Target {
            track: [2, 64, 0],
            front: true,
            bezier: Some(Bezier {
                key: [10, 64, 8],
                segment: 8,
            }),
        };
        r.add_signal(here, SignalType::Entry, false);
        r.set_target(here, Some(target));
        ensure(&mut r, &curves);
        let way = r.pick_direction(here).unwrap();
        for (turned, front) in [(way, true), (way.map(|v| -v), false)] {
            r.set_turned(here, Some(turned));
            ensure(&mut r, &curves);
            assert_eq!(r.targets[&here].front, front, "on a curve too");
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
            routes: &[None],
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

    /// `SignalBlockEntity.enterState`: a light that turned green stays so for 15 ticks, though
    /// the signal itself is red at once; one that shows red already turns green at once.
    #[test]
    fn a_light_turned_green_waits_before_it_is_red() {
        let mut r = straight(300);
        let signal = at([100, 64, 1]);
        r.add_signal(signal, SignalType::Entry, true);
        r.ensure(std::iter::once((0, &Curves::default())));
        let mut events = Vec::new();
        r.tick(&mut events);
        assert_eq!(r.lights[&signal], SignalState::Red, "as it loads: not held");
        r.add_signal(signal, SignalType::Entry, false);
        r.tick(&mut events);
        assert_eq!(r.lights[&signal], SignalState::Green);
        r.add_signal(signal, SignalType::Entry, true);
        r.lights_changed.clear();
        for tick in 1..15 {
            assert!(!r.idle(std::iter::empty()), "{tick}");
            r.tick(&mut events);
            assert_eq!(r.lights[&signal], SignalState::Green, "{tick}");
            assert_eq!(
                r.states[0]
                    .iter()
                    .filter(|s| **s == SignalState::Red)
                    .count(),
                1
            );
        }
        r.tick(&mut events);
        assert_eq!(r.lights[&signal], SignalState::Red);
        assert_eq!(r.lights_changed, [(signal, Some(SignalState::Red))]);
        assert!(r.light_holds.is_empty());
    }

    /// Cross signals read the states ahead, which Create keeps with the signal: opened or built
    /// again, a red chain shows no green.
    #[test]
    fn a_red_chain_is_red_at_once_on_a_new_graph() {
        let mut r = straight(400);
        let [far, near, exit] = [50, 100, 200].map(|x| at([x, 64, 1]));
        for (p, kind) in [
            (far, SignalType::Cross),
            (near, SignalType::Cross),
            (exit, SignalType::Entry),
        ] {
            r.add_signal(p, kind, p == exit);
        }
        let mut events = Vec::new();
        r.ensure(std::iter::once((0, &Curves::default())));
        r.tick(&mut events);
        for p in [far, near, exit] {
            assert_eq!(r.lights[&p], SignalState::Red, "{p:?} as it loads");
        }
        r.lights_changed.clear();
        r.set_track(at([0, 64, 50]), TrackShape::Xo);
        assert!(r.ensure(std::iter::once((0, &Curves::default()))));
        for _ in 0..3 {
            r.tick(&mut events);
        }
        assert_eq!(r.lights_changed, [], "track laid elsewhere");
    }

    /// One just placed turns green, and waits as any other does.
    #[test]
    fn a_placed_signals_first_green_is_held_too() {
        let mut r = straight(300);
        let signal = at([100, 64, 1]);
        r.signal_placed(signal);
        r.add_signal(signal, SignalType::Entry, false);
        r.ensure(std::iter::once((0, &Curves::default())));
        let mut events = Vec::new();
        r.tick(&mut events);
        assert_eq!(r.lights[&signal], SignalState::Green);
        r.add_signal(signal, SignalType::Entry, true);
        r.tick(&mut events);
        assert_eq!(r.lights[&signal], SignalState::Green);
    }

    /// A light held from red still turns invalid at once, and is then held no more.
    #[test]
    fn a_held_light_takes_any_other_state_at_once() {
        let mut r = straight(300);
        let signal = at([100, 64, 1]);
        r.signal_placed(signal);
        r.add_signal(signal, SignalType::Entry, false);
        let mut events = Vec::new();
        let mut run = |r: &mut Railway| {
            r.ensure(std::iter::once((0, &Curves::default())));
            r.tick(&mut events);
        };
        run(&mut r);
        assert_eq!(r.light_holds[&signal], RED_HOLD);
        r.remove(at([100, 64, 0]));
        run(&mut r);
        assert_eq!(r.lights[&signal], SignalState::Invalid);
        assert!(r.light_holds.is_empty());
        // Back under redstone: red at once.
        r.add_signal(signal, SignalType::Entry, true);
        r.set_track(at([100, 64, 0]), TrackShape::Xo);
        run(&mut r);
        assert_eq!(r.lights[&signal], SignalState::Red);
    }

    /// `SignalBlockEntity.tick` with no `getSignal`: a signal whose track is taken up blinks as
    /// an invalid one, and works again when the track is back.
    #[test]
    fn a_signal_whose_track_is_gone_is_invalid() {
        let mut r = straight(300);
        let signal = at([100, 64, 1]);
        r.add_signal(signal, SignalType::Entry, false);
        let mut events = Vec::new();
        let mut run = |r: &mut Railway| {
            r.ensure(std::iter::once((0, &Curves::default())));
            r.tick(&mut events);
            std::mem::take(&mut r.lights_changed)
        };
        assert_eq!(run(&mut r), [(signal, Some(SignalState::Green))]);
        r.remove(at([100, 64, 0]));
        assert_eq!(run(&mut r), [(signal, Some(SignalState::Invalid))]);
        assert_eq!(run(&mut r), [], "told once");
        r.set_track(at([100, 64, 0]), TrackShape::Xo);
        assert_eq!(run(&mut r), [(signal, Some(SignalState::Green))]);
    }

    /// `SignalBoundary.cachedStates` outlive track laid elsewhere: a red cross signal stays red.
    #[test]
    fn a_cross_signal_stays_red_as_the_graph_is_built_again() {
        let mut r = straight(300);
        let (cross, exit) = (at([100, 64, 1]), at([200, 64, 1]));
        r.add_signal(cross, SignalType::Cross, false);
        r.add_signal(exit, SignalType::Entry, true);
        let mut events = Vec::new();
        r.ensure(curves());
        for _ in 0..3 {
            r.tick(&mut events);
        }
        assert_eq!(r.lights[&cross], SignalState::Red);
        r.lights_changed.clear();
        r.set_track(at([0, 64, 50]), TrackShape::Xo);
        assert!(r.ensure(curves()));
        for _ in 0..3 {
            r.tick(&mut events);
        }
        assert_eq!(r.lights_changed, []);
    }

    /// A yellow light waits as a green one does, and turns green within the wait.
    #[test]
    fn a_light_turned_yellow_waits_too() {
        let mut r = l_shape();
        for x in 3..41 {
            r.set_track(at([x, 64, 0]), TrackShape::Xo);
        }
        let (cross, exits) = (at([-10, 64, 1]), [at([20, 64, 1]), at([9, 64, 20])]);
        r.add_signal(cross, SignalType::Cross, false);
        let power = |r: &mut Railway, on: [bool; 2]| {
            for (p, on) in exits.into_iter().zip(on) {
                r.add_signal(p, SignalType::Entry, on);
            }
        };
        power(&mut r, [true, true]);
        r.ensure(std::iter::once((0, &l_curves())));
        let mut events = Vec::new();
        let mut run = |r: &mut Railway, ticks: usize| {
            (0..ticks).for_each(|_| r.tick(&mut events));
            r.lights[&cross]
        };
        assert_eq!(run(&mut r, 3), SignalState::Red);
        power(&mut r, [true, false]);
        assert_eq!(run(&mut r, 2), SignalState::Yellow);
        power(&mut r, [true, true]);
        assert_eq!(run(&mut r, 10), SignalState::Yellow);
        assert_eq!(run(&mut r, 5), SignalState::Red);
        power(&mut r, [true, false]);
        assert_eq!(run(&mut r, 2), SignalState::Yellow);
        power(&mut r, [false, false]);
        assert_eq!(run(&mut r, 2), SignalState::Green);
    }

    /// One broken and placed again within the wait is a new one: nothing holds it.
    #[test]
    fn a_signal_placed_again_waits_for_nothing() {
        let mut r = straight(300);
        let signal = at([100, 64, 1]);
        let mut events = Vec::new();
        r.signal_placed(signal);
        r.add_signal(signal, SignalType::Entry, false);
        r.ensure(curves());
        r.tick(&mut events);
        assert_eq!(r.lights[&signal], SignalState::Green);
        r.remove(signal);
        r.signal_placed(signal);
        r.add_signal(signal, SignalType::Entry, true);
        r.ensure(curves());
        r.tick(&mut events);
        assert_eq!(r.lights[&signal], SignalState::Red);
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

    /// `Train.frontSignalListener`: one driven by hand isn't stopped, and is known to have run red.
    #[test]
    fn a_train_driven_past_a_red_signal_ran_red() {
        for occupied in [true, false] {
            let (mut r, a) = signalled();
            if occupied {
                assemble(&mut r, &[[150, 64, 0]], [1.0, 0.0, 0.0]);
            }
            r.trains[a].train.speed = 1.0;
            let mut events = Vec::new();
            let mut ran = 0;
            for _ in 0..110 {
                r.trains[a].train.speed = 1.0;
                r.tick(&mut events);
                ran += usize::from(std::mem::take(&mut r.trains[a].train.ran_red));
            }
            let x = r.trains[a].train.points[0].at(&r.net.graph)[0];
            assert!(x > 101.0, "{x}");
            assert_eq!(ran, usize::from(occupied));
        }
    }

    fn curves() -> impl Iterator<Item = (usize, &'static Curves)> + Clone {
        static NONE: std::sync::LazyLock<Curves> = std::sync::LazyLock::new(Curves::default);
        std::iter::once((0, &*NONE))
    }

    #[test]
    fn a_signal_switched_to_a_cross_signal_holds_the_next_train() {
        let mut r = straight(300);
        for x in [100, 150, 200] {
            r.add_signal(at([x, 64, 1]), SignalType::Entry, false);
        }
        r.add_station(at([280, 64, 1]));
        let signal = at([100, 64, 1]);
        assert_eq!(r.cycle_signal_type(signal), None, "not on the graph yet");
        r.ensure(curves());
        let a = assemble(&mut r, &[[10, 64, 0]], [1.0, 0.0, 0.0]);
        assemble(&mut r, &[[175, 64, 0]], [1.0, 0.0, 0.0]);
        assert_eq!(r.cycle_signal_type(signal), Some(SignalType::Cross));
        assert_eq!(r.signals[&signal].kind, SignalType::Cross);
        assert_eq!(r.signal_types_changed, [signal]);
        let station = r.station_index(at([280, 64, 1])).unwrap();
        assert!(r.navigate(a, &[station]));
        let mut events = Vec::new();
        let mut run = |r: &mut Railway| {
            for _ in 0..1500 {
                r.tick(&mut events);
            }
            r.trains[a].train.points[0].at(&r.net.graph)[0]
        };
        let x = run(&mut r);
        assert!(x > 99.0 && x < 100.5, "waits at the cross signal: {x}");
        assert_eq!(r.cycle_signal_type(signal), Some(SignalType::Entry));
        let x = run(&mut r);
        assert!(x > 149.0 && x < 150.5, "goes on to the next signal: {x}");
    }

    #[test]
    fn every_signal_of_a_side_has_the_sides_type() {
        let mut r = straight(40);
        let (first, joins) = (at([10, 64, 1]), at([9, 64, 1]));
        r.add_signal(first, SignalType::Entry, false);
        r.ensure(curves());
        r.cycle_signal_type(first);
        // A second signal picks the same track: it becomes a cross signal too.
        r.set_target(
            joins,
            Some(crate::network::Target {
                track: [10, 64, 0],
                front: r.net.bound[&first].front,
                bezier: None,
            }),
        );
        r.add_signal(joins, SignalType::Entry, false);
        r.signal_types_changed.clear();
        r.ensure(curves());
        assert_eq!(r.net.signals.len(), 1);
        assert_eq!(r.signals[&joins].kind, SignalType::Cross);
        assert_eq!(r.signal_types_changed, [joins]);
        r.signal_types_changed.clear();
        assert_eq!(r.cycle_signal_type(joins), Some(SignalType::Entry));
        assert_eq!(r.signals[&first].kind, SignalType::Entry);
        assert_eq!(r.signal_types_changed.len(), 2);
        // A block that says otherwise is put right.
        r.signal_types_changed.clear();
        r.add_signal(first, SignalType::Cross, false);
        assert_eq!(r.signals[&first].kind, SignalType::Entry);
        assert_eq!(r.signal_types_changed, [first]);
    }

    #[test]
    fn a_train_holds_its_way_out_until_it_gets_there() {
        let mut r = straight(400);
        r.add_signal(at([30, 64, 1]), SignalType::Cross, false);
        r.add_signal(at([250, 64, 1]), SignalType::Entry, false);
        r.add_station(at([380, 64, 1]));
        r.ensure(curves());
        let a = assemble(&mut r, &[[20, 64, 0]], [1.0, 0.0, 0.0]);
        let station = r.station_index(at([380, 64, 1])).unwrap();
        assert!(r.navigate(a, &[station]));
        let mut events = Vec::new();
        let mut inside = 0;
        loop {
            r.tick(&mut events);
            let x = r.trains[a].train.points[0].at(&r.net.graph)[0];
            if x > 251.0 {
                break;
            }
            if x > 31.0 {
                inside += 1;
                // Track laid elsewhere builds the graph again.
                if inside == 5 {
                    r.set_track(at([0, 64, 50]), TrackShape::Xo);
                    assert!(r.ensure(curves()));
                }
                let (b, side) = r.net.signal_side(at([250, 64, 1])).unwrap();
                r.occupancy.fill(&r.net, &r.trains);
                assert!(
                    r.occupancy.occupied_unless(r.net.beyond(b, side), u32::MAX),
                    "the section past the exit is held at x = {x}"
                );
            }
        }
        assert!(inside > 5);
        assert!(r.trains[a].train.reserved.is_empty(), "entered");
    }

    #[test]
    fn redstone_on_a_chain_frees_what_the_train_held() {
        let mut r = straight(400);
        r.add_signal(at([100, 64, 1]), SignalType::Cross, false);
        r.add_signal(at([250, 64, 1]), SignalType::Entry, false);
        r.add_station(at([380, 64, 1]));
        r.ensure(curves());
        let a = assemble(&mut r, &[[20, 64, 0]], [1.0, 0.0, 0.0]);
        let station = r.station_index(at([380, 64, 1])).unwrap();
        assert!(r.navigate(a, &[station]));
        let mut events = Vec::new();
        while r.trains[a].train.reserved.is_empty() {
            r.tick(&mut events);
        }
        assert!(r.trains[a].train.points[0].at(&r.net.graph)[0] < 100.0);
        r.add_signal(at([250, 64, 1]), SignalType::Entry, true);
        r.tick(&mut events);
        assert!(r.trains[a].train.reserved.is_empty());
    }

    #[test]
    fn a_cross_signal_looks_only_where_a_train_can_go() {
        // Branches from the east and the south join into the west, signals both ways on each.
        let mut r = l_shape();
        let mut t = HashMap::new();
        line(&mut t, [3, 64, 0], [1, 0, 0], 38, TrackShape::Xo);
        for (p, s) in t {
            r.set_track(at(p), s);
        }
        for p in [
            [10, 64, -1],
            [10, 64, 1],
            [11, 64, 20],
            [9, 64, 20],
            [-10, 64, -1],
            [-10, 64, 1],
        ] {
            r.add_signal(at(p), SignalType::Entry, false);
        }
        r.ensure(std::iter::once((0, &l_curves())));
        assert_eq!(r.net.signals.len(), 3);
        let east = at([10, 64, -1]);
        r.cycle_signal_type(east);
        let (b, side) = r.net.signal_side(east).unwrap();
        let west = r.net.signal_side(at([-10, 64, -1])).unwrap();
        assert_eq!(r.net.signals[b].chain[side], [west]);
    }

    #[test]
    fn a_cross_signal_follows_its_chain_without_trains() {
        let mut r = straight(40);
        let (cross, exit) = (at([10, 64, 1]), at([20, 64, 1]));
        r.add_signal(cross, SignalType::Cross, false);
        r.add_signal(exit, SignalType::Entry, false);
        let mut events = Vec::new();
        let mut settle = |r: &mut Railway| {
            r.ensure(curves());
            let mut ticks = 0;
            while !r.idle(curves()) {
                r.tick(&mut events);
                r.lights_changed.clear();
                r.signal_types_changed.clear();
                ticks += 1;
                assert!(ticks < 10, "settles");
            }
        };
        settle(&mut r);
        assert_eq!(r.lights[&cross], SignalState::Green);
        r.add_signal(exit, SignalType::Entry, true);
        settle(&mut r);
        assert_eq!(r.lights[&exit], SignalState::Red);
        assert_eq!(r.lights[&cross], SignalState::Red);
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

    /// The exit signal stands on an edge a block long, which a train at full speed may cross
    /// between two ticks.
    #[test]
    fn a_fast_train_lets_go_of_a_signal_on_a_short_edge() {
        let (cross, exit, dest) = (at([300, 64, 1]), at([415, 65, 1]), at([580, 65, 1]));
        for start in 0..10 {
            let mut r = Railway::default();
            let mut t = HashMap::new();
            line(&mut t, [0, 64, 0], [1, 0, 0], 399, TrackShape::Xo);
            line(&mut t, [415, 65, 0], [1, 0, 0], 185, TrackShape::Xo);
            let mut c = Curves::default();
            c.add(crate::track_curves::Saved {
                from: [398, 64, 0],
                to: [415, 65, 0],
                starts: [[399.0, 64.0, 0.5], [415.0, 65.0, 0.5]],
                axes: [[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0]],
                normals: [[0.0, 1.0, 0.0]; 2],
                girder: false,
                material: crate::track::STOCK_MATERIAL.to_owned(),
            });
            for (p, s) in t {
                r.set_track(at(p), s);
            }
            r.add_signal(cross, SignalType::Cross, false);
            r.add_signal(exit, SignalType::Entry, false);
            r.add_station(dest);
            r.ensure(std::iter::once((0, &c)));
            let a = assemble(&mut r, &[[10 + start, 64, 0]], [1.0, 0.0, 0.0]);
            let station = r.station_index(dest).unwrap();
            assert!(r.navigate(a, &[station]));
            let mut events = Vec::new();
            let mut held = false;
            while r.trains[a].train.points[0].at(&r.net.graph)[0] < 420.0 {
                r.tick(&mut events);
                held |= !r.trains[a].train.reserved.is_empty();
            }
            assert!(held);
            assert!(r.trains[a].train.reserved.is_empty(), "from {start}");
        }
    }

    #[test]
    fn a_train_on_a_new_route_lets_go_of_the_old_exit() {
        let mut r = l_shape();
        let mut t = HashMap::new();
        line(&mut t, [3, 64, 0], [1, 0, 0], 80, TrackShape::Xo);
        line(&mut t, [10, 64, 51], [0, 0, 1], 60, TrackShape::Zo);
        for (p, s) in t {
            r.set_track(at(p), s);
        }
        let (cross, east, dest) = (at([-25, 64, 1]), at([30, 64, 1]), at([70, 64, 1]));
        r.add_signal(cross, SignalType::Cross, false);
        r.add_signal(east, SignalType::Entry, false);
        r.add_signal(at([9, 64, 20]), SignalType::Entry, false);
        r.add_station(dest);
        let c = l_curves();
        r.ensure(std::iter::once((0, &c)));
        let a = assemble(&mut r, &[[-35, 64, 0]], [1.0, 0.0, 0.0]);
        let station = r.station_index(dest).unwrap();
        assert!(r.navigate(a, &[station]));
        let mut events = Vec::new();
        while r.trains[a].train.points[0].at(&r.net.graph)[0] < -15.0 {
            r.tick(&mut events);
        }
        assert_eq!(r.trains[a].train.reserved, [east]);
        // The same route after a rebuild keeps it, the station moved to the branch doesn't.
        r.set_track(at([200, 64, 200]), TrackShape::Xo);
        assert!(r.ensure(std::iter::once((0, &c))));
        assert_eq!(r.trains[a].train.reserved, [east]);
        r.set_target(
            dest,
            Some(crate::network::Target {
                track: [10, 64, 100],
                front: false,
                bezier: None,
            }),
        );
        r.ensure(std::iter::once((0, &c)));
        assert!(r.trains[a].train.nav.is_some());
        assert!(r.trains[a].train.reserved.is_empty());
    }

    #[test]
    fn a_new_trip_lets_go_of_what_the_last_one_held() {
        let mut r = straight(400);
        let exit = at([250, 64, 1]);
        r.add_signal(at([100, 64, 1]), SignalType::Cross, false);
        r.add_signal(exit, SignalType::Entry, false);
        let (far, near) = (at([380, 64, 1]), at([200, 64, 1]));
        r.add_station(far);
        r.add_station(near);
        r.ensure(curves());
        let a = assemble(&mut r, &[[20, 64, 0]], [1.0, 0.0, 0.0]);
        let station = r.station_index(far).unwrap();
        assert!(r.navigate(a, &[station]));
        let mut events = Vec::new();
        while r.trains[a].train.points[0].at(&r.net.graph)[0] < 120.0 {
            r.tick(&mut events);
        }
        assert_eq!(r.trains[a].train.reserved, [exit]);
        let station = r.station_index(near).unwrap();
        assert!(r.navigate(a, &[station]));
        assert!(r.trains[a].train.reserved.is_empty());
    }

    #[test]
    fn a_hold_outlives_one_of_two_signals_on_its_side() {
        let mut r = straight(400);
        let (exit, joins) = (at([250, 64, 1]), at([249, 64, 1]));
        r.add_signal(at([100, 64, 1]), SignalType::Cross, false);
        r.add_signal(exit, SignalType::Entry, false);
        r.add_station(at([380, 64, 1]));
        r.ensure(curves());
        r.set_target(
            joins,
            Some(crate::network::Target {
                track: [250, 64, 0],
                front: r.net.bound[&exit].front,
                bezier: None,
            }),
        );
        r.add_signal(joins, SignalType::Entry, false);
        r.ensure(curves());
        assert_eq!(r.net.signals.len(), 2);
        let a = assemble(&mut r, &[[20, 64, 0]], [1.0, 0.0, 0.0]);
        let station = r.station_index(at([380, 64, 1])).unwrap();
        assert!(r.navigate(a, &[station]));
        let mut events = Vec::new();
        while r.trains[a].train.points[0].at(&r.net.graph)[0] < 120.0 {
            r.tick(&mut events);
        }
        for broken in [exit, joins] {
            r.remove(broken);
            r.ensure(curves());
            let held = &r.trains[a].train.reserved;
            let left = if broken == exit { vec![joins] } else { vec![] };
            assert_eq!(*held, left, "{broken:?} broken");
        }
    }

    #[test]
    fn a_loaded_train_off_the_track_holds_no_section() {
        for gone in [false, true] {
            let mut r = straight(400);
            r.add_signal(at([100, 64, 1]), SignalType::Cross, false);
            r.add_signal(at([250, 64, 1]), SignalType::Entry, false);
            r.add_station(at([380, 64, 1]));
            r.ensure(curves());
            let a = assemble(&mut r, &[[20, 64, 0]], [1.0, 0.0, 0.0]);
            let station = r.station_index(at([380, 64, 1])).unwrap();
            assert!(r.navigate(a, &[station]));
            let mut events = Vec::new();
            while r.trains[a].train.reserved.is_empty() {
                r.tick(&mut events);
            }
            let saved = r.trains_to_save().to_vec();
            r.trains.clear();
            for x in 0..90 {
                if gone {
                    r.remove(at([x, 64, 0]));
                }
            }
            r.load_trains(saved, 1);
            r.ensure(curves());
            r.tick(&mut events);
            assert_eq!(r.trains[0].train.bound, !gone);
            let (b, side) = r.net.signal_side(at([100, 64, 1])).unwrap();
            let section = r.net.beyond(b, side);
            assert_eq!(r.occupancy.occupied_unless(section, 99), !gone);
        }
    }

    fn named(r: &mut Railway, pos: [i32; 3], name: &str) -> Place {
        r.add_station(at(pos));
        r.stations.insert(at(pos), name.into());
        at(pos)
    }

    fn bound_for(filter: &str) -> crate::schedule::Schedule {
        crate::schedule::Schedule {
            entries: vec![crate::schedule::Entry::station(filter, Vec::new())],
            cyclic: false,
            saved_progress: 0,
        }
    }

    #[test]
    fn the_train_that_waits_longest_goes_first() {
        for kind in [SignalType::Cross, SignalType::Entry] {
            let mut r = l_shape();
            let mut t = HashMap::new();
            line(&mut t, [3, 64, 0], [1, 0, 0], 80, TrackShape::Xo);
            for (p, s) in t {
                r.set_track(at(p), s);
            }
            let west = named(&mut r, [-38, 64, -1], "West");
            r.add_signal(at([25, 64, -1]), kind, false);
            r.add_signal(at([11, 64, 20]), kind, false);
            let c = l_curves();
            r.ensure(std::iter::once((0, &c)));
            let blocker = assemble(&mut r, &[[-10, 64, 0]], [1.0, 0.0, 0.0]);
            let east = assemble(&mut r, &[[60, 64, 0]], [-1.0, 0.0, 0.0]);
            let south = assemble(&mut r, &[[10, 64, 40]], [0.0, 0.0, -1.0]);
            let (east, south) = (r.trains[east].id, r.trains[south].id);
            let mut events = Vec::new();
            let mut go = |r: &mut Railway, id: u32, ticks: usize| {
                let i = r.trains.iter().position(|t| t.id == id).unwrap();
                let station = r.station_index(west).unwrap();
                assert!(r.navigate(i, &[station]));
                for _ in 0..ticks {
                    r.tick(&mut events);
                }
            };
            go(&mut r, south, 300);
            go(&mut r, east, 300);
            assert!(r.trains.iter().all(|t| t.train.speed == 0.0));
            r.trains.remove(blocker);
            for tick in 0..100 {
                r.tick(&mut events);
                let moves = |id| (r.trains.iter()).any(|t| t.id == id && t.train.speed != 0.0);
                assert_eq!(
                    (moves(south), moves(east)),
                    (true, false),
                    "{kind:?} {tick}"
                );
            }
        }
    }

    /// A single line between two fans of three sidings, a cross signal out of each siding and a
    /// signal into it, and four trains on schedules from side to side.
    #[test]
    fn every_train_gets_its_turn_on_a_single_line() {
        let mut r = Railway::default();
        let mut c = Curves::default();
        let mut t = HashMap::new();
        line(&mut t, [-150, 64, 0], [1, 0, 0], 301, TrackShape::Xo);
        let (mut stations, mut signals) = (Vec::new(), Vec::new());
        for (side, name) in [(-1, "W"), (1, "E")] {
            stations.push(([140 * side, 64, 1], format!("{name}1")));
            signals.push(([106 * side, 64, side], SignalType::Entry));
            signals.push(([106 * side, 64, -side], SignalType::Cross));
            for z in [-1, 1] {
                line(
                    &mut t,
                    [108 * side, 64, 8 * z],
                    [0, 0, z],
                    43,
                    TrackShape::Zo,
                );
                let (x, sf, zf) = (108 * side, f64::from(side), f64::from(z));
                c.add(crate::track_curves::Saved {
                    from: [100 * side, 64, 0],
                    to: [x, 64, 8 * z],
                    starts: [
                        [100.5 * sf + 0.5, 64.0, 0.5],
                        [f64::from(x) + 0.5, 64.0, 7.5 * zf + 0.5],
                    ],
                    axes: [[sf, 0.0, 0.0], [0.0, 0.0, -zf]],
                    normals: [[0.0, 1.0, 0.0]; 2],
                    girder: false,
                    material: crate::track::STOCK_MATERIAL.to_owned(),
                });
                stations.push(([x - z, 64, 44 * z], format!("{name}{}", z + 3)));
                signals.push(([x - z, 64, 14 * z], SignalType::Entry));
                signals.push(([x + z, 64, 14 * z], SignalType::Cross));
            }
        }
        for (p, s) in t {
            r.set_track(at(p), s);
        }
        for (p, name) in &stations {
            named(&mut r, *p, name);
        }
        for (p, kind) in signals {
            r.add_signal(at(p), kind, false);
        }
        r.ensure(std::iter::once((0, &c)));
        for (k, (bogey, front, to)) in [
            ([139, 64, 0], [1.0, 0.0, 0.0], ["W*", "E*"]),
            ([108, 64, 42], [0.0, 0.0, 1.0], ["W*", "E*"]),
            ([108, 64, -42], [0.0, 0.0, -1.0], ["W*", "E*"]),
            ([-139, 64, 0], [-1.0, 0.0, 0.0], ["E*", "W*"]),
        ]
        .into_iter()
        .enumerate()
        {
            let i = assemble(&mut r, &[bogey], front);
            let stay = vec![vec![crate::schedule::Condition::Delay {
                value: 2 + k as i32,
                unit: crate::schedule::TimeUnit::Seconds,
            }]];
            let entry = |n: &str| crate::schedule::Entry::station(n, stay.clone());
            r.trains[i].schedule = Some(crate::schedule::Schedule {
                entries: to.map(entry).to_vec(),
                cyclic: true,
                saved_progress: 0,
            });
        }
        let (mut trips, mut stood, mut longest) = ([0; 4], [0; 4], 0);
        let mut events = Vec::new();
        for _ in 0..36_000 {
            r.tick(&mut events);
            assert!(r.crashes.is_empty());
            for (i, t) in r.trains.iter().enumerate() {
                stood[i] = if t.train.speed == 0.0 {
                    stood[i] + 1
                } else {
                    0
                };
                longest = longest.max(stood[i]);
            }
            for e in events.iter().filter(|e| e.run == Run::Arrived) {
                trips[r.trains.iter().position(|t| t.id == e.id).unwrap()] += 1;
            }
        }
        assert!(trips.iter().all(|t| *t >= 25), "{trips:?}");
        assert!(longest < 60 * 20, "{longest} ticks");
    }

    #[test]
    fn a_train_looks_for_its_way_again_every_hundred_blocks() {
        for paused in [false, true] {
            let mut r = straight(400);
            let far = named(&mut r, [380, 64, 1], "Stop 1");
            r.ensure(curves());
            let a = assemble(&mut r, &[[10, 64, 0]], [1.0, 0.0, 0.0]);
            r.trains[a].schedule = Some(bound_for("Stop *"));
            let mut events = Vec::new();
            r.tick(&mut events);
            let started_at = r.trains[a].train.nav.as_ref().unwrap().started_at;
            r.trains[a].runtime.paused = paused;
            let near = named(&mut r, [250, 64, 1], "Stop 2");
            r.ensure(curves());
            let mut turned_at = None;
            for _ in 0..3000 {
                let left = r.trains[a]
                    .train
                    .nav
                    .as_ref()
                    .map(|n| (n.station, n.distance));
                r.tick(&mut events);
                let Some(nav) = &r.trains[a].train.nav else {
                    break;
                };
                if turned_at.is_none() && nav.station == near {
                    turned_at = left;
                    assert_eq!(nav.started_at, started_at);
                }
            }
            let stood = r.trains[a].train.at_station;
            if paused {
                assert_eq!((turned_at, stood), (None, Some(far)), "driven by hand");
            } else {
                let (was, left) = turned_at.unwrap();
                assert!(was == far && left > 320.0 && left < 322.0, "{left}");
                assert_eq!(stood, Some(near));
            }
        }
    }

    /// On its way, another mod's instruction is asked again where Create's own looks for its way: once
    /// it is due the train goes where it says now, and only `Next` ends the entry.
    #[test]
    fn another_mod_s_instruction_is_asked_again_on_the_way() {
        use crate::schedule::{Entry, Instruction, Known, Part, Probes, Start, State};
        let gone = std::cell::Cell::new(false);
        let known = Known {
            instruction: &|_: &str| (!gone.get()).then_some(true),
            ..Known::NONE
        };
        let near = at([250, 64, 1]);
        let answers = [
            Some(Start::Named("Stop 2".into())),
            Some(Start::To(vec![near])),
            Some(Start::To(Vec::new())),
            Some(Start::Retry),
            Some(Start::Next),
            None,
            // Its callback failed, so it is not registered any more.
            None,
        ];
        for (k, answer) in answers.into_iter().enumerate() {
            let mut r = straight(400);
            let far = named(&mut r, [380, 64, 1], "Stop 1");
            named(&mut r, [250, 64, 1], "Stop 2");
            r.ensure(curves());
            let a = assemble(&mut r, &[[10, 64, 0]], [1.0, 0.0, 0.0]);
            let mut schedule = bound_for("Stop 1");
            schedule.entries.insert(
                0,
                Entry {
                    instruction: Instruction::Addon(Part::new("m:go", Vec::new())),
                    conditions: vec![Vec::new()],
                },
            );
            r.trains[a].schedule = Some(schedule);
            let (mut events, mut asked, mut due) = (Vec::new(), 0, None);
            for tick in 0..3000 {
                let t = &mut r.trains[a];
                let on_the_way = t.train.nav.is_some();
                t.probes = Probes::default();
                if t.start_wanted(known) {
                    asked += usize::from(on_the_way);
                    gone.set(on_the_way && k == 6);
                    t.probes.start = if on_the_way {
                        answer.clone()
                    } else {
                        Some(Start::Named("Stop 1".into()))
                    };
                }
                let left = t.train.nav.as_ref().map_or(0.0, |n| n.distance);
                r.tick_with(&mut events, known);
                let t = &r.trains[a];
                assert!(tick == 0 || t.train.nav.is_some() || t.train.at_station.is_some());
                assert!(!t.runtime.paused, "{k}: not before it arrives");
                let changed = t.runtime.current == 1
                    || t.runtime.cooldown > 0
                    || t.train.nav.as_ref().is_some_and(|n| n.station == near);
                if due.is_none() && changed {
                    due = Some(left);
                    let nav = t.train.nav.as_ref().map(|n| n.station);
                    assert_eq!(nav, Some(if k < 2 { near } else { far }), "{k}");
                    assert_eq!(t.runtime.current, usize::from(k == 4));
                }
                if t.train.nav.is_none() && t.train.at_station.is_some() {
                    break;
                }
            }
            let t = &r.trains[a];
            assert_eq!(t.train.at_station, Some(if k < 2 { near } else { far }));
            assert_eq!(due.is_some(), k < 5, "{k}");
            assert!(
                due.is_none_or(|left| left > 320.0 && left < 322.0),
                "{due:?}"
            );
            // `Next` ended the entry: its conditions are not waited on.
            let state = if k == 4 {
                (1, State::PreTransit)
            } else {
                (0, State::PostTransit)
            };
            assert_eq!((t.runtime.current, t.runtime.state), state, "{k}");
            let all = match k {
                0 | 1 => 1..=6,
                6 => 1..=1,
                _ => 3..=12,
            };
            assert!(k == 4 || all.contains(&asked), "{k}: {asked}");
            gone.set(false);
        }
    }

    #[test]
    fn a_train_at_a_platform_keeps_its_place_as_it_looks_for_another_way() {
        let mut r = l_shape();
        let mut t = HashMap::new();
        line(&mut t, [3, 64, 0], [1, 0, 0], 80, TrackShape::Xo);
        line(&mut t, [-60, 64, 60], [1, 0, 0], 140, TrackShape::Xo);
        for (p, s) in t {
            r.set_track(at(p), s);
        }
        r.add_signal(at([-20, 64, 1]), SignalType::Cross, false);
        r.add_signal(at([30, 64, 1]), SignalType::Entry, false);
        r.add_signal(at([-20, 64, 61]), SignalType::Entry, false);
        named(&mut r, [70, 64, 1], "Far");
        named(&mut r, [70, 64, 61], "Other");
        let c = l_curves();
        r.ensure(std::iter::once((0, &c)));
        let a = assemble(&mut r, &[[-24, 64, 0]], [1.0, 0.0, 0.0]);
        let front = r.trains[a].train.points[0].at(&r.net.graph)[0];
        assert!((-24.0..-21.0).contains(&front), "at the platform: {front}");
        r.trains[a].train.at_station = Some(named(&mut r, [-22, 64, 1], "Here"));
        let b = assemble(&mut r, &[[-24, 64, 60]], [1.0, 0.0, 0.0]);
        for z in [0, 60] {
            assemble(&mut r, &[[50, 64, z]], [1.0, 0.0, 0.0]);
        }
        r.ensure(std::iter::once((0, &c)));
        r.trains[a].schedule = Some(bound_for("Far"));
        r.trains[b].schedule = Some(bound_for("Other"));
        let ids = [a, b].map(|i| r.trains[i].id);
        let mut events = Vec::new();
        for tick in 0..400 {
            r.tick(&mut events);
            assert!(tick < 40 || r.waiting_trains == ids, "{tick}");
        }
        assert_eq!(r.trains[a].train.speed, 0.0);
    }

    #[test]
    fn a_train_waiting_at_a_cross_signal_looks_for_another_way() {
        for kind in [SignalType::Cross, SignalType::Entry] {
            let mut r = l_shape();
            let mut t = HashMap::new();
            line(&mut t, [3, 64, 0], [1, 0, 0], 80, TrackShape::Xo);
            for (p, s) in t {
                r.set_track(at(p), s);
            }
            r.add_signal(at([-20, 64, 1]), kind, false);
            r.add_signal(at([30, 64, 1]), SignalType::Entry, false);
            r.add_signal(at([9, 64, 20]), SignalType::Entry, false);
            named(&mut r, [70, 64, 1], "Stop 1");
            let c = l_curves();
            r.ensure(std::iter::once((0, &c)));
            let a = assemble(&mut r, &[[-35, 64, 0]], [1.0, 0.0, 0.0]);
            // In the way: past the exit, or for the plain signal right behind it.
            let blocks = if kind == SignalType::Cross { 50 } else { 20 };
            assemble(&mut r, &[[blocks, 64, 0]], [1.0, 0.0, 0.0]);
            r.trains[a].schedule = Some(bound_for("Stop *"));
            let mut events = Vec::new();
            for _ in 0..300 {
                r.tick(&mut events);
            }
            let front = r.trains[a].train.points[0].at(&r.net.graph)[0];
            assert!(front > -21.5 && front < -19.0, "waits: {front}");
            let other = named(&mut r, [11, 64, 45], "Stop 2");
            r.ensure(std::iter::once((0, &c)));
            for _ in 0..60 {
                r.tick(&mut events);
            }
            let to = r.trains[a].train.nav.as_ref().unwrap().station;
            assert_eq!(to == other, kind == SignalType::Cross, "{kind:?}");
            for _ in 0..1500 {
                r.tick(&mut events);
            }
            let stood = r.trains[a].train.at_station;
            assert_eq!(stood == Some(other), kind == SignalType::Cross);
        }
    }
}
