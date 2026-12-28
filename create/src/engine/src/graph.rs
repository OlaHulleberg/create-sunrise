//! Create's track graph, as a train moves over it (`TrackGraph`, `TrackEdge`, `TravellingPoint`):
//! nodes where track pieces meet, edges between them (straight, or a curve), and a point that
//! travels a distance along them, passing from edge to edge where the track runs on smoothly
//! (`canTravelTo`) and letting a selector choose at a junction.

use crate::bezier::{Curve, Vec3};

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn normalize(a: Vec3) -> Vec3 {
    let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    if l < 1.0e-4 {
        [0.0; 3]
    } else {
        [a[0] / l, a[1] / l, a[2] / l]
    }
}
fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// A node's level and where it is in it (`TrackNodeLocation`), as a portal listener gets it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NodeAt {
    pub dim: usize,
    pub at: Vec3,
}

/// An edge from one node to another: straight between them, or along `turn`.
#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub turn: Option<Curve>,
    /// Its nodes are in different levels (`TrackEdge.interDimensional`): a portal link, no
    /// length, which any edge goes on to and from.
    pub interdimensional: bool,
    /// The type of the track it runs on (`TrackEdge.getTrackMaterial().trackType`).
    pub track: crate::track::TrackType,
}

/// The nodes (their positions) and the edges leaving each (both ways of a piece of track are
/// two edges, as Create keeps them: an edge and its reverse are `e` and `e ^ 1`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Graph {
    pub nodes: Vec<Vec3>,
    /// The level of each node (`TrackNodeLocation.dimension`).
    pub dims: Vec<usize>,
    pub edges: Vec<Edge>,
    /// The edges leaving each node (`getConnectionsFrom`).
    pub out: Vec<Vec<usize>>,
}

impl Graph {
    pub fn node(&mut self, dim: usize, at: Vec3) -> usize {
        self.nodes.push(at);
        self.dims.push(dim);
        self.out.push(Vec::new());
        self.nodes.len() - 1
    }

    /// Node `n` as a location.
    pub fn spot(&self, n: usize) -> NodeAt {
        NodeAt {
            dim: self.dims[n],
            at: self.nodes[n],
        }
    }

    /// The same piece of track the other way.
    #[inline]
    pub fn reverse(e: usize) -> usize {
        e ^ 1
    }

    /// A piece of track between `a` and `b`, both ways; `turn` runs from `a` to `b` (its
    /// reverse is the same curve from the other end).
    pub fn connect(&mut self, a: usize, b: usize, turn: Option<Curve>) {
        let back = turn.as_ref().map(|c| {
            Curve::new(
                [c.starts[1], c.starts[0]],
                [c.axes[1], c.axes[0]],
                [c.normals[1], c.normals[0]],
            )
        });
        let interdimensional = self.dims[a] != self.dims[b];
        self.out[a].push(self.edges.len());
        self.edges.push(Edge {
            from: a,
            to: b,
            turn,
            interdimensional,
            track: None,
        });
        self.out[b].push(self.edges.len());
        self.edges.push(Edge {
            from: b,
            to: a,
            turn: back,
            interdimensional,
            track: None,
        });
    }

    /// `getLength`: none across levels.
    pub fn length(&self, e: usize) -> f64 {
        let edge = &self.edges[e];
        if edge.interdimensional {
            return 0.0;
        }
        match &edge.turn {
            Some(c) => c.length,
            None => {
                let d = sub(self.nodes[edge.to], self.nodes[edge.from]);
                dot(d, d).sqrt()
            }
        }
    }

    /// `getPosition(t)`: along the curve, or between the nodes.
    pub fn position(&self, e: usize, t: f64) -> Vec3 {
        let edge = &self.edges[e];
        match &edge.turn {
            Some(c) => c.position(t.clamp(0.0, 1.0)),
            None => {
                let (a, b) = (self.nodes[edge.from], self.nodes[edge.to]);
                let t = f64::from(t as f32);
                [
                    a[0] + (b[0] - a[0]) * t,
                    a[1] + (b[1] - a[1]) * t,
                    a[2] + (b[2] - a[2]) * t,
                ]
            }
        }
    }

    /// `getNormal(t)`: a curve's up between its ends' normals; a straight edge's up (the port's
    /// straight edges are flat or a plain slope, whose normals are up).
    pub fn normal(&self, e: usize, t: f64) -> Vec3 {
        match &self.edges[e].turn {
            Some(c) => c.normal(t.clamp(0.0, 1.0)),
            None => [0.0, 1.0, 0.0],
        }
    }

    /// `incrementT`: a curve's own stepping for short moves, straight otherwise.
    fn increment_t(&self, e: usize, t: f64, distance: f64) -> f64 {
        let too_far = distance.abs() > 5.0;
        let length = self.length(e);
        let share = distance / if length == 0.0 { 1.0 } else { length };
        match &self.edges[e].turn {
            Some(c) if !too_far => c.increment_t(t, share),
            _ => t + share,
        }
    }

    /// `getDirection(fromFirst)`: the way the edge leaves its first node, or enters its last.
    pub fn direction(&self, e: usize, from_first: bool) -> Vec3 {
        let (a, b) = if from_first { (0.0, 0.25) } else { (0.75, 1.0) };
        normalize(sub(self.position(e, b), self.position(e, a)))
    }

    /// `canTravelTo`: the next edge goes on within about 29° (`dot > 7/8`), or either is a portal
    /// link.
    pub fn can_travel_to(&self, e: usize, next: usize) -> bool {
        if self.edges[e].interdimensional || self.edges[next].interdimensional {
            return true;
        }
        dot(self.direction(e, false), self.direction(next, true)) > 7.0 / 8.0
    }

    /// The edges a train on `e` may go on to at its end (not straight back).
    pub fn onward(&self, e: usize) -> Vec<usize> {
        self.onward_iter(e).collect()
    }

    /// [`Graph::onward`] without collecting.
    pub fn onward_iter(&self, e: usize) -> impl Iterator<Item = usize> + '_ {
        let edge = &self.edges[e];
        self.out[edge.to].iter().copied().filter(move |&n| {
            let next = &self.edges[n];
            next.to != edge.from && self.can_travel_to(e, n)
        })
    }
}

/// A point on the graph: its edge and how far along it (blocks).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub edge: usize,
    pub position: f64,
    /// It came to the end of the track (`blocked`).
    pub blocked: bool,
}

impl Graph {
    /// Whether track joins all of `points` (they are on one `TrackGraph`).
    pub fn joins(&self, points: &[Point]) -> bool {
        let Some((first, rest)) = points.split_first() else {
            return true;
        };
        let start = self.edges[first.edge].from;
        let mut wanted: std::collections::HashSet<usize> = rest
            .iter()
            .filter(|p| p.edge != first.edge)
            .map(|p| self.edges[p.edge].from)
            .collect();
        let mut seen = std::collections::HashSet::from([start]);
        let mut queue = std::collections::VecDeque::from([start]);
        while let Some(node) = queue.pop_front() {
            wanted.remove(&node);
            if wanted.is_empty() {
                return true;
            }
            for &e in &self.out[node] {
                if seen.insert(self.edges[e].to) {
                    queue.push_back(self.edges[e].to);
                }
            }
        }
        false
    }

    /// Which piece of joined track (`TrackGraph`) each node is on.
    pub fn networks(&self) -> Vec<u32> {
        let mut of = vec![u32::MAX; self.nodes.len()];
        let mut next = 0;
        for start in 0..of.len() {
            if of[start] != u32::MAX {
                continue;
            }
            of[start] = next;
            let mut queue = vec![start];
            while let Some(node) = queue.pop() {
                for &e in &self.out[node] {
                    let to = self.edges[e].to;
                    if of[to] == u32::MAX {
                        of[to] = next;
                        queue.push(to);
                    }
                }
            }
            next += 1;
        }
        of
    }
}

impl Point {
    /// `ignorePortals`.
    pub fn ignore_portals(_: [NodeAt; 2]) -> bool {
        false
    }

    /// The level of the node it leaves (`node1.getLocation().dimension`).
    pub fn dim(&self, g: &Graph) -> usize {
        g.dims[g.edges[self.edge].from]
    }

    /// `TravellingPoint.travel`, forward: moves `distance` along, on to the next edge at an end
    /// (`select` chooses among several, given the edge it leaves and the candidates), stopping
    /// at a dead end. Where it goes on along an edge with no length (a portal link), `portal`
    /// is asked with the nodes it passes between, and a true stops it before (`IPortalListener`).
    /// The distance it really travelled.
    pub fn travel(
        &mut self,
        g: &Graph,
        distance: f64,
        mut select: impl FnMut(usize, &[usize]) -> usize,
        mut portal: impl FnMut([NodeAt; 2]) -> bool,
    ) -> f64 {
        self.blocked = false;
        let length = g.length(self.edge);
        if distance.abs() < 1.0e-5 {
            return 0.0;
        }
        let mut travelled = distance;
        let t = if length == 0.0 {
            0.0
        } else {
            self.position / length
        };
        self.position = g.increment_t(self.edge, t, distance) * length;
        let mut length = length;
        while self.position > length {
            let targets = g.onward(self.edge);
            if targets.is_empty() {
                travelled -= self.position - length;
                self.position = length;
                self.blocked = true;
                break;
            }
            let next = if targets.len() == 1 {
                targets[0]
            } else {
                targets[select(self.edge, &targets).min(targets.len() - 1)]
            };
            if g.length(next) == 0.0
                && portal([g.spot(g.edges[self.edge].to), g.spot(g.edges[next].to)])
            {
                travelled -= self.position - length;
                self.position = length;
                self.blocked = true;
                break;
            }
            self.edge = next;
            self.position -= length;
            length = g.length(next);
        }
        travelled
    }

    /// The same place facing the other way (on the reverse edge).
    pub fn flipped(&self, g: &Graph) -> Point {
        Point {
            edge: Graph::reverse(self.edge),
            position: g.length(self.edge) - self.position,
            blocked: self.blocked,
        }
    }

    /// [`Point::travel`] either way: a negative distance runs backward along the track (the
    /// selector then chooses among the edges behind it, facing the way it moves). The signed
    /// distance it really travelled.
    pub fn travel_signed(
        &mut self,
        g: &Graph,
        distance: f64,
        select: impl FnMut(usize, &[usize]) -> usize,
        mut portal: impl FnMut([NodeAt; 2]) -> bool,
    ) -> f64 {
        if distance >= 0.0 {
            return self.travel(g, distance, select, portal);
        }
        let mut back = self.flipped(g);
        // Backward, the listener gets the node it comes to first.
        let travelled = back.travel(g, -distance, select, |[a, b]| portal([b, a]));
        *self = back.flipped(g);
        -travelled
    }

    /// `TravellingPoint.getPosition`: a block up along the track's normal.
    pub fn lifted(&self, g: &Graph) -> Vec3 {
        let length = g.length(self.edge);
        let t = if length == 0.0 {
            0.0
        } else {
            self.position / length
        };
        let (at, n) = (self.at(g), g.normal(self.edge, t));
        [at[0] + n[0], at[1] + n[1], at[2] + n[2]]
    }

    /// Where it is in the world.
    pub fn at(&self, g: &Graph) -> Vec3 {
        let length = g.length(self.edge);
        g.position(
            self.edge,
            if length == 0.0 {
                0.0
            } else {
                self.position / length
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UP: Vec3 = [0.0, 1.0, 0.0];

    /// A straight run east, a quarter turn to the south and on south; and a branch going on
    /// east from the same node.
    fn junction() -> (Graph, usize) {
        let mut g = Graph::default();
        let a = g.node(0, [0.0, 0.0, 0.0]);
        let b = g.node(0, [10.0, 0.0, 0.0]);
        let c = g.node(0, [18.0, 0.0, 8.0]);
        let d = g.node(0, [18.0, 0.0, 20.0]);
        let e = g.node(0, [30.0, 0.0, 0.0]);
        g.connect(a, b, None);
        let turn = Curve::new(
            [[10.0, 0.0, 0.0], [18.0, 0.0, 8.0]],
            [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0]],
            [UP, UP],
        );
        g.connect(b, c, Some(turn));
        g.connect(c, d, None);
        g.connect(b, e, None);
        (g, 0)
    }

    #[test]
    fn a_point_runs_through_the_turn_or_straight_on_at_the_junction() {
        let (g, first) = junction();
        // From the end of a→b two edges go on: the turn and the straight branch; not back.
        let onward = g.onward(first);
        assert_eq!(onward.len(), 2);
        // Into the turn: after it, heading south on c→d.
        let turn = *onward.iter().find(|&&e| g.edges[e].turn.is_some()).unwrap();
        let mut p = Point {
            edge: first,
            position: 0.0,
            blocked: false,
        };
        let mut moved = 0.0;
        for _ in 0..40 {
            moved += p.travel(
                &g,
                0.8,
                |_, c| c.iter().position(|&e| e == turn).unwrap(),
                Point::ignore_portals,
            );
        }
        assert!((moved - 32.0).abs() < 1e-6, "{moved}");
        let at = p.at(&g);
        assert!((at[0] - 18.0).abs() < 1e-6 && at[2] > 8.0, "{at:?}");
        assert!(g.edges[p.edge].turn.is_none() && g.nodes[g.edges[p.edge].to][2] == 20.0);
        // Straight on instead: along the branch to x = 30, then the dead end blocks it.
        let mut q = Point {
            edge: first,
            position: 0.0,
            blocked: false,
        };
        let straight =
            |_: usize, c: &[usize]| c.iter().position(|&e| g.edges[e].turn.is_none()).unwrap();
        let mut travelled = 0.0;
        for _ in 0..40 {
            travelled += q.travel(&g, 1.0, straight, Point::ignore_portals);
        }
        assert!(q.blocked);
        assert!((travelled - 30.0).abs() < 1e-6, "{travelled}");
        assert_eq!(q.at(&g), [30.0, 0.0, 0.0]);
    }

    #[test]
    fn a_sharp_corner_is_not_track() {
        // Two straight edges meeting at a right angle: no smooth way on.
        let mut g = Graph::default();
        let a = g.node(0, [0.0, 0.0, 0.0]);
        let b = g.node(0, [5.0, 0.0, 0.0]);
        let c = g.node(0, [5.0, 0.0, 5.0]);
        g.connect(a, b, None);
        g.connect(b, c, None);
        assert!(g.onward(0).is_empty());
    }

    /// A run east in level 0 to x = 10, a portal link to level 1 where it starts at x = 100, and
    /// on east to x = 120.
    fn portal() -> Graph {
        let mut g = Graph::default();
        let a = g.node(0, [0.0, 64.0, 0.5]);
        let b = g.node(0, [10.0, 64.0, 0.5]);
        let c = g.node(1, [100.0, 64.0, 0.5]);
        let d = g.node(1, [120.0, 64.0, 0.5]);
        g.connect(a, b, None);
        g.connect(b, c, None);
        g.connect(c, d, None);
        g
    }

    #[test]
    fn a_portal_link_has_no_length_and_any_edge_goes_on_over_it() {
        let g = portal();
        assert!(!g.edges[0].interdimensional && g.edges[2].interdimensional);
        assert_eq!(g.length(2), 0.0);
        assert_eq!(g.length(4), 20.0);
        assert_eq!(g.onward(0), [2]);
        assert_eq!(g.onward(2), [4]);
        assert_eq!(g.onward(5), [3]);
        // The east run is 10 blocks long; the point comes out on the other side with what is left.
        let mut p = Point {
            edge: 0,
            position: 8.0,
            blocked: false,
        };
        assert_eq!(p.travel(&g, 5.0, |_, c| c[0], Point::ignore_portals), 5.0);
        assert_eq!(p.edge, 4);
        assert_eq!(p.dim(&g), 1);
        assert!((p.position - 3.0).abs() < 1e-9);
        let at = p.at(&g);
        assert!(
            (at[0] - 103.0).abs() < 1e-6 && at[1] == 64.0 && at[2] == 0.5,
            "{at:?}"
        );
        // And back: the same way over the link.
        assert_eq!(
            p.travel_signed(&g, -5.0, |_, c| c[0], Point::ignore_portals),
            -5.0
        );
        assert_eq!((p.edge, p.dim(&g)), (0, 0));
        assert!((p.position - 8.0).abs() < 1e-9);
    }

    #[test]
    fn a_listener_that_refuses_a_portal_holds_the_point_before_it() {
        let g = portal();
        let mut seen = Vec::new();
        let mut p = Point {
            edge: 0,
            position: 8.0,
            blocked: false,
        };
        let moved = p.travel(
            &g,
            5.0,
            |_, c| c[0],
            |nodes| {
                seen.push(nodes);
                true
            },
        );
        assert!(p.blocked);
        assert_eq!((p.edge, p.position), (0, 10.0));
        assert_eq!(moved, 2.0);
        assert_eq!(
            seen,
            [[
                NodeAt {
                    dim: 0,
                    at: [10.0, 64.0, 0.5]
                },
                NodeAt {
                    dim: 1,
                    at: [100.0, 64.0, 0.5]
                }
            ]]
        );
        // Backward over it, the listener is told of the node the point comes to first.
        let mut q = Point {
            edge: 4,
            position: 1.0,
            blocked: false,
        };
        let mut back = Vec::new();
        let moved = q.travel_signed(
            &g,
            -3.0,
            |_, c| c[0],
            |nodes| {
                back.push(nodes);
                true
            },
        );
        assert!(q.blocked);
        assert_eq!((q.edge, q.position), (4, 0.0));
        // `travel` steps by t (`position / length`, then `incrementT`, as Create does), so the
        // distance carries float noise: 19/20 + 3/20 is not exactly 22/20.
        assert!((moved + 1.0).abs() < 1.0e-9, "{moved}");
        assert_eq!(back, [[seen[0][0], seen[0][1]]]);
    }
}
