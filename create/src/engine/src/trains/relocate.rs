//! Putting a train that stands still back on the track (`TrainRelocator`).

use super::carriage::WHEEL_SPACING;
use super::navigation::Control;
use super::railway::Railway;
use super::train::Train;
use crate::bezier::Vec3;
use crate::graph::Point;
use crate::network::Place;

impl Train {
    /// How far ahead of the one before it each wheel stands, the rear one first
    /// (`Train.forEachTravellingPointBackwards`).
    fn wheel_steps(&self) -> Vec<f64> {
        let mut steps = vec![0.0];
        for (c, shape) in self.carriages.iter().enumerate().rev() {
            steps.push(WHEEL_SPACING);
            if shape.two {
                steps.push(f64::from(shape.bogey_spacing) - WHEEL_SPACING);
                steps.push(WHEEL_SPACING);
            }
            if c > 0 {
                let spacing = self.spacing.get(c - 1).copied().unwrap_or(0);
                steps.push(f64::from(spacing) - WHEEL_SPACING);
            }
        }
        steps
    }
}

impl Railway {
    /// Where `relocate` puts the wheels of the train at index `i`, the rear one first: all of them
    /// and true, or false and those up to the first that can't stand there, as the track ends, a
    /// portal is in the way or another train is. None when `block` is no track.
    fn relocated(&self, i: usize, block: Place, look: Vec3) -> Option<(Vec<Point>, bool)> {
        let (net, g) = (&self.net, &self.net.graph);
        let loc = net.blocks.get(&block)?;
        let centre = Point {
            edge: loc.edge,
            position: loc.position,
            blocked: false,
        };
        let mut probe = net.locate(block.dim, centre.at(g), look)?;
        let mut points: Vec<Point> = Vec::new();
        for step in self.trains[i].train.wheel_steps() {
            probe.travel(
                g,
                step,
                |from, onward| Control::Steer(0).select(g, from, onward, false),
                |_| true,
            );
            let met = points
                .last()
                .is_some_and(|p| self.meets(i, block.dim, p.at(g), probe.at(g)).is_some());
            points.push(probe);
            if probe.blocked || met {
                return Some((points, false));
            }
        }
        Some((points, true))
    }

    /// `TrainRelocator.relocateClient(.., simulate)`'s `toVisualise`: where `relocate` would put
    /// the wheels of train `id`, the rear one first (as `TravellingPoint.getPosition`, a block over
    /// the track), and whether it fits there. None where it can't go at all (no track).
    pub fn relocation(&self, id: u32, block: Place, look: Vec3) -> Option<(Vec<Vec3>, bool)> {
        let i = self.trains.iter().position(|t| t.id == id)?;
        let (points, fits) = self.relocated(i, block, look)?;
        let g = &self.net.graph;
        Some((points.iter().map(|p| p.lifted(g)).collect(), fits))
    }

    /// `TrainRelocator.relocate`: train `id` put on the track with its rear wheel on the track
    /// block `block` and the rest ahead of it, facing along the track the way nearest `look`;
    /// standing still, bound nowhere. False (and the train unchanged) while it moves or where it
    /// doesn't fit.
    pub fn relocate(&mut self, id: u32, block: Place, look: Vec3) -> bool {
        let Some(i) = self.trains.iter().position(|t| t.id == id) else {
            return false;
        };
        if self.trains[i].train.running_speed() != 0.0 {
            return false;
        }
        let Some((mut points, true)) = self.relocated(i, block, look) else {
            return false;
        };
        points.reverse();
        let t = &mut self.trains[i];
        let train = &mut t.train;
        train.points = points;
        train.speed = 0.0;
        train.nav = None;
        train.at_station = None;
        train.manual = None;
        train.reserved.clear();
        // `cancelStall`.
        train.stalled = false;
        train.speed_before_stall = None;
        // Back on the track (`train.derailed = false`, `train.graph = graph`).
        train.bound = true;
        train.derailed = false;
        train.crashed = false;
        train.remember(&self.net);
        train.presence.clear();
        train.manage(&self.net.graph);
        t.runtime.interrupted();
        t.fresh = true;
        self.signals_dirty = true;
        // `collectInitiallyOccupiedSignalBlocks`.
        self.occupy_observers(|t| t.id == id);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::track::TrackShape;
    use crate::track_curves::Curves;
    use crate::trains::carriage::BogeySize;
    use crate::trains::test_support::{
        assemble, at, line, portal_railway, push, straight, three_carriage_layout,
    };
    use std::collections::HashMap;

    const EAST: Vec3 = [1.0, 0.0, 0.0];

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
            &[BogeySize::Small; 4],
        );
        let a = push(&mut r, train.unwrap());
        let id = r.trains[a].id;
        let before = xs(&r, a);
        let shape: Vec<f64> = before.iter().map(|x| before[0] - x).collect();
        assert!(r.relocate(id, at([50, 64, 0]), EAST));
        let after = xs(&r, a);
        assert!((after[7] - 50.5).abs() < 1.0e-6, "{after:?}");
        for (x, back) in after.iter().zip(&shape) {
            assert!((after[0] - x - back).abs() < 1.0e-6, "{after:?} {shape:?}");
        }
        // Looking west the same click faces it west.
        assert!(r.relocate(id, at([50, 64, 0]), [-1.0, 0.0, 0.0]));
        let after = xs(&r, a);
        assert!((after[7] - 50.5).abs() < 1.0e-6 && after[0] < after[7]);
        // Off the end of the track, or no track: refused, the train as it was.
        let kept = r.trains[a].train.clone();
        assert!(!r.relocate(id, at([95, 64, 0]), EAST));
        assert!(!r.relocate(id, at([8, 70, 0]), EAST));
        assert_eq!(r.trains[a].train, kept);
        // What is shown ends at the track's end.
        let (shown, fits) = r.relocation(id, at([95, 64, 0]), EAST).unwrap();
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
        assert!(r.relocate(r.trains[a].id, at([0, 64, 15]), [-0.7, 0.0, -0.7]));
        let g = &r.net.graph;
        let zs: Vec<f64> = (r.trains[a].train.points.iter())
            .map(|p| p.at(g)[2])
            .collect();
        assert_eq!(zs, [9.5, 11.5, 13.5, 15.5]);
    }

    #[test]
    fn a_train_does_not_relocate_into_another_or_over_a_portal() {
        let mut r = straight(100);
        r.ensure(std::iter::once((0, &Curves::default())));
        let a = assemble(&mut r, &[[8, 64, 0], [4, 64, 0]], EAST);
        assemble(&mut r, &[[50, 64, 0]], EAST);
        let id = r.trains[a].id;
        let kept = r.trains[a].train.clone();
        assert!(!r.relocate(id, at([46, 64, 0]), EAST));
        assert!(!r.relocation(id, at([46, 64, 0]), EAST).unwrap().1);
        assert_eq!(r.trains[a].train, kept);
        assert!(r.relocate(id, at([40, 64, 0]), EAST));
        // Over its own place.
        assert!(r.relocate(id, at([41, 64, 0]), EAST));
        let mut r = portal_railway();
        let a = assemble(&mut r, &[[8, 64, 0], [4, 64, 0]], EAST);
        assert!(!r.relocate(r.trains[a].id, at([37, 64, 0]), EAST));
        assert!(r.relocate(r.trains[a].id, at([30, 64, 0]), EAST));
    }

    #[test]
    fn a_crashed_train_relocates_whatever_speed_it_has_left() {
        let mut r = straight(100);
        r.ensure(std::iter::once((0, &Curves::default())));
        let a = assemble(&mut r, &[[8, 64, 0]], EAST);
        let id = r.trains[a].id;
        r.trains[a].train.speed = 1.0;
        assert!(!r.relocate(id, at([40, 64, 0]), EAST), "it moves");
        r.trains[a].train.crash();
        assert_eq!(r.trains[a].train.speed, -0.5);
        assert!(r.relocate(id, at([40, 64, 0]), EAST));
        let t = &r.trains[a].train;
        assert!(!t.off_track() && !t.crashed);
        assert_eq!(t.speed, 0.0);
    }
}
