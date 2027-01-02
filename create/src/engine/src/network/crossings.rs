//! Track crossing track with no node between them (`TrackEdge.getIntersection`): a curve over a
//! straight track or another curve at one height, as where a double track branches. The signal
//! sections that cross there are held together (`SignalEdgeGroup.walkIntersecting`).

use super::{Network, normalize, sub};
use crate::bezier::{Vec3, intersect};

/// A flat piece of track: its even edge, the points along it, half a block apart on a curve, and
/// the room it takes along x and z.
struct Piece {
    edge: usize,
    curve: bool,
    points: Vec<Vec3>,
    min: [f64; 2],
    max: [f64; 2],
}

/// `VecHelper.intersectRanged(p1, q1, p2, q2, Axis.Y)`: how far along `p` and along `q` they
/// cross.
fn intersect_ranged(p: &[Vec3], q: &[Vec3]) -> Option<(f64, f64)> {
    let (along_p, along_q) = (sub(p[1], p[0]), sub(q[1], q[0]));
    let (t, u) = intersect(p[0], q[0], normalize(along_p), normalize(along_q))?;
    let within = |at: f64, way| at >= 0.0 && at * at <= super::dot(way, way);
    (within(t, along_p) && within(u, along_q)).then_some((t, u))
}

impl Network {
    fn flat_piece(&self, edge: usize) -> Option<Piece> {
        let g = &self.graph;
        let e = &g.edges[edge];
        let (from, to) = (g.nodes[e.from], g.nodes[e.to]);
        if e.interdimensional || from[1] != to[1] {
            return None;
        }
        let points = match &e.turn {
            None => vec![from, to],
            Some(c) => std::iter::once(from)
                .chain((1..=c.segments).map(|i| c.position((i as f64 * 0.5 / c.length).min(1.0))))
                .collect(),
        };
        let bound = |pick: fn(f64, f64) -> f64, start: f64| {
            [0, 2].map(|axis| points.iter().map(|p| p[axis]).fold(start, pick))
        };
        Some(Piece {
            edge,
            curve: e.turn.is_some(),
            min: bound(f64::min, f64::MAX),
            max: bound(f64::max, f64::MIN),
            points,
        })
    }

    /// Where two pieces of track cross (`TrackGraph.connectNodes`): an even edge and how far along
    /// it, of either.
    fn track_crossings(&self) -> Vec<[(usize, f64); 2]> {
        let g = &self.graph;
        let start = |p: &Piece| (g.dims[g.edges[p.edge].from], p.min[0]);
        let mut pieces: Vec<Piece> = (0..g.edges.len())
            .step_by(2)
            .filter_map(|e| self.flat_piece(e))
            .collect();
        let before = |a: (usize, f64), b: (usize, f64)| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1));
        pieces.sort_by(|a, b| before(start(a), start(b)).then(a.edge.cmp(&b.edge)));
        let widths = pieces.iter().map(|p| p.max[0] - p.min[0]);
        let widest = widths.fold(0.0, f64::max);
        let mut found = Vec::new();
        for (i, a) in pieces.iter().enumerate().filter(|(_, a)| a.curve) {
            let (dim, x) = start(a);
            let first = pieces.partition_point(|b| before(start(b), (dim, x - widest)).is_lt());
            let beside = pieces.iter().enumerate().skip(first);
            let beside = beside.take_while(|(_, b)| before(start(b), (dim, a.max[0])).is_le());
            for (j, b) in beside {
                let (ea, eb) = (&g.edges[a.edge], &g.edges[b.edge]);
                if (b.curve && j <= i)
                    || b.max[0] < a.min[0]
                    || b.min[1] > a.max[1]
                    || b.max[1] < a.min[1]
                    || a.points[0][1] != b.points[0][1]
                    || [ea.from, ea.to]
                        .iter()
                        .any(|n| [eb.from, eb.to].contains(n))
                {
                    continue;
                }
                for (i, p) in a.points.windows(2).enumerate() {
                    for (j, q) in b.points.windows(2).enumerate() {
                        if let Some((t, u)) = intersect_ranged(p, q) {
                            found
                                .push([(a.edge, i as f64 * 0.5 + t), (b.edge, j as f64 * 0.5 + u)]);
                        }
                    }
                }
            }
        }
        found
    }

    /// Ties the sections that cross into rings: each names the next one of its ring, one that
    /// crosses none itself (`resolveIntersectingEdgeGroups`).
    pub(super) fn cross_sections(&mut self) {
        let mut ring: Vec<usize> = (0..self.section_slots()).collect();
        if !self.signals.is_empty() {
            for [(a, at), (b, bt)] in self.track_crossings() {
                let (one, other) = (self.section(a, at), self.section(b, bt));
                if !ring_of(&ring, one).any(|s| s == other) {
                    ring.swap(one, other);
                }
            }
        }
        self.crossing = ring.into();
    }

    /// Section `section` and those that cross it.
    pub(crate) fn crossing(&self, section: usize) -> impl Iterator<Item = usize> + '_ {
        ring_of(&self.crossing, section)
    }
}

/// The sections of `section`'s ring, itself first.
pub(crate) fn ring_of(ring: &[usize], section: usize) -> impl Iterator<Item = usize> + '_ {
    std::iter::successors(Some(section), move |&s| {
        ring.get(s).copied().filter(|&next| next != section)
    })
}

#[cfg(test)]
mod tests {
    use crate::network::SignalType;
    use crate::track::TrackShape;
    use crate::track_curves::{Curves, Saved};
    use crate::trains::Railway;
    use crate::trains::test_support::{assemble, at, l_curves, l_shape};

    /// The L, whose turn runs over a line along x at z = 4 and height `y`; a signal before the
    /// turn and one on the line, each for the trains running east.
    fn junction(y: i32) -> Railway {
        let mut r = l_shape();
        for x in -40..40 {
            r.set_track(at([x, y, 4]), TrackShape::Xo);
        }
        r.add_signal(at([-5, 64, 1]), SignalType::Entry, false);
        r.add_signal(at([-5, y, 5]), SignalType::Entry, false);
        r.add_station(at([11, 64, 40]));
        r.ensure(std::iter::once((0, &l_curves())));
        r
    }

    #[test]
    fn a_train_on_a_line_holds_the_turn_that_crosses_it() {
        let mut r = junction(64);
        let train = assemble(&mut r, &[[-20, 64, 0]], [1.0, 0.0, 0.0]);
        let crossing = assemble(&mut r, &[[20, 64, 4]], [1.0, 0.0, 0.0]);
        let station = r.station_index(at([11, 64, 40])).unwrap();
        r.navigate(train, &[station]);
        let mut events = Vec::new();
        for _ in 0..1000 {
            r.tick(&mut events);
        }
        let x = r.trains[train].train.points[0].at(&r.net.graph)[0];
        assert!(x < -4.0, "waits at its signal: {x}");
        r.trains.remove(crossing);
        for _ in 0..1000 {
            r.tick(&mut events);
        }
        assert_eq!(
            r.trains[train].train.at_station,
            Some(at([11, 64, 40])),
            "the line is free"
        );
        // And the other way round: the turn and what follows it hold the line's signal.
        let (b, side) = r.net.signal_side(at([-5, 64, 5])).unwrap();
        r.occupancy.fill(&r.net, &r.trains);
        let beyond = r.net.beyond(b, side);
        assert!(r.occupancy.occupied_unless_boundary(beyond, b));
        assert!(!r.occupancy.occupied_unless(beyond, r.trains[train].id));
    }

    #[test]
    fn a_line_over_the_turn_holds_nothing() {
        let mut r = junction(70);
        assert!(r.net.track_crossings().is_empty());
        let train = assemble(&mut r, &[[-20, 64, 0]], [1.0, 0.0, 0.0]);
        assemble(&mut r, &[[20, 70, 4]], [1.0, 0.0, 0.0]);
        let station = r.station_index(at([11, 64, 40])).unwrap();
        r.navigate(train, &[station]);
        let mut events = Vec::new();
        for _ in 0..1000 {
            r.tick(&mut events);
        }
        assert!(r.trains[train].train.at_station.is_some());
    }

    #[test]
    fn two_turns_cross_where_they_meet_and_not_where_they_join() {
        let mut r = l_shape();
        r.set_track(at([2, 64, 8]), TrackShape::Xo);
        r.set_track(at([10, 64, 0]), TrackShape::Zo);
        r.add_signal(at([-5, 64, 1]), SignalType::Entry, false);
        let mut curves = l_curves();
        let turn = |from, to, starts, out| Saved {
            from,
            to,
            starts,
            axes: [[1.0, 0.0, 0.0], out],
            normals: [[0.0, 1.0, 0.0]; 2],
            girder: false,
            material: crate::track::STOCK_MATERIAL.to_owned(),
        };
        curves.add(turn(
            [2, 64, 8],
            [10, 64, 0],
            [[3.0, 64.0, 8.5], [10.5, 64.0, 1.0]],
            [0.0, 0.0, 1.0],
        ));
        r.ensure(std::iter::once((0, &curves)));
        let found = r.net.track_crossings();
        assert_eq!(found.len(), 1, "{found:?}");
        for (edge, along) in found[0] {
            let length = r.net.graph.length(edge);
            let [x, _, z] = r.net.graph.position(edge, along / length);
            assert!((z - 4.5).abs() < 0.1, "{x} {z}");
        }
        let rings: Vec<usize> = (0..r.net.section_slots())
            .filter(|&s| r.net.crossing(s).count() == 2)
            .collect();
        assert_eq!(rings.len(), 2);
        // A second turn out of the L's own track shares its node: no crossing.
        let mut curves: Curves = l_curves();
        r.set_track(at([12, 64, 6]), TrackShape::Zo);
        curves.add(turn(
            [2, 64, 0],
            [12, 64, 6],
            [[3.0, 64.0, 0.5], [12.5, 64.0, 6.0]],
            [0.0, 0.0, -1.0],
        ));
        r.ensure(std::iter::once((0, &curves)));
        assert!(r.net.track_crossings().is_empty());
    }

    #[test]
    fn sections_that_cross_show_one_colour() {
        let mut r = junction(64);
        r.remove(at([-5, 64, 5]));
        r.ensure(std::iter::once((0, &l_curves())));
        let colour_at = |x: f64, z: f64| {
            let view = r.net.section_view(0, [0.0, 64.0, 4.0]);
            let on =
                |p: &&crate::section_view::Stretch| p.points.iter().any(|p| p[0] == x && p[2] == z);
            view.iter().find(on).map(|s| s.color)
        };
        assert!(colour_at(3.0, 0.5).is_some());
        assert_eq!(colour_at(3.0, 0.5), colour_at(16.0, 4.5));
    }
}
