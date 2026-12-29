//! Another mod's edge points (`create::api::trains::points`): blocks standing on the track as
//! track observers do (`TrackObserver`, `TrackTargetingBehaviour`), each adding its cost to the
//! route searches that cross it (`Navigation.search`'s penalties). As Create's edge points, they
//! stay on the graph while their column is unloaded, and are saved with the railway.

use super::railway::Railway;
use crate::network::{Place, PointPenalty, Target};

/// An addon edge point as the railway keeps it: the registered block it is (saved with it, so a
/// load without that block registered leaves it out), the cost it charges, and whether it stood on
/// the graph as last built.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EdgePoint {
    /// The registered block's id (`mymod:penalty_anchor`).
    pub block: String,
    pub cost: PointPenalty,
    /// Bound on the graph as last built (or as saved): it binds before the points that were not,
    /// so one placed later never takes its place, as in Create the first point there stays.
    pub held: bool,
}

/// The train an addon edge point last saw, and how long it still knows it (`TrackObserver`'s
/// `currentTrain` and `activated`).
#[derive(Clone, Copy, Debug)]
pub(super) struct Passed {
    pub activated: i32,
    pub key: u128,
}

impl Railway {
    /// The addon edge point at `pos` (of the registered `block`) placed, loaded or changed, with
    /// its pick (`None`: the track beside it, as a track observer with none) and its cost. A new
    /// point or a new pick stands on the graph once it is built again (`ensure`), with every
    /// train's path looked for again as for any change of track. A new cost alone changes the
    /// bound point in place: the graph is not built again, trains on their way keep their path,
    /// and the next route search pays the new cost. Whether anything saved changed.
    pub fn set_point(
        &mut self,
        pos: Place,
        block: &str,
        target: Option<Target>,
        cost: PointPenalty,
    ) -> bool {
        let moved = self.targets.get(&pos).copied() != target;
        match self.points.get_mut(&pos) {
            Some(p) if !moved => {
                let changed = p.block != block || p.cost != cost;
                if p.block != block {
                    block.clone_into(&mut p.block);
                }
                p.cost = cost;
                if self.net.has_point(pos) {
                    self.net.set_point_penalty(pos, Some(cost));
                }
                changed
            }
            _ => {
                // A new point, or a new spot for one: it holds no place on the graph yet.
                self.points.insert(
                    pos,
                    EdgePoint {
                        block: block.to_owned(),
                        cost,
                        held: false,
                    },
                );
                self.set_target(pos, target);
                self.passed.remove(&pos);
                // Off the graph until it is built again.
                self.net.set_point_penalty(pos, None);
                self.dirty = true;
                true
            }
        }
    }

    /// The addon edge point at `pos` as a save kept it (its pick read with the other picks):
    /// `held` if it stood on the graph then, so it binds first again.
    pub fn load_point(&mut self, pos: Place, block: &str, cost: PointPenalty, held: bool) {
        self.points.insert(
            pos,
            EdgePoint {
                block: block.to_owned(),
                cost,
                held,
            },
        );
        self.dirty = true;
    }

    /// The addon edge point at `pos` is gone (its block removed or turned into another, or its
    /// block no point now): its pick and its cost go at once, its place on the graph when the
    /// graph is built again. Whether there was one.
    pub fn remove_point(&mut self, pos: Place) -> bool {
        let point = self.points.remove(&pos).is_some();
        if point {
            self.targets.remove(&pos);
            self.turned.remove(&pos);
            self.passed.remove(&pos);
            self.net.set_point_penalty(pos, None);
            self.dirty = true;
        }
        point
    }

    /// Whether the addon edge point at `pos` stands on the graph as last built: placed, bound
    /// (its track there and no other point within 0.75: [`crate::network::Network::bind_points`])
    /// and neither moved nor removed since.
    pub fn point_bound(&self, pos: Place) -> bool {
        self.points.contains_key(&pos) && self.net.has_point(pos)
    }

    /// The key of the train over the bound addon edge point at `pos`
    /// (`TrackObserver.getCurrentTrain`), kept 3 ticks after its last wheel left or the train
    /// went, as a track observer stays lit.
    pub fn train_over(&self, pos: Place) -> Option<u128> {
        let passed = self.passed.get(&pos).filter(|_| self.point_bound(pos))?;
        Some(passed.key)
    }

    /// A saved railway came in, its graph built: the trains standing over addon edge points are
    /// known before the first tick, as Create's come back with them (`TrackObserver.read`).
    pub fn points_loaded(&mut self) {
        self.keep_observers_alive();
    }

    /// The addon edge points in the order they bind: those that stood on the graph as last built
    /// first (`held`), then by place.
    pub(super) fn points_to_bind(&self) -> Vec<(Place, PointPenalty)> {
        let mut points: Vec<(bool, Place, PointPenalty)> = self
            .points
            .iter()
            .map(|(p, e)| (!e.held, *p, e.cost))
            .collect();
        points.sort_unstable_by_key(|(fresh, p, _)| (*fresh, *p));
        points.into_iter().map(|(_, p, c)| (p, c)).collect()
    }

    /// After the graph was built: which addon edge points stand on it now.
    pub(super) fn hold_points(&mut self) {
        let net = &self.net;
        for (p, e) in &mut self.points {
            e.held = net.has_point(*p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::{Bezier, Mark, Overlap, PointKind, SignalType};
    use crate::track::TrackShape;
    use crate::track_curves::Curves;
    use crate::trains::navigation::{Found, SearchContext, search};
    use crate::trains::test_support::{assemble, at, l_curves, l_shape, line, straight};
    use std::collections::HashMap;

    const BLOCK: &str = "mymod:penalty_anchor";
    const EAST: [f64; 3] = [1.0, 0.0, 0.0];
    const WEST: [f64; 3] = [-1.0, 0.0, 0.0];

    /// No curves (each a fresh set of the same revision, so the graph isn't built for them).
    fn none() -> std::iter::Once<(usize, &'static Curves)> {
        let curves: &'static Curves = Box::leak(Box::default());
        std::iter::once((0, curves))
    }

    fn cost(penalty: u32, directional: bool) -> PointPenalty {
        PointPenalty {
            penalty,
            directional,
        }
    }

    /// Picked on the x track at `x`, looking east (`front` false): the trains running east.
    fn east(x: i32) -> Target {
        Target {
            track: [x, 64, 0],
            front: false,
            bezier: None,
        }
    }

    /// Picked on the x track at `x`, looking west.
    fn west(x: i32) -> Target {
        Target {
            front: true,
            ..east(x)
        }
    }

    /// The route search from `from` running along `way` to the station `target`, with other
    /// trains' path penalties `penalties`.
    fn found_with(
        r: &Railway,
        from: [f64; 3],
        way: [f64; 3],
        target: usize,
        penalties: &HashMap<usize, i32>,
    ) -> Option<Found> {
        let start = r.net.locate(0, from, way).expect("on the track");
        let present = HashMap::new();
        let cx = SearchContext {
            me: u32::MAX,
            penalties,
            present: &present,
            occupancy: &r.occupancy,
            ticks_waiting: 0,
            routes: &[None],
        };
        search(&r.net, start, &[target], &cx)
    }

    /// What the route from `from` along `way` to the station `target` costs (its penalties).
    fn route_cost(r: &Railway, from: [f64; 3], way: [f64; 3], target: usize) -> f64 {
        found_with(r, from, way, target, &HashMap::new())
            .expect("a route")
            .cost
    }

    /// An addon point knows the train over it for as long as a track observer beside it is lit.
    #[test]
    fn a_point_knows_the_train_over_it() {
        let mut r = straight(200);
        let (point, observer) = (at([60, 64, -1]), at([61, 64, 1]));
        r.set_point(point, BLOCK, None, cost(0, false));
        r.add_observer(observer, false);
        r.add_station(at([120, 64, 1]));
        r.ensure(none());
        assert!(r.point_bound(point));
        let a = assemble(&mut r, &[[14, 64, 0], [10, 64, 0]], EAST);
        let key = r.trains[a].key;
        let station = r.station_index(at([120, 64, 1])).unwrap();
        assert!(r.navigate(a, &[station]));
        let run = |r: &mut Railway| {
            let mut over = Vec::new();
            for tick in 0..2000 {
                r.tick(&mut Vec::new());
                if let Some(t) = r.train_over(point) {
                    assert_eq!(t, key);
                    over.push(tick);
                }
                if r.observers.get(&observer).is_some_and(|o| o.lit) {
                    assert!(!over.is_empty());
                }
                if r.trains[a].train.nav.is_none() {
                    break;
                }
            }
            over
        };
        let over = run(&mut r);
        let (first, last) = (over[0], *over.last().unwrap());
        assert!(first > 0 && last > first);
        assert_eq!(over.len(), last - first + 1, "without a gap");
        assert!(r.train_over(point).is_none());
        // Standing on one: it knows it, until the point or the train goes.
        // Between its two bogeys, 4 apart: its first wheel may be short of a block's middle.
        let x = r.trains[a].train.points[0].at(&r.net.graph)[0].floor() as i32 - 2;
        let under = at([x, 64, -1]);
        r.set_point(under, BLOCK, None, cost(0, false));
        r.ensure(none());
        r.tick(&mut Vec::new());
        assert_eq!(r.train_over(under), Some(key));
        // An addon's point is no observer of Create's: none lights for it.
        assert_eq!(r.observers.len(), 1);
        assert!(!r.observers[&observer].lit);
        r.remove_point(under);
        assert!(r.train_over(under).is_none());
        r.set_point(under, BLOCK, None, cost(0, false));
        r.ensure(none());
        r.tick(&mut Vec::new());
        assert!(r.train_over(under).is_some());
        // Its train taken apart, it stays known as long as when it drives off.
        let id = r.trains[a].id;
        r.remove_train(id);
        let left = (0..10).take_while(|_| {
            r.tick(&mut Vec::new());
            r.train_over(under) == Some(key)
        });
        assert_eq!(left.count(), 3);
        assert!(r.train_over(under).is_none() && r.passed.is_empty());
    }

    /// Saved with a train standing over it, a point knows it before the railway's first tick.
    #[test]
    fn a_loaded_point_knows_the_train_standing_over_it() {
        let mut r = straight(40);
        let point = at([12, 64, -1]);
        r.set_point(point, BLOCK, None, cost(0, false));
        r.ensure(none());
        let a = assemble(&mut r, &[[14, 64, 0], [10, 64, 0]], EAST);
        r.dirty = true;
        r.ensure(none());
        assert!(r.train_over(point).is_none());
        // A crashed one is on no track.
        r.trains[a].train.crashed = true;
        r.points_loaded();
        assert!(r.train_over(point).is_none());
        r.trains[a].train.crashed = false;
        r.dirty = true;
        r.ensure(none());
        r.points_loaded();
        assert_eq!(r.train_over(point), Some(r.trains[a].key));
        // Each tick finds it and keeps it, with no track observer on the railway.
        r.passed.clear();
        for _ in 0..10 {
            r.tick(&mut Vec::new());
            assert_eq!(r.train_over(point), Some(r.trains[a].key));
        }
        // Its track gone, it is no bound point.
        r.remove(at([12, 64, 0]));
        r.ensure(none());
        assert!(r.train_over(point).is_none());
    }

    /// Broken and put back, or set on another spot, a point doesn't name the train it saw before.
    #[test]
    fn a_point_that_goes_or_moves_forgets_its_train() {
        let mut r = straight(40);
        let point = at([12, 64, -1]);
        let elsewhere = Target {
            track: [30, 64, 0],
            front: false,
            bezier: None,
        };
        let went: [fn(&mut Railway, Place, Target); 3] = [
            |r, p, _| assert!(r.remove_point(p)),
            |r, p, _| r.remove(p),
            |r, p, to| assert!(r.set_point(p, BLOCK, Some(to), cost(0, false))),
        ];
        for go in went {
            r.set_point(point, BLOCK, None, cost(0, false));
            r.ensure(none());
            let seen = Passed {
                activated: 5,
                key: 7,
            };
            r.passed.insert(point, seen);
            assert_eq!(r.train_over(point), Some(7));
            go(&mut r, point, elsewhere);
            assert!(!r.passed.contains_key(&point));
        }
    }

    fn observer_of(r: &Railway, pos: Place) -> usize {
        r.net
            .observers
            .iter()
            .position(|o| o.owner == pos)
            .expect("bound")
    }

    #[test]
    fn a_point_costs_a_route_once_for_each_crossing() {
        // Track from x 0 to 99 (nodes at each chunk line), a station by x 90 (on 80..96); the
        // search starts at x 40.5 (on 32..48), running east.
        let mut r = straight(100);
        r.add_station(at([90, 64, 1]));
        r.set_point(at([60, 64, 1]), BLOCK, None, cost(500, false));
        r.set_point(at([70, 64, 1]), BLOCK, None, cost(250, false));
        r.ensure(none());
        let s = r.station_index(at([90, 64, 1])).unwrap();
        // Marked both ways, each paid once.
        assert_eq!(route_cost(&r, [40.5, 64.0, 0.5], EAST, s), 750.0);
        // On the first edge, one ahead of the start counts and one behind it does not.
        r.set_point(at([44, 64, 1]), BLOCK, None, cost(1000, false));
        r.set_point(at([36, 64, 1]), BLOCK, None, cost(10_000, false));
        r.ensure(none());
        assert_eq!(route_cost(&r, [40.5, 64.0, 0.5], EAST, s), 1750.0);
        // Without points the route is free.
        for x in [36, 44, 60, 70] {
            r.remove_point(at([x, 64, 1]));
        }
        r.ensure(none());
        assert!(r.net.observers.is_empty());
        assert_eq!(route_cost(&r, [40.5, 64.0, 0.5], EAST, s), 0.0);
    }

    #[test]
    fn a_directional_point_charges_only_the_way_its_target_faces() {
        let mut r = straight(100);
        r.add_station(at([90, 64, 1]));
        r.add_station(at([5, 64, 1]));
        let p = at([50, 64, 3]);
        r.set_point(p, BLOCK, Some(east(50)), cost(500, true));
        r.ensure(none());
        let (far, near) = (
            r.station_index(at([90, 64, 1])).unwrap(),
            r.station_index(at([5, 64, 1])).unwrap(),
        );
        let eastbound = |r: &Railway| route_cost(r, [10.5, 64.0, 0.5], EAST, far);
        let westbound = |r: &Railway| route_cost(r, [85.5, 64.0, 0.5], WEST, near);
        assert_eq!(eastbound(&r), 500.0);
        assert_eq!(westbound(&r), 0.0);
        // The edge its pick lies on pays; its reverse does not.
        let loc = r.net.target_location(&r.tracks, 0, &east(50)).unwrap();
        let i = observer_of(&r, p);
        assert_eq!(r.net.observers[i].even_forward, loc.edge.is_multiple_of(2));
        assert_eq!(r.net.observer_penalty(i, loc.edge), 500);
        assert_eq!(r.net.observer_penalty(i, loc.edge ^ 1), 0);
        // Picked looking west: on the reverse edge, the trains running west pay.
        r.set_point(p, BLOCK, Some(west(50)), cost(500, true));
        r.ensure(none());
        let i = observer_of(&r, p);
        assert_eq!(r.net.observers[i].even_forward, !loc.edge.is_multiple_of(2));
        assert_eq!(eastbound(&r), 0.0);
        assert_eq!(westbound(&r), 500.0);
        // Both ways when not directional.
        r.set_point(p, BLOCK, Some(west(50)), cost(500, false));
        assert_eq!(eastbound(&r), 500.0);
        assert_eq!(westbound(&r), 500.0);
        // With no pick it faces the way a track observer with none does: the trains that pass it
        // on their right (south of the track: those running east).
        r.remove_point(p);
        r.set_point(at([50, 64, 1]), BLOCK, None, cost(500, true));
        r.set_point(at([30, 64, -1]), BLOCK, None, cost(70, true));
        r.ensure(none());
        assert_eq!(westbound(&r), 70.0);
        assert_eq!(eastbound(&r), 500.0);
    }

    #[test]
    fn costs_add_up_saturating_at_the_largest_penalty() {
        let mut r = straight(100);
        r.add_station(at([90, 64, 1]));
        // A station passed (`STATION`), two points at the most, and another train's penalty.
        r.add_station(at([60, 64, -1]));
        r.set_point(at([50, 64, 1]), BLOCK, None, cost(u32::MAX, false));
        r.set_point(at([70, 64, 1]), BLOCK, None, cost(u32::MAX, false));
        r.set_point(
            at([44, 64, 1]),
            BLOCK,
            None,
            cost(i32::MAX as u32 + 1, false),
        );
        r.ensure(none());
        let i = observer_of(&r, at([50, 64, 1]));
        assert_eq!(r.net.observer_penalty(i, 0), i32::MAX);
        let i = observer_of(&r, at([44, 64, 1]));
        assert_eq!(r.net.observer_penalty(i, 1), i32::MAX);
        let s = r.station_index(at([90, 64, 1])).unwrap();
        let busy = r.net.blocks[&at([75, 64, 0])].edge;
        let penalties = HashMap::from([(busy, i32::MAX), (busy ^ 1, i32::MAX)]);
        let f = found_with(&r, [40.5, 64.0, 0.5], EAST, s, &penalties).unwrap();
        assert_eq!(f.cost, f64::from(i32::MAX));
        // A route is still found and taken past the most expensive points.
        let train = assemble(&mut r, &[[40, 64, 0]], EAST);
        assert!(r.navigate(train, &[s]));
    }

    #[test]
    fn a_point_breaks_a_tie_between_two_ways() {
        // Stations 30 behind and 40 ahead of a train both ways driven: no penalty either way,
        // so the way behind (`findPathTo` keeps the back's path on a tie).
        let mut r = straight(100);
        r.add_station(at([10, 64, 1]));
        r.add_station(at([80, 64, 1]));
        r.ensure(none());
        let a = assemble(&mut r, &[[40, 64, 0]], EAST);
        let back = r.station_index(at([10, 64, 1])).unwrap();
        let front = r.station_index(at([80, 64, 1])).unwrap();
        let behind = |r: &mut Railway| {
            r.trains[a].train.nav = None;
            assert!(r.navigate(a, &[back, front]));
            r.trains[a].train.nav.as_ref().unwrap().behind
        };
        assert!(behind(&mut r));
        // A point on the way behind: ahead.
        r.set_point(at([20, 64, 1]), BLOCK, None, cost(100, false));
        r.ensure(none());
        assert!(!behind(&mut r));
        // A dearer one ahead: behind again.
        r.set_point(at([60, 64, 1]), BLOCK, None, cost(200, false));
        r.ensure(none());
        assert!(behind(&mut r));
    }

    /// The L of `l_shape` with the x straight going on east past the turn to x 40: a junction at
    /// x 3. Stations by x 30 on the east branch and by z 40 on the south one, a train at x -30
    /// running east.
    fn junction() -> (Railway, usize, usize, usize) {
        let mut r = l_shape();
        let mut t = HashMap::new();
        line(&mut t, [3, 64, 0], [1, 0, 0], 38, TrackShape::Xo);
        for (p, s) in t {
            r.set_track(at(p), s);
        }
        r.add_station(at([30, 64, 1]));
        r.add_station(at([11, 64, 40]));
        r.ensure(std::iter::once((0, &l_curves())));
        let i = assemble(&mut r, &[[-30, 64, 0]], EAST);
        let east = r.station_index(at([30, 64, 1])).unwrap();
        let south = r.station_index(at([11, 64, 40])).unwrap();
        (r, i, east, south)
    }

    #[test]
    fn a_new_cost_is_paid_by_the_next_search_without_rerouting_trains_on_their_way() {
        let (mut r, i, east, south) = junction();
        let curves = l_curves();
        // The nearer station is down the east branch.
        assert!(r.navigate(i, &[east, south]));
        assert_eq!(
            r.trains[i].train.nav.as_ref().unwrap().station,
            at([30, 64, 1])
        );
        // A dear point on the east branch: the train takes the turn south.
        let p = at([20, 64, 1]);
        r.set_point(p, BLOCK, None, cost(1000, false));
        r.ensure(std::iter::once((0, &curves)));
        assert!(r.point_bound(p));
        assert!(r.navigate(i, &[east, south]));
        let nav = r.trains[i].train.nav.clone().unwrap();
        assert_eq!(nav.station, at([11, 64, 40]));
        // Free now: the bound point changes in place. The graph is not built again and the
        // train keeps its way, through a few ticks too.
        r.set_point(p, BLOCK, None, cost(0, false));
        assert!(!r.dirty);
        assert!(r.point_bound(p));
        assert_eq!(r.net.observer_penalty(observer_of(&r, p), 0), 0);
        assert!(!r.ensure(std::iter::once((0, &curves))));
        assert_eq!(r.trains[i].train.nav.as_ref(), Some(&nav));
        let mut events = Vec::new();
        for _ in 0..5 {
            r.tick(&mut events);
        }
        let kept = r.trains[i].train.nav.as_ref().unwrap();
        assert_eq!((kept.station, &kept.path), (nav.station, &nav.path));
        // The next search pays the new cost: east again.
        assert!(r.navigate(i, &[east, south]));
        assert_eq!(
            r.trains[i].train.nav.as_ref().unwrap().station,
            at([30, 64, 1])
        );
        // Dear again, in place: still no rebuild, and the search after takes the turn.
        r.set_point(p, BLOCK, None, cost(5000, false));
        assert!(!r.dirty);
        assert!(r.navigate(i, &[east, south]));
        assert_eq!(
            r.trains[i].train.nav.as_ref().unwrap().station,
            at([11, 64, 40])
        );
    }

    #[test]
    fn a_point_binds_only_where_a_picked_track_observer_could_stand() {
        // A station, a signal and one of Create's track observers north of the track, an edge
        // point south of each (the same place on the graph), two edge points on one place, two a
        // block apart and two signals on one place.
        let mut r = straight(100);
        r.add_station(at([20, 64, 1]));
        r.add_signal(at([30, 64, 1]), SignalType::Entry, false);
        r.add_observer(at([40, 64, 1]), false);
        r.add_signal(at([70, 64, 1]), SignalType::Entry, false);
        r.add_signal(at([70, 64, -1]), SignalType::Entry, false);
        r.add_station(at([90, 64, 1]));
        let refused = [
            (at([20, 64, -1]), 1),
            (at([30, 64, -1]), 2),
            (at([40, 64, -1]), 4),
            (at([50, 64, 1]), 8),
        ];
        let bound = [
            (at([50, 64, -1]), 16),
            (at([60, 64, 1]), 32),
            (at([61, 64, 1]), 64),
        ];
        for (p, c) in refused.iter().chain(&bound) {
            r.set_point(*p, BLOCK, None, cost(*c, false));
        }
        r.ensure(none());
        for (p, _) in refused {
            assert!(!r.point_bound(p), "{p:?}");
            assert!(!r.net.bound.contains_key(&p), "{p:?}");
            assert!(r.points.contains_key(&p), "still placed");
        }
        for (p, _) in bound {
            assert!(r.point_bound(p), "{p:?}");
        }
        // Create's observer and the three bound points, each marked once each way.
        assert_eq!(r.net.observers.len(), 4);
        let marked = r
            .net
            .marks
            .iter()
            .flatten()
            .filter(|(_, m)| matches!(m, Mark::Observer(_)))
            .count();
        assert_eq!(marked, 8);
        // The two signals at x 70 are still one boundary.
        assert_eq!(r.net.signals.len(), 2);
        // Only the bound points cost the route: the station passed is `STATION` (50), the free
        // signals nothing.
        let s = r.station_index(at([90, 64, 1])).unwrap();
        assert_eq!(
            route_cost(&r, [10.5, 64.0, 0.5], EAST, s),
            50.0 + 16.0 + 32.0 + 64.0
        );
        // A station, signal or observer picked where a point stands is occupied, as by any point.
        for kind in [PointKind::Signal, PointKind::Station, PointKind::Observer] {
            assert_eq!(
                r.net.overlap(&r.tracks, 0, &east(61), kind),
                Overlap::Occupied
            );
        }
        assert_eq!(
            r.net.overlap(&r.tracks, 0, &east(64), PointKind::Signal),
            Overlap::Valid
        );
        // Picked on a crossing (no curve): no junction takes a point.
        let mut r = Railway::default();
        let mut t = HashMap::new();
        line(&mut t, [0, 64, 5], [1, 0, 0], 21, TrackShape::Xo);
        line(&mut t, [10, 64, 0], [0, 0, 1], 11, TrackShape::Zo);
        t.insert([10, 64, 5], TrackShape::CrO);
        for (p, s) in t {
            r.set_track(at(p), s);
        }
        let p = at([11, 64, 6]);
        let crossing = Target {
            track: [10, 64, 5],
            front: false,
            bezier: None,
        };
        r.set_point(p, BLOCK, Some(crossing), cost(10, false));
        r.ensure(none());
        assert!(!r.point_bound(p));
        assert!(r.net.observers.is_empty());
    }

    #[test]
    fn a_point_picked_on_a_curve_stands_on_it() {
        let station = at([11, 64, 40]);
        let p = at([5, 64, 4]);
        let on_curve = |front| Target {
            track: [2, 64, 0],
            front,
            bezier: Some(Bezier {
                key: [10, 64, 8],
                segment: 3,
            }),
        };
        let run = |front, directional| {
            let mut r = l_shape();
            r.add_station(station);
            r.set_point(p, BLOCK, Some(on_curve(front)), cost(500, directional));
            r.ensure(std::iter::once((0, &l_curves())));
            assert!(r.point_bound(p));
            let o = r.net.observers[observer_of(&r, p)];
            assert!(r.net.graph.edges[o.at.edge].turn.is_some(), "on the curve");
            let loc = r
                .net
                .target_location(&r.tracks, 0, &on_curve(front))
                .unwrap();
            assert_eq!(o.even_forward, loc.edge.is_multiple_of(2));
            let s = r.station_index(station).unwrap();
            route_cost(&r, [-30.5, 64.0, 0.5], EAST, s)
        };
        // Picked from its track block's end: the trains running into the curve from the x
        // straight pay.
        assert_eq!(run(false, true), 500.0);
        assert_eq!(run(true, true), 0.0);
        assert_eq!(run(true, false), 500.0);
    }

    #[test]
    fn a_point_follows_the_graph_as_it_is_built_again() {
        let mut r = straight(40);
        let p = at([20, 64, 1]);
        r.set_point(p, BLOCK, None, cost(100, false));
        assert!(!r.point_bound(p), "not before the graph is built");
        r.ensure(none());
        assert!(r.point_bound(p));
        let at_first = r.net.observers[observer_of(&r, p)].at;
        // Its track gone: on no track, no cost. Back: bound where it was.
        r.remove(at([20, 64, 0]));
        r.ensure(none());
        assert!(!r.point_bound(p));
        assert!(r.net.observers.is_empty());
        assert!(r.points.contains_key(&p));
        r.set_track(at([20, 64, 0]), TrackShape::Xo);
        r.ensure(none());
        assert!(r.point_bound(p));
        assert_eq!(r.net.observers[observer_of(&r, p)].at, at_first);
        // A new pick waits for the graph; then it faces the new way at the same place.
        r.set_point(p, BLOCK, Some(east(20)), cost(100, true));
        assert!(!r.point_bound(p));
        assert!(r.dirty);
        r.ensure(none());
        let o = r.net.observers[observer_of(&r, p)];
        let way = o.even_forward;
        r.set_point(p, BLOCK, Some(west(20)), cost(100, true));
        r.ensure(none());
        let turned = r.net.observers[observer_of(&r, p)];
        assert_eq!(turned.even_forward, !way);
        assert!((turned.at.position - o.at.position).abs() < 1e-9);
        assert_eq!(turned.at.edge, o.at.edge);
        // Removed: no cost at once, its mark gone with the next build.
        let i = observer_of(&r, p);
        r.remove_point(p);
        assert!(!r.point_bound(p));
        assert_eq!(r.net.observer_penalty(i, 0), 0);
        assert_eq!(r.net.observer_penalty(i, 1), 0);
        assert!(!r.targets.contains_key(&p));
        assert!(r.dirty);
        r.ensure(none());
        assert!(r.net.observers.is_empty());
        assert!(r.net.marks.iter().all(Vec::is_empty));
        // Taken away with its block as any other point.
        r.set_point(p, BLOCK, None, cost(100, false));
        r.ensure(none());
        assert!(r.point_bound(p));
        r.remove(p);
        assert!(!r.point_bound(p));
        assert!(!r.points.contains_key(&p));
    }

    #[test]
    fn a_point_bound_before_keeps_its_place_from_one_placed_later() {
        // A beside the track at x 91; B, placed later, picks the same place from x 89 (it sorts
        // first by place).
        let (a, b) = (at([91, 64, 1]), at([89, 64, 3]));
        let mut r = straight(100);
        r.set_point(a, BLOCK, None, cost(100, false));
        r.ensure(none());
        assert!(r.point_bound(a));
        assert!(r.points[&a].held);
        r.set_point(b, BLOCK, Some(east(91)), cost(5, false));
        r.ensure(none());
        assert!(r.point_bound(a), "the first point stays");
        assert!(!r.point_bound(b));
        assert!(!r.points[&b].held);
        // Its cost changed in place, or the graph built again for other track: still first.
        r.set_point(a, BLOCK, None, cost(300, false));
        r.set_track(at([99, 64, 0]), TrackShape::Xo);
        r.remove(at([99, 64, 0]));
        r.ensure(none());
        assert!(r.point_bound(a) && !r.point_bound(b));
        // As a save reads them back: A held, so first again.
        let mut back = straight(100);
        back.set_target(b, Some(east(91)));
        back.load_point(b, BLOCK, cost(5, false), false);
        back.load_point(a, BLOCK, cost(300, false), true);
        back.ensure(none());
        assert!(back.point_bound(a) && !back.point_bound(b));
        assert_eq!(back.net.observer_penalty(observer_of(&back, a), 0), 300);
        // Neither held: by place, B.
        let mut fresh = straight(100);
        fresh.set_target(b, Some(east(91)));
        fresh.load_point(b, BLOCK, cost(5, false), false);
        fresh.load_point(a, BLOCK, cost(300, false), false);
        fresh.ensure(none());
        assert!(fresh.point_bound(b) && !fresh.point_bound(a));
        // A gone: B takes the place.
        assert!(r.remove_point(a));
        r.ensure(none());
        assert!(r.point_bound(b));
        assert!(r.points[&b].held);
        // A new pick is a new place: it holds none until bound there.
        r.set_point(b, BLOCK, Some(west(91)), cost(5, false));
        assert!(!r.points[&b].held);
    }

    #[test]
    fn what_a_point_change_reports_as_saved() {
        let mut r = straight(40);
        let p = at([20, 64, 1]);
        assert!(r.set_point(p, BLOCK, None, cost(5, false)));
        assert!(!r.set_point(p, BLOCK, None, cost(5, false)), "the same");
        assert!(r.set_point(p, BLOCK, None, cost(6, false)));
        assert!(r.set_point(p, BLOCK, None, cost(6, true)));
        assert!(r.set_point(p, "mymod:toll", None, cost(6, true)));
        assert_eq!(r.points[&p].block, "mymod:toll");
        assert!(r.set_point(p, "mymod:toll", Some(east(20)), cost(6, true)));
        assert!(r.remove_point(p));
        assert!(!r.remove_point(p));
        assert!(!r.targets.contains_key(&p));
    }

    #[test]
    fn a_point_on_a_line_without_trains_or_signals_binds_at_the_next_tick() {
        let mut r = straight(40);
        let mut events = Vec::new();
        r.ensure(none());
        r.tick(&mut events);
        assert!(r.idle(none()));
        let p = at([20, 64, 1]);
        r.set_point(p, BLOCK, None, cost(5, false));
        assert!(!r.idle(none()), "the graph is to be built for it");
        assert!(!r.point_bound(p));
        // The railway's tick builds it when not idle.
        assert!(r.ensure(none()));
        assert!(r.point_bound(p));
        r.tick(&mut events);
        assert!(r.idle(none()));
        // A new cost alone keeps it idle; a point taken off builds again.
        r.set_point(p, BLOCK, None, cost(9, false));
        assert!(r.idle(none()));
        r.remove_point(p);
        assert!(r.idle(none()), "no point, no signal: nothing to build for");
    }
}
