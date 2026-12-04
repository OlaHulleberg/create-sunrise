//! Putting a derailed train back on the track (`TrainRelocator`).

use super::carriage::WHEEL_SPACING;
use super::train::Train;
use crate::bezier::Vec3;
use crate::graph::Point;
use crate::network::{Network, Place};

impl Train {
    /// The wheel points `relocate` puts the train at, front first: all of them and true, or those
    /// up to the first that leaves the track (`blocked`) and false. None when `block` is no
    /// track or no way along it is found.
    fn relocated(&self, net: &Network, block: Place, look: Vec3) -> Option<(Vec<Point>, bool)> {
        let g = &net.graph;
        let loc = net.blocks.get(&block)?;
        let centre = Point {
            edge: loc.edge,
            position: loc.position,
            blocked: false,
        };
        let front = net.locate(block.dim, centre.at(g), look)?;
        // The bogeys' places behind the front one: each carriage's first bogey its spacing
        // (`carriageSpacing`) behind the one before, its second its bogey spacing on; each
        // bogey with its two wheels.
        let mut places = Vec::with_capacity(self.bogeys.len());
        let mut at = 0;
        for (c, shape) in self.carriages.iter().enumerate() {
            if c > 0 {
                at += self.spacing.get(c - 1).copied().unwrap_or(0);
            }
            places.push(at);
            if shape.two {
                places.push(at + shape.bogey_spacing);
            }
        }
        let mut points = Vec::with_capacity(self.points.len());
        for place in places.iter().take(self.bogeys.len()) {
            for d in [-WHEEL_SPACING / 2.0, WHEEL_SPACING / 2.0] {
                let mut p = front;
                p.travel_signed(g, -(f64::from(*place) + d), |_, _| 0, Point::ignore_portals);
                points.push(p);
                if p.blocked {
                    return Some((points, false));
                }
            }
        }
        let whole = points.len() == self.points.len();
        Some((points, whole))
    }

    /// `TrainRelocator.relocateClient(.., simulate)`'s `toVisualise`: where each wheel of the
    /// train would go with its front bogey on track `block` (`relocate`), front first (as
    /// `TravellingPoint.getPosition`, a block over the track), and whether it fits there. None where it can't go at all (no track).
    pub fn relocation(&self, net: &Network, block: Place, look: Vec3) -> Option<(Vec<Vec3>, bool)> {
        let (points, ok) = self.relocated(net, block, look)?;
        let g = &net.graph;
        Some((points.iter().map(|p| p.lifted(g)).collect(), ok))
    }

    /// `TrainRelocator.relocate`: the train put back on the track with its front bogey on the
    /// track block `block`, facing along the track the way nearest `look`, each wheel point as
    /// far behind as it was assembled; standing still, bound nowhere. False (and the train
    /// unchanged) when the block is no track or a wheel would leave the track.
    pub fn relocate(&mut self, net: &Network, block: Place, look: Vec3) -> bool {
        let Some((points, true)) = self.relocated(net, block, look) else {
            return false;
        };
        self.points = points;
        self.speed = 0.0;
        self.nav = None;
        self.at_station = None;
        self.manual = None;
        self.bound = true;
        // Back on the track (`train.derailed = false`, `train.graph = graph`).
        self.derailed = false;
        self.crashed = false;
        self.remember(net);
        self.presence.clear();
        self.manage(&net.graph);
        true
    }
}

#[cfg(test)]
mod tests {
    use crate::track::TrackShape;
    use crate::track_curves::Curves;
    use crate::trains::railway::Railway;
    use crate::trains::test_support::{assemble, at, line, straight};
    use std::collections::HashMap;

    #[test]
    fn a_train_relocates_onto_a_track_facing_the_look() {
        let mut r = straight(100);
        r.ensure(std::iter::once((0, &Curves::default())));
        let a = assemble(&mut r, &[[8, 64, 0], [12, 64, 0]], [1.0, 0.0, 0.0]);
        let before = r.trains[a].train.points.len();
        let g = r.net.graph.clone();
        let t = &mut r.trains[a].train;
        // Looking toward -x: the front at block 40, the second bogey four blocks east of it.
        assert!(t.relocate(&r.net, at([40, 64, 0]), [-1.0, 0.0, 0.0]));
        assert_eq!(t.points.len(), before);
        let xs: Vec<f64> = t.points.iter().map(|p| p.at(&g)[0]).collect();
        assert!(
            (xs[0] - 39.5).abs() < 1.0e-6 && (xs[1] - 41.5).abs() < 1.0e-6,
            "{xs:?}"
        );
        assert!(
            (xs[2] - 43.5).abs() < 1.0e-6 && (xs[3] - 45.5).abs() < 1.0e-6,
            "{xs:?}"
        );
        // Off the end of the track: refused, the train as it was.
        let kept = t.points.clone();
        assert!(!t.relocate(&r.net, at([98, 64, 0]), [-1.0, 0.0, 0.0]));
        assert!(!t.relocate(&r.net, at([8, 70, 0]), [1.0, 0.0, 0.0]));
        assert_eq!(t.points, kept);
        // Along z, looking north (-z) at a slant: the train behind, to the south.
        let mut r = Railway::default();
        let mut tracks = HashMap::new();
        line(&mut tracks, [0, 64, -50], [0, 0, 1], 100, TrackShape::Zo);
        for (p, s) in tracks {
            r.set_track(at(p), s);
        }
        r.ensure(std::iter::once((0, &Curves::default())));
        let a = assemble(&mut r, &[[0, 64, 0], [0, 64, 4]], [0.0, 0.0, -1.0]);
        let g = r.net.graph.clone();
        let t = &mut r.trains[a].train;
        assert!(t.relocate(&r.net, at([0, 64, 5]), [-0.7, 0.0, -0.7]));
        let zs: Vec<f64> = t.points.iter().map(|p| p.at(&g)[2]).collect();
        assert!(zs[0] < zs[1] && zs[1] < zs[2] && zs[2] < zs[3], "{zs:?}");
        assert!((zs[0] - 4.5).abs() < 1.0e-6, "{zs:?}");
    }
}
