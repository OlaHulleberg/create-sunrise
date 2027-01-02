//! Putting a train that stands still back on the track (`TrainRelocator`).

use super::carriage::WHEEL_SPACING;
use super::navigation::Control;
use super::railway::Railway;
use super::train::Train;
use crate::bezier::Vec3;
use crate::graph::Point;
use crate::network::Location;

impl Train {
    /// How far ahead of the one before it each wheel stands, the rear one first
    /// (`Train.forEachTravellingPointBackwards`): a bogey's wheels its wheel spacing apart, the
    /// gaps between bogeys their spacing less the halves of the two bogeys' wheel spacings.
    fn wheel_steps(&self) -> Vec<f64> {
        let spacing = |b: usize| self.bogeys.get(b).map_or(WHEEL_SPACING, |k| k.spacing);
        let mut steps = vec![0.0];
        let mut last_half = 0.0;
        for (c, shape) in self.carriages.iter().enumerate().rev() {
            let trail = spacing(self.last_bogey(c));
            if steps.len() > 1 {
                let gap = self.spacing.get(c).copied().unwrap_or(0);
                steps.push(f64::from(gap) - last_half - trail / 2.0);
            }
            steps.push(trail);
            last_half = trail / 2.0;
            if shape.two {
                let lead = spacing(shape.first);
                steps.push(f64::from(shape.bogey_spacing) - last_half - lead / 2.0);
                steps.push(lead);
                last_half = lead / 2.0;
            }
        }
        steps
    }
}

impl Railway {
    /// Where `relocate` puts the wheels of the train at index `i` with the rear one at `start`, the
    /// rear one first: all of them and true, or false and those up to the first that can't stand
    /// there, as the track ends, a portal is in the way or another train is.
    fn relocated(&self, i: usize, start: Location) -> (Vec<Point>, bool) {
        let g = &self.net.graph;
        let dim = self.net.keys[g.edges[start.edge].from].dim;
        let mut probe = Point {
            edge: start.edge,
            position: start.position,
            blocked: false,
        };
        let mut points: Vec<Point> = Vec::new();
        for step in self.trains[i].train.wheel_steps() {
            probe.travel(
                g,
                step,
                |from, onward| Control::Steer(0).select(g, from, onward, false),
                |_| true,
            );
            points.push(probe);
            if probe.blocked {
                return (points, false);
            }
        }
        let met = points
            .windows(2)
            .position(|w| self.meets(i, dim, w[0].at(g), w[1].at(g)).is_some());
        if let Some(met) = met {
            points.truncate(met + 2);
        }
        (points, met.is_none())
    }

    /// `TrainRelocator.relocateClient(.., simulate)`'s `toVisualise`: where `relocate` would put
    /// the wheels of train `id` at `start` ([`Network::relocation_start`]), the rear one first (as
    /// `TravellingPoint.getPosition`, a block over the track), and whether it fits there.
    ///
    /// [`Network::relocation_start`]: crate::network::Network::relocation_start
    pub fn relocation(&self, id: u32, start: Location) -> Option<(Vec<Vec3>, bool)> {
        let i = self.trains.iter().position(|t| t.id == id)?;
        let (points, fits) = self.relocated(i, start);
        let g = &self.net.graph;
        Some((points.iter().map(|p| p.lifted(g)).collect(), fits))
    }

    /// `TrainRelocator.relocate`: train `id` put on the track with its rear wheel at `start` and
    /// the rest ahead of it, the way `start`'s edge runs; standing still, bound nowhere. False (and the train unchanged) while it moves or where it
    /// doesn't fit.
    pub fn relocate(&mut self, id: u32, start: Location) -> bool {
        let Some(i) = self.trains.iter().position(|t| t.id == id) else {
            return false;
        };
        if self.trains[i].train.running_speed() != 0.0 {
            return false;
        }
        let (mut points, fits) = self.relocated(i, start);
        if !fits {
            return false;
        }
        points.reverse();
        let t = &mut self.trains[i];
        let train = &mut t.train;
        train.points = points;
        train.speed = 0.0;
        train.nav = None;
        train.at_station = None;
        train.manual = None;
        train.reserved.clear();
        train.cancel_stall();
        // Back on the track (`train.derailed = false`, `train.graph = graph`).
        train.bound = true;
        train.derailed = false;
        train.crashed = false;
        train.remember(&self.net);
        train.presence.clear();
        train.manage(&self.net.graph);
        train.status.successful_migration();
        t.runtime.interrupted();
        t.fresh = true;
        self.unstalled.push(id);
        self.signals_dirty = true;
        // `collectInitiallyOccupiedSignalBlocks`.
        self.occupy_observers(|t| t.id == id);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::{Bezier, Target};
    use crate::track::TrackShape;
    use crate::track_curves::Curves;
    use crate::trains::carriage::Bogey;
    use crate::trains::test_support::{
        assemble, at, l_curves, l_shape, line, portal_railway, push, straight,
        three_carriage_layout,
    };
    use std::collections::HashMap;

    const EAST: Vec3 = [1.0, 0.0, 0.0];

    fn target(track: [i32; 3]) -> Target {
        Target {
            track,
            front: false,
            bezier: None,
        }
    }

    fn start(r: &Railway, track: [i32; 3], look: Vec3) -> Option<Location> {
        r.net.relocation_start(&r.tracks, 0, &target(track), look)
    }

    fn put(r: &mut Railway, id: u32, track: [i32; 3], look: Vec3) -> bool {
        start(r, track, look).is_some_and(|at| r.relocate(id, at))
    }

    fn shown_at(r: &Railway, id: u32, track: [i32; 3], look: Vec3) -> Option<(Vec<Vec3>, bool)> {
        r.relocation(id, start(r, track, look)?)
    }

    fn xs(r: &Railway, i: usize) -> Vec<f64> {
        let points = &r.trains[i].train.points;
        points.iter().map(|p| p.at(&r.net.graph)[0]).collect()
    }

    #[test]
    fn a_train_relocates_with_its_rear_wheel_on_the_track_and_the_rest_ahead() {
        let mut r = straight(100);
        r.ensure(std::iter::once((0, &Curves::default())));
        let l = three_carriage_layout();
        let train = Train::assembled(
            &r.net,
            0,
            [30.5, 64.0, 0.5],
            [-1.0, 0.0, 0.0],
            &l,
            &[Bogey::SMALL; 4],
        );
        let a = push(&mut r, train.unwrap());
        let id = r.trains[a].id;
        let before = xs(&r, a);
        let shape: Vec<f64> = before.iter().map(|x| before[0] - x).collect();
        assert!(put(&mut r, id, [50, 64, 0], EAST));
        let after = xs(&r, a);
        assert!((after[7] - 50.5).abs() < 1.0e-6, "{after:?}");
        for (x, back) in after.iter().zip(&shape) {
            assert!((after[0] - x - back).abs() < 1.0e-6, "{after:?} {shape:?}");
        }
        // Looking west the same click faces it west.
        assert!(put(&mut r, id, [50, 64, 0], [-1.0, 0.0, 0.0]));
        let after = xs(&r, a);
        assert!((after[7] - 50.5).abs() < 1.0e-6 && after[0] < after[7]);
        // Off the end of the track, or no track: refused, the train as it was.
        let kept = r.trains[a].train.clone();
        assert!(!put(&mut r, id, [95, 64, 0], EAST));
        assert!(!put(&mut r, id, [8, 70, 0], EAST));
        assert_eq!(r.trains[a].train, kept);
        // What is shown ends at the track's end.
        let (shown, fits) = shown_at(&r, id, [95, 64, 0], EAST).unwrap();
        assert!(!fits && shown.len() < 8);
        assert!((shown[0][0] - 95.5).abs() < 1.0e-6, "{shown:?}");
        // Along z, looking north (-z) at a slant.
        let mut r = Railway::default();
        let mut tracks = HashMap::new();
        line(&mut tracks, [0, 64, -50], [0, 0, 1], 100, TrackShape::Zo);
        for (p, s) in tracks {
            r.set_track(at(p), s);
        }
        r.ensure(std::iter::once((0, &Curves::default())));
        let a = assemble(&mut r, &[[0, 64, 0], [0, 64, 4]], [0.0, 0.0, -1.0]);
        let id = r.trains[a].id;
        assert!(put(&mut r, id, [0, 64, 15], [-0.7, 0.0, -0.7]));
        let g = &r.net.graph;
        let zs: Vec<f64> = (r.trains[a].train.points.iter())
            .map(|p| p.at(g)[2])
            .collect();
        assert_eq!(zs, [9.5, 11.5, 13.5, 15.5]);
    }

    #[test]
    fn a_train_of_mixed_wheel_spacings_relocates_keeping_each_bogey_s_wheels() {
        use crate::trains::assembly::layout_spaced;
        use crate::trains::carriage::{AddonBogey, BogeySize};
        use crate::trains::test_support::structure;
        let addon = |spacing: f64| {
            let record = AddonBogey {
                block: "mymod:b".into(),
                style: "mymod:s".into(),
                state: "mymod:b".into(),
                carried: None,
                model: "mymod:b".into(),
                shown: None,
                data: Vec::new(),
                physical: true,
            };
            Bogey::addon(BogeySize::Small, 0.5, spacing, record).unwrap()
        };
        // Two bogeys of one carriage at the front, then single ones; and a single one at the
        // front, then a carriage on two bogeys whose leading one's wheels are 3 apart, so the gap
        // to the carriage ahead is measured from half of that.
        let cases = [
            (
                layout_spaced(&[0, 3, 8, 13], &[2.0, 3.0, 1.0, 2.5], |i| match i {
                    0 => structure(6, &[0, 3], true),
                    2 => structure(3, &[8], false),
                    _ => structure(2, &[13], false),
                }),
                vec![Bogey::SMALL, addon(3.0), addon(1.0), addon(2.5)],
            ),
            (
                layout_spaced(&[0, 5, 10], &[2.0, 3.0, 1.0], |i| match i {
                    0 => structure(3, &[0], true),
                    _ => structure(6, &[5, 10], false),
                }),
                vec![Bogey::SMALL, addon(3.0), addon(1.0)],
            ),
        ];
        for (l, bogeys) in cases {
            let mut r = straight(100);
            r.ensure(std::iter::once((0, &Curves::default())));
            let l = l.unwrap();
            let train =
                Train::assembled(&r.net, 0, [30.5, 64.0, 0.5], [-1.0, 0.0, 0.0], &l, &bogeys);
            let a = push(&mut r, train.unwrap());
            let id = r.trains[a].id;
            let before = xs(&r, a);
            let shape: Vec<f64> = before.iter().map(|x| before[0] - x).collect();
            assert!(put(&mut r, id, [60, 64, 0], EAST));
            let after = xs(&r, a);
            let rear = after.len() - 1;
            assert!((after[rear] - 60.5).abs() < 1.0e-6, "{after:?}");
            for (x, back) in after.iter().zip(&shape) {
                assert!((after[0] - x - back).abs() < 1.0e-6, "{after:?} {shape:?}");
            }
        }
    }

    #[test]
    fn a_train_does_not_relocate_into_another_or_over_a_portal() {
        let mut r = straight(100);
        r.ensure(std::iter::once((0, &Curves::default())));
        let a = assemble(&mut r, &[[8, 64, 0], [4, 64, 0]], EAST);
        assemble(&mut r, &[[50, 64, 0]], EAST);
        let id = r.trains[a].id;
        let kept = r.trains[a].train.clone();
        assert!(!put(&mut r, id, [46, 64, 0], EAST));
        assert!(!shown_at(&r, id, [46, 64, 0], EAST).unwrap().1);
        assert_eq!(r.trains[a].train, kept);
        assert!(put(&mut r, id, [40, 64, 0], EAST));
        // Over its own place.
        assert!(put(&mut r, id, [41, 64, 0], EAST));
        let mut r = portal_railway();
        let a = assemble(&mut r, &[[8, 64, 0], [4, 64, 0]], EAST);
        let id = r.trains[a].id;
        assert!(!put(&mut r, id, [37, 64, 0], EAST));
        assert!(put(&mut r, id, [30, 64, 0], EAST));
    }

    #[test]
    fn a_stalled_train_relocates_and_its_actors_are_to_let_go() {
        let mut r = straight(100);
        r.ensure(std::iter::once((0, &Curves::default())));
        let a = assemble(&mut r, &[[8, 64, 0]], EAST);
        let id = r.trains[a].id;
        r.trains[a].train.stalled = true;
        r.trains[a].train.speed_before_stall = Some(0.7);
        assert!(put(&mut r, id, [40, 64, 0], EAST));
        let t = &r.trains[a].train;
        assert_eq!((t.stalled, t.speed_before_stall), (false, None));
        assert_eq!(r.unstalled, [id]);
    }

    #[test]
    fn a_crashed_train_relocates_whatever_speed_it_has_left() {
        let mut r = straight(100);
        r.ensure(std::iter::once((0, &Curves::default())));
        let a = assemble(&mut r, &[[8, 64, 0]], EAST);
        let id = r.trains[a].id;
        r.trains[a].train.speed = 1.0;
        assert!(!put(&mut r, id, [40, 64, 0], EAST), "it moves");
        r.trains[a].train.crash();
        assert_eq!(r.trains[a].train.speed, -0.5);
        assert!(put(&mut r, id, [40, 64, 0], EAST));
        let t = &r.trains[a].train;
        assert!(!t.off_track() && !t.crashed);
        assert_eq!(t.speed, 0.0);
    }

    /// A curve's point (`getBezierGraphLocationAt`): the rear wheel half a block on for each segment,
    /// the train the way the curve is looked along, and the lines along the curve.
    #[test]
    fn a_train_relocates_onto_a_curve_the_way_it_is_looked_along() {
        let mut r = l_shape();
        let curves = l_curves();
        r.ensure(std::iter::once((0, &curves)));
        let a = assemble(&mut r, &[[-20, 64, 0], [-24, 64, 0]], EAST);
        let id = r.trains[a].id;
        let on_curve = |segment, front| Target {
            track: [2, 64, 0],
            front,
            bezier: Some(Bezier {
                key: [10, 64, 8],
                segment,
            }),
        };
        let curve = curves.primaries()[0].curve();
        let off_curve = |p: Vec3| {
            (0..=1000)
                .map(|i| {
                    let c = curve.position(f64::from(i) / 1000.0);
                    (c[0] - p[0]).hypot(c[2] - p[2])
                })
                .fold(f64::MAX, f64::min)
        };
        for front in [false, true] {
            let t = on_curve(if front { 20 } else { 3 }, front);
            let at = r.net.relocation_start(&r.tracks, 0, &t, EAST).unwrap();
            let along = if front { 10.5 } else { 2.0 };
            let way = if front {
                r.net.graph.length(at.edge) - at.position
            } else {
                at.position
            };
            assert!((way - along).abs() < 1.0e-9, "{way}");
            let (shown, fits) = r.relocation(id, at).unwrap();
            assert!(fits && shown.len() == 4);
            assert!(r.relocate(id, at));
            let g = &r.net.graph;
            let points: Vec<Vec3> = r.trains[a].train.points.iter().map(|p| p.at(g)).collect();
            let on = points.iter().filter(|p| off_curve(**p) < 0.02).count();
            assert!(on >= 2, "{points:?}");
            // Its front is further on toward the south, or toward the west.
            assert_eq!(points[0][2] < points[3][2], front, "{points:?}");
            for (p, s) in points.iter().zip(shown.iter().rev()) {
                let d = (0..3).map(|i| (p[i] - s[i]).powi(2)).sum::<f64>().sqrt();
                assert!((d - 1.0).abs() < 1.0e-6, "{p:?} {s:?}");
            }
        }
        let was = r.trains[a].train.points[0];
        r.trains[a].train.speed = 0.4;
        let mut events = Vec::new();
        for _ in 0..40 {
            r.tick(&mut events);
        }
        let t = &r.trains[a].train;
        assert!(!t.derailed && t.speed > 0.0 && t.points[0].edge != was.edge);
        // No such segment, and no such curve.
        for t in [
            on_curve(-2, false),
            on_curve(4000, false),
            on_curve(i32::MAX, true),
        ] {
            assert!(r.net.relocation_start(&r.tracks, 0, &t, EAST).is_none());
        }
        let mut none = on_curve(3, false);
        none.track = [10, 64, 8];
        assert!(r.net.relocation_start(&r.tracks, 0, &none, EAST).is_none());
    }

    /// `getNearestTrackAxis`: on a crossing the train goes onto the line looked along.
    #[test]
    fn a_train_relocates_onto_the_line_of_a_crossing_that_is_looked_along() {
        let mut r = Railway::default();
        let mut tracks = HashMap::new();
        line(&mut tracks, [-30, 64, 0], [1, 0, 0], 61, TrackShape::Xo);
        line(&mut tracks, [0, 64, -30], [0, 0, 1], 61, TrackShape::Zo);
        tracks.insert([0, 64, 0], TrackShape::CrO);
        for (p, s) in tracks {
            r.set_track(at(p), s);
        }
        r.ensure(std::iter::once((0, &Curves::default())));
        let a = assemble(&mut r, &[[-20, 64, 0], [-24, 64, 0]], EAST);
        let id = r.trains[a].id;
        for look in [
            [0.3, -0.8, 0.5],
            [0.3, -0.8, -0.5],
            [-0.5, -0.8, 0.3],
            [0.5, -0.8, 0.3],
        ] {
            assert!(put(&mut r, id, [0, 64, 0], look), "{look:?}");
            let g = &r.net.graph;
            let front = r.trains[a].train.points[0].at(g);
            let (main, other) = if look[2].abs() > look[0].abs() {
                (2, 0)
            } else {
                (0, 2)
            };
            assert!(
                (front[main] - 0.5) * look[main].signum() > 5.0,
                "{look:?} {front:?}"
            );
            assert!((front[other] - 0.5).abs() < 1.0e-6, "{look:?} {front:?}");
        }
    }
}
