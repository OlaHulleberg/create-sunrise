//! Track observers (`TrackObserver`, `TrackObserverBlockEntity`).

use super::points::Passed;
use super::railway::Railway;
use super::train::TrainOnTrack;
use crate::network::Place;

/// `TrackObserver.keepAlive`'s count: decremented before and after the trains move each tick
/// (`tickPoints` both times), so an observer stays lit 3 ticks after the last one leaves.
pub const OBSERVER_KEEP_ALIVE: i32 = 8;

/// A track observer (`TrackObserver` with its block): whether its filter holds anything (it then
/// sees only trains with cargo that passes: [`Railway::observers_asking`]), its `activated` count,
/// the train it last saw (`currentTrain`), and whether its block is lit (`powered`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ObserverBlock {
    pub filtered: bool,
    pub activated: i32,
    pub train: Option<u32>,
    pub lit: bool,
}

impl ObserverBlock {
    /// `TrackObserver.tick`.
    fn tick(&mut self) {
        if self.activated > 0 {
            self.activated -= 1;
        }
        if self.activated <= 0 {
            self.train = None;
        }
    }
}

impl Railway {
    /// A track observer placed (or loaded) beside a track: on the graph when it is next built.
    pub fn add_observer(&mut self, pos: Place, lit: bool) {
        if let std::collections::hash_map::Entry::Vacant(e) = self.observers.entry(pos) {
            e.insert(ObserverBlock {
                lit,
                ..Default::default()
            });
            self.dirty = true;
            // A block loaded lit with no train over it goes dark (`tick`).
            self.observers_active |= lit;
        }
    }

    /// The observer's block came in, perhaps as it was before the light last changed.
    pub fn show_observer(&mut self, pos: Place) {
        if let Some(o) = self.observers.get(&pos) {
            self.observer_changes.push((pos, o.lit));
        }
    }

    /// `setFilterAndNotify`: whether the observer's filter holds anything.
    pub fn set_observer_filtered(&mut self, pos: Place, filtered: bool) {
        if let Some(o) = self.observers.get_mut(&pos) {
            o.filtered = filtered;
        }
    }

    /// The observers each train stands over now (`collectInitiallyOccupiedSignalBlocks` for
    /// them, and the listeners as it runs), for the trains `which` gives.
    pub(super) fn occupy_observers(&mut self, which: impl Fn(&TrainOnTrack) -> bool) {
        if self.net.observers.is_empty() {
            self.occupied.clear();
            return;
        }
        for t in &self.trains {
            if !t.train.bound || !which(t) {
                continue;
            }
            // Create's own observers, and addon edge points (`Railway::passed`).
            let over: Vec<Place> = self
                .net
                .observers
                .iter()
                .filter(|o| {
                    self.observers.contains_key(&o.owner) || self.points.contains_key(&o.owner)
                })
                .filter(|o| self.net.covers(&t.train.points, o.at))
                .map(|o| o.owner)
                .collect();
            self.occupied.insert(t.id, over);
        }
    }

    /// The trains over an observer whose filter holds something, with their carriages: it sees one
    /// only if something in its cargo passes (`tickOccupiedObservers`).
    pub fn observers_asking(&self) -> Vec<(u32, usize, Place)> {
        let running = |t: &&TrainOnTrack| t.train.bound && !t.train.crashed;
        let mut asking = Vec::new();
        for t in self.trains.iter().filter(running) {
            let over = self.occupied.get(&t.id).into_iter().flatten();
            let filtered = over.filter(|p| self.observers.get(p).is_some_and(|o| o.filtered));
            asking.extend(filtered.map(|p| (t.id, t.cars.len(), *p)));
        }
        asking
    }

    /// `tickOccupiedObservers`: each train keeps the observers and addon edge points it stands
    /// over alive, but for one off the track or crashed (`graph` null).
    pub(super) fn keep_observers_alive(&mut self) {
        let mut occupied = std::mem::take(&mut self.occupied);
        // In the trains' order: of two over one point the later is always the one it knows.
        for t in &self.trains {
            if !t.train.bound || t.train.crashed {
                continue;
            }
            let Some(over) = occupied.remove(&t.id) else {
                continue;
            };
            for p in &over {
                if let Some(o) = self.observers.get_mut(p) {
                    if !o.filtered || self.observers_passed.contains(&(t.id, *p)) {
                        o.activated = OBSERVER_KEEP_ALIVE;
                        o.train = Some(t.id);
                    }
                } else if self.points.contains_key(p) {
                    let passed = Passed {
                        activated: OBSERVER_KEEP_ALIVE,
                        key: t.key,
                    };
                    self.passed.insert(*p, passed);
                }
            }
            self.occupied.insert(t.id, over);
        }
    }

    /// `tickPoints` for the observers: each counts down; a block whose light changes is told.
    pub(super) fn tick_observers(&mut self) -> bool {
        let mut active = false;
        for o in self.observers.values_mut() {
            o.tick();
            active |= o.activated > 0;
        }
        self.passed.retain(|_, p| {
            p.activated -= 1;
            p.activated > 0
        });
        active || !self.passed.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::track::TrackShape;
    use crate::track_curves::Curves;
    use crate::trains::test_support::{assemble, at, straight};
    use crate::trains::train::Run;

    #[test]
    fn an_observer_is_lit_while_a_train_passes_over_it() {
        // An observer beside the track at x 60, a filtered one at x 61, a station at x 120 and a
        // two-bogey train from x 10.
        let mut r = straight(200);
        r.add_observer(at([60, 64, 1]), false);
        r.add_observer(at([61, 64, -1]), false);
        r.set_observer_filtered(at([61, 64, -1]), true);
        r.add_station(at([120, 64, 1]));
        r.ensure(std::iter::once((0, &Curves::default())));
        assert_eq!(r.net.observers.len(), 2);
        let a = assemble(&mut r, &[[14, 64, 0], [10, 64, 0]], [1.0, 0.0, 0.0]);
        // The graph ran before the train: what it stands over is looked at as it moves.
        let station = r.station_index(at([120, 64, 1])).unwrap();
        assert!(r.navigate(a, &[station]));
        let mut events = Vec::new();
        let mut lit_from = None;
        let mut dark_at = None;
        for tick in 0..2000 {
            r.tick(&mut events);
            for (p, lit) in r.observer_changes.drain(..) {
                assert_eq!(p, at([60, 64, 1]), "the filtered one sees no cargo");
                if lit {
                    lit_from = Some(tick);
                } else {
                    dark_at = Some(tick);
                }
            }
            if events.iter().any(|e| e.run == Run::Arrived) {
                break;
            }
        }
        let (lit, dark) = (lit_from.unwrap(), dark_at.unwrap());
        assert!(dark > lit);
        // While lit, the train's points were over x 60.5 (the observer's track point); it went
        // dark 3 ticks after the last of them passed (8, counted down twice a tick).
        assert!(r.observers[&at([60, 64, 1])].train.is_none());
        assert!(!r.observers[&at([60, 64, 1])].lit);
        assert!(r.idle(std::iter::once((0, &Curves::default()))) || !r.trains.is_empty());
        // Without trains and with every observer dark, a tick does nothing.
        r.trains.clear();
        r.tick(&mut events);
        assert!(r.idle(std::iter::once((0, &Curves::default()))));
    }

    #[test]
    fn a_filtered_observer_sees_a_train_whose_cargo_passes() {
        let mut r = straight(60);
        let filtered = at([20, 64, 1]);
        r.add_observer(filtered, false);
        r.add_observer(at([21, 64, 1]), false);
        r.set_observer_filtered(filtered, true);
        r.ensure(std::iter::empty());
        assemble(&mut r, &[[22, 64, 0], [18, 64, 0]], [1.0, 0.0, 0.0]);
        r.occupy_observers(|_| true);
        let id = r.trains[0].id;
        assert_eq!(r.observers_asking(), [(id, 2, filtered)]);
        r.keep_observers_alive();
        assert_eq!(r.observers[&filtered].train, None);
        r.observers_passed.insert((id, filtered));
        r.keep_observers_alive();
        assert_eq!(r.observers[&filtered].train, Some(id));
        r.trains[0].train.crashed = true;
        assert_eq!(r.observers_asking(), []);
    }

    #[test]
    fn a_train_just_assembled_is_known_before_it_moves() {
        let mut r = straight(100);
        let (observer, point) = (at([20, 64, 1]), at([20, 64, -1]));
        r.add_observer(observer, false);
        let cost = crate::network::PointPenalty {
            penalty: 0,
            directional: false,
        };
        let elsewhere = at([19, 64, -1]);
        r.set_point(elsewhere, "mymod:anchor", None, cost);
        r.set_point(point, "mymod:anchor", None, cost);
        r.ensure(std::iter::once((0, &Curves::default())));
        let i = assemble(&mut r, &[[22, 64, 0], [18, 64, 0]], [1.0, 0.0, 0.0]);
        let train = r.trains.remove(i);
        let key = train.key;
        r.add_train(train);
        for _ in 0..5 {
            r.tick(&mut Vec::new());
            assert!(r.observers[&observer].lit);
            assert_eq!(r.train_over(elsewhere), Some(key));
        }
        // Of two there, always the one that came later.
        let mut other = r.trains[0].clone();
        (other.id, other.key) = (r.next_id(), r.next_key(1));
        let second = other.key;
        r.add_train(other);
        r.tick(&mut Vec::new());
        assert_eq!(r.train_over(elsewhere), Some(second));
    }

    #[test]
    fn a_train_assembled_over_an_observer_lights_it() {
        let mut r = straight(100);
        r.add_observer(at([20, 64, 1]), false);
        r.ensure(std::iter::once((0, &Curves::default())));
        assemble(&mut r, &[[22, 64, 0], [18, 64, 0]], [1.0, 0.0, 0.0]);
        // A rebuilt graph looks at what each train stands over.
        r.set_track(at([150, 64, 0]), TrackShape::Xo);
        r.ensure(std::iter::once((0, &Curves::default())));
        let mut events = Vec::new();
        r.tick(&mut events);
        assert_eq!(r.observer_changes, vec![(at([20, 64, 1]), true)]);
        assert_eq!(
            r.observers[&at([20, 64, 1])].activated,
            OBSERVER_KEEP_ALIVE - 1
        );
        // Across a node (the chunk line at x 16): both sides of it are under the train, past
        // it nothing is.
        let mut r = straight(100);
        for x in [15, 16, 25] {
            r.add_observer(at([x, 64, 1]), false);
        }
        r.ensure(std::iter::once((0, &Curves::default())));
        let i = assemble(&mut r, &[[19, 64, 0], [13, 64, 0]], [1.0, 0.0, 0.0]);
        let points = r.trains[i].train.points.clone();
        let covered: Vec<Place> = r
            .net
            .observers
            .iter()
            .filter(|o| r.net.covers(&points, o.at))
            .map(|o| o.owner)
            .collect();
        assert_eq!(covered, vec![at([15, 64, 1]), at([16, 64, 1])]);
    }
}
