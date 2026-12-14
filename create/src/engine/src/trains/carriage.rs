//! A train's carriages and their bogeys (`Carriage`, `CarriageBogey`, `AbstractBogeyBlock`): how the
//! wheel points move together (`Carriage.travel`) and where each carriage and bogey stands.

use super::dimensional::Dimensional;
use super::geometry::{distance, distance_between, mid, sub, unit};
use super::navigation::{Control, follow};
use super::train::Train;
use crate::bezier::Vec3;
use crate::graph::Graph;

/// `StandardBogeyBlock.getWheelPointSpacing` (both sizes).
pub const WHEEL_SPACING: f64 = 2.0;

/// `BogeySizes`: a standard bogey's size, by its block.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BogeySize {
    #[default]
    Small,
    Large,
}

impl BogeySize {
    /// `StandardBogeyBlock.getWheelRadius`.
    pub fn wheel_radius(self) -> f64 {
        match self {
            BogeySize::Small => 6.5 / 16.0,
            BogeySize::Large => 12.5 / 16.0,
        }
    }
}

/// A carriage (`Carriage`): its first bogey (by index into the train's bogeys), whether it
/// stands on a second one right behind it, and how far apart the two are (`bogeySpacing`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct CarriageShape {
    pub first: usize,
    pub two: bool,
    pub bogey_spacing: i32,
}

impl Train {
    /// Bogey `i`'s anchor (`getAnchorPosition`: between its wheels).
    pub fn anchor(&self, g: &Graph, i: usize) -> Vec3 {
        mid(self.points[2 * i].at(g), self.points[2 * i + 1].at(g))
    }

    /// Carriage `c`'s last bogey (`trailingBogey`).
    pub fn last_bogey(&self, c: usize) -> usize {
        let s = self.carriages[c];
        s.first + usize::from(s.two)
    }

    /// Carriage `c`'s leading and trailing points (`getLeadingPoint`, `getTrailingPoint`).
    pub(super) fn ends(&self, c: usize) -> (usize, usize) {
        (2 * self.carriages[c].first, 2 * self.last_bogey(c) + 1)
    }

    /// The pose of carriage `c` (`alignEntity`): its leading bogey's anchor (`positionAnchor`),
    /// and its front's direction from its rotation anchors (its two bogeys' anchors, or its one
    /// bogey's wheels).
    pub fn carriage_pose(&self, g: &Graph, c: usize) -> (Vec3, Vec3) {
        let s = self.carriages[c];
        let (a, b) = if s.two {
            (self.anchor(g, s.first), self.anchor(g, s.first + 1))
        } else {
            (
                self.points[2 * s.first].at(g),
                self.points[2 * s.first + 1].at(g),
            )
        };
        (self.anchor(g, s.first), unit(sub(a, b)))
    }

    /// Carriage `c`'s leading and trailing wheel points where they are
    /// (`getLeadingPoint`, `getTrailingPoint`).
    pub fn carriage_ends(&self, g: &Graph, c: usize) -> (Vec3, Vec3) {
        let s = self.carriages[c];
        let last = s.first + usize::from(s.two);
        (
            self.points[2 * s.first].at(g),
            self.points[2 * last + 1].at(g),
        )
    }

    /// Bogey `b`'s anchor and the way its wheels line up (front first).
    pub fn bogey_pose(&self, g: &Graph, b: usize) -> (Vec3, Vec3) {
        let (a, c) = (self.points[2 * b].at(g), self.points[2 * b + 1].at(g));
        (mid(a, c), unit(sub(a, c)))
    }

    /// The level bogey `b` is in (`CarriageBogey.getDimension`): none while its wheels are in
    /// two levels or one is on a portal link.
    pub fn bogey_dim(&self, g: &Graph, b: usize) -> Option<usize> {
        let (lead, trail) = (self.points[2 * b], self.points[2 * b + 1]);
        if g.edges[lead.edge].interdimensional || g.edges[trail.edge].interdimensional {
            return None;
        }
        let dim = lead.dim(g);
        (dim == trail.dim(g)).then_some(dim)
    }

    /// `CarriageBogey.getStress`: the wheel spacing less how far apart the wheels are, none while
    /// the bogey is in no one level.
    fn bogey_stress(&self, g: &Graph, b: usize) -> f64 {
        if self.bogey_dim(g, b).is_none() {
            return 0.0;
        }
        WHEEL_SPACING - distance_between(self.points[2 * b].at(g), self.points[2 * b + 1].at(g))
    }

    /// What `Train.tick` takes the carriage's `maxStress` from once it has moved: its bogey
    /// spacing less its anchors' distance when it is on two bogeys, and its bogeys' own stress.
    pub(super) fn carriage_stress(&self, g: &Graph, c: usize) -> f64 {
        let shape = self.carriages[c];
        let mut stress = self.bogey_stress(g, shape.first);
        if shape.two {
            stress = stress
                .max(f64::from(shape.bogey_spacing) - self.anchor_diff(g, c))
                .max(self.bogey_stress(g, shape.first + 1));
        }
        stress
    }

    /// The level both ends of carriage `c` are in (`collideWithOtherTrains`), if they are.
    pub(super) fn ends_dim(&self, g: &Graph, c: usize) -> Option<usize> {
        let (lead, trail) = self.ends(c);
        let dim = self.points[lead].dim(g);
        (dim == self.points[trail].dim(g)).then_some(dim)
    }

    /// `Carriage.getAnchorDiff`: how far apart carriage `c`'s bogey anchors are, its bogey spacing
    /// while its ends are in two levels.
    pub(super) fn anchor_diff(&self, g: &Graph, c: usize) -> f64 {
        let s = self.carriages[c];
        let (mut total, mut entries) = (0.0, 0);
        if self.ends_dim(g, c).is_some() {
            for d in self.presence.get(c).into_iter().flatten() {
                if let (Some(a), Some(b)) = (d.leading_anchor(s.two), d.trailing_anchor(s.two)) {
                    total += distance(a, b);
                    entries += 1;
                }
            }
        }
        if entries == 0 {
            f64::from(s.bogey_spacing)
        } else {
            total / f64::from(entries)
        }
    }

    /// Carriage `c`'s travel (`Carriage.travel`): each wheel of each bogey (from the back when
    /// running backwards) moves what the one before it moved, corrected by its bogey's stress
    /// (`getStress`: wheel spacing less how far apart its wheels are) and the carriage's (bogey
    /// spacing less how far apart its anchors are), so the wheels and bogeys keep their
    /// distance; the front wheel the way of the carriage ahead (or the train's control), the
    /// back wheel the way of the carriage behind. The distance its last wheel moved.
    pub(super) fn carriage_travel(
        &mut self,
        g: &Graph,
        c: usize,
        distance: f64,
        ahead: Option<usize>,
        behind: Option<usize>,
        control: &mut Control,
    ) -> (f64, bool) {
        let shape = self.carriages[c];
        let mut blocked = false;
        let two = shape.two;
        let stress = if two {
            f64::from(shape.bogey_spacing) - self.anchor_diff(g, c)
        } else {
            0.0
        };
        let mut moved = distance;
        let from_back = distance < 0.0;
        let presence: &[Dimensional] = self.presence.get(c).map_or(&[][..], |v| v.as_slice());
        for first_bogey in [true, false] {
            if !first_bogey && !two {
                continue;
            }
            let actually_first = !two || (first_bogey ^ from_back);
            let b = if actually_first {
                shape.first
            } else {
                shape.first + 1
            };
            let bogey_correction = stress * if actually_first { 0.5 } else { -0.5 };
            let bogey_stress = self.bogey_stress(g, b);
            for first_wheel in [true, false] {
                let actually_first_wheel = first_wheel ^ from_back;
                let p = if actually_first_wheel {
                    2 * b
                } else {
                    2 * b + 1
                };
                let prev = if !actually_first_wheel {
                    Some(2 * b)
                } else if !actually_first && two {
                    Some(2 * shape.first + 1)
                } else {
                    None
                };
                let next = if actually_first_wheel {
                    Some(2 * b + 1)
                } else if actually_first && two {
                    Some(2 * (shape.first + 1))
                } else {
                    None
                };
                let correction = bogey_stress * if actually_first_wheel { 0.5 } else { -0.5 };
                let to_move = moved + correction + bogey_correction;
                let lead = if to_move > 0.0 {
                    prev.or(ahead)
                } else {
                    next.or(behind)
                };
                let target = lead.map(|k| {
                    if to_move > 0.0 {
                        self.points[k].edge
                    } else {
                        Graph::reverse(self.points[k].edge)
                    }
                });
                let point = &mut self.points[p];
                moved = point.travel_signed(
                    g,
                    to_move,
                    |from, cands| match target {
                        Some(t) => follow(g, t, cands),
                        None => control.select(g, from, cands, to_move < 0.0),
                    },
                    // A carriage in two levels may not go on over a second portal, but over the
                    // one it already crosses by (`Carriage.travel`'s portal listener).
                    |nodes| {
                        if presence
                            .iter()
                            .any(|d| d.pivot.is_some_and(|p| nodes.iter().any(|n| n.at == p.at)))
                        {
                            return false;
                        }
                        presence.len() > 1
                    },
                );
                blocked |= point.blocked;
            }
        }
        self.update_anchors(g, c);
        (moved, blocked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trains::motion::Motion;
    use crate::trains::test_support::{
        assemble, at, l_curves, l_shape, portal_railway, push, three_carriage_layout,
    };
    use crate::trains::train::Run;

    #[test]
    fn carriages_follow_a_curve_without_drifting_apart() {
        let mut r = l_shape();
        r.add_station(at([11, 64, 40]));
        r.ensure(std::iter::once((0, &l_curves())));
        // Three carriages on the x straight, assembled toward -x from x = -10: front east.
        let train = Train::assembled(
            &r.net,
            0,
            [-10.0, 64.0, 0.5],
            [-1.0, 0.0, 0.0],
            &three_carriage_layout(),
            &[BogeySize::Small; 4],
        )
        .unwrap();
        let i = push(&mut r, train);
        let south = r.station_index(at([11, 64, 40])).unwrap();
        assert!(r.navigate(i, &[south]));
        let mut events = Vec::new();
        let (mut worst_coupling, mut worst_bogey, mut worst_wheels) = (0.0f64, 0.0f64, 0.0f64);
        let mut most_on_curve = 0;
        for _ in 0..3000 {
            r.tick(&mut events);
            let t = &r.trains[i].train;
            let g = &r.net.graph;
            let d = |a: usize, b: usize| distance(t.anchor(g, a), t.anchor(g, b));
            // Straight-line distances, as Create measures them.
            worst_bogey = worst_bogey.max((d(0, 1) - 3.0).abs());
            worst_coupling = worst_coupling
                .max((d(1, 2) - 5.0).abs())
                .max((d(2, 3) - 5.0).abs());
            for b in 0..4 {
                let w = distance(t.points[2 * b].at(g), t.points[2 * b + 1].at(g));
                worst_wheels = worst_wheels.max((w - WHEEL_SPACING).abs());
            }
            most_on_curve = most_on_curve.max(
                t.points
                    .iter()
                    .filter(|p| g.edges[p.edge].turn.is_some())
                    .count(),
            );
            if events.iter().any(|e| e.run == Run::Arrived) {
                break;
            }
        }
        let t = &r.trains[i].train;
        assert_eq!(t.at_station, Some(at([11, 64, 40])), "arrived");
        assert!(
            most_on_curve >= 4,
            "it ran through the turn: {most_on_curve}"
        );
        assert!(
            worst_bogey < 0.15,
            "bogeys kept their spacing: {worst_bogey}"
        );
        assert!(
            worst_coupling < 0.25,
            "carriages kept theirs: {worst_coupling}"
        );
        assert!(worst_wheels < 0.05, "wheels kept theirs: {worst_wheels}");
        // All of it on the south straight now, every carriage facing south.
        let g = &r.net.graph;
        for c in 0..3 {
            let (at, front) = t.carriage_pose(g, c);
            assert!((at[0] - 10.5).abs() < 1e-6, "{at:?}");
            assert!(front[2] > 0.999, "{front:?}");
        }
        let d = |a: usize, b: usize| distance(t.anchor(g, a), t.anchor(g, b));
        assert!((d(0, 1) - 3.0).abs() < 0.05 && (d(2, 3) - 5.0).abs() < 0.05);
        // Each carriage and bogey is its own part for clients.
        let m = r.trains[i].motion(&r.net, 0, true, 0);
        assert_eq!((m.cars.len(), m.bogeys.len()), (3, 4));
        assert_eq!(Motion::decode(&m.encode()), Ok(m));
    }

    #[test]
    fn a_bogey_over_a_portal_is_in_no_level_and_is_not_stressed() {
        let mut r = portal_railway();
        let i = assemble(&mut r, &[[30, 64, 0]], [1.0, 0.0, 0.0]);
        let mut t = r.trains[i].train.clone();
        let g = &r.net.graph;
        // The front wheel 1 block into level 1, the back wheel 1 block short of the portal.
        t.travel(g, 10.5, &mut Control::Steer(0), false);
        assert_eq!((t.points[0].dim(g), t.points[1].dim(g)), (1, 0));
        assert_eq!(t.bogey_dim(g, 0), None);
        assert_eq!(t.bogey_stress(g, 0), 0.0);
        let (front, back) = (t.points[0].at(g), t.points[1].at(g));
        assert!((front[0] - 101.0).abs() < 1e-4 && (back[0] - 40.0).abs() < 1e-4);
        // Both wheels keep moving what the train does, with no correction for their distance.
        let (moved, blocked, stress) = t.travel(g, 0.5, &mut Control::Steer(0), false);
        assert_eq!((moved, blocked, stress), (0.5, false, 0.0));
        let (front, back) = (t.points[0].at(g), t.points[1].at(g));
        assert!((front[0] - 101.5).abs() < 1e-4 && (back[0] - 40.5).abs() < 1e-4);
        // Its level is the first wheel's, not the middle of two levels.
        r.trains[i].train = t;
        assert_eq!(r.trains[i].level(&r.net), 1);
    }
}
