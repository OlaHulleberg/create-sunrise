//! Create's track graph built from the world (`TrackPropagator.onRailAdded`,
//! `ITrackBlock.getConnected`, `TrackBlock.getConnected`, `TrackNodeLocation`,
//! `isValidGraphNodeLocation`): every track block joins the two ends it runs between (a crossing
//! joins its centre to each of its four ends), every curve its two starts; a place where track
//! ends, branches, bends out of line or a curve starts is a node (and a straight run gets one at
//! each chunk line, as Create's); the straight runs between nodes are straight edges, curves are
//! curved ones. Built once when track changes, never per tick. Every place and node names its
//! level (`Place`, `NodeKey`, as `TrackNodeLocation` carries its dimension), so levels built
//! together are disjoint parts of one graph, as Create's `TrackGraph`s are.
//!
//! Stations, signals and track observers become points on the edges of the track they picked
//! with their item (`EdgePointStorage`, `TrackTargetingBehaviour`: a [`Target`], straight track or
//! a curve point), and signals split the graph into sections (`SignalEdgeGroup`,
//! `SignalPropagator`): the track between signals, joined through nodes. Signal blocks at the same
//! place are one boundary (`SignalBoundary`, `canMerge`) with two sides, one for each way a train
//! runs past it; a signal stands for the trains running the way the player looked, and a station
//! takes the trains running that way (`canApproachFrom`). One with no pick of its own (placed by
//! a command, or saved before it kept one) binds to the track beside it: a signal or observer for
//! the trains that have it on their right, a station for trains either way. Another mod's edge
//! points (`create::api::trains::points`) bind as track observers do, after Create's, and only
//! where a track observer picked with the item could stand; each adds its cost to route searches
//! that cross it.

pub(crate) mod crossings;

use crate::bezier::{Curve, Vec3};
use crate::graph::{Graph, Point};
use crate::track::{TrackShape, TrackType};
use crate::track_curves::Curves;
use std::collections::HashMap;
use std::sync::Arc;

/// A node's place in its level: `TrackNodeLocation`'s half-block x and z, and twice its floored y.
pub type Key = [i32; 3];

/// A block of a level: the engine's index of the level (`CreateWorld::dims`) and its position.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Place {
    pub dim: usize,
    pub pos: [i32; 3],
}

/// `TrackNodeLocation`: a node's level and its [`Key`] there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeKey {
    pub dim: usize,
    pub key: Key,
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: Vec3, s: f64) -> Vec3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
pub(crate) fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn length(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}
fn normalize(a: Vec3) -> Vec3 {
    let l = length(a);
    if l < 1.0e-4 {
        [0.0; 3]
    } else {
        scale(a, 1.0 / l)
    }
}
/// Java's `Math.round`.
fn round(a: f64) -> i64 {
    (a + 0.5).floor() as i64
}

/// `new TrackNodeLocation(vec)`.
pub fn key(v: Vec3) -> Key {
    [
        round(v[0] * 2.0) as i32,
        v[1].floor() as i32 * 2,
        round(v[2] * 2.0) as i32,
    ]
}

/// `TrackNodeLocation.getLocation`.
pub fn key_position(k: Key) -> Vec3 {
    [
        f64::from(k[0]) / 2.0,
        f64::from(k[1]) / 2.0,
        f64::from(k[2]) / 2.0,
    ]
}

/// A place on the graph: an edge and how far along it.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Location {
    pub edge: usize,
    pub position: f64,
}

/// What stands on an edge (`TrackEdgePoint`): a station or a signal, by its index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Station(usize),
    Signal(usize),
    /// A track observer (`TrackObserver`), by its index in `Network::observers`.
    Observer(usize),
}

/// What a signal block is (`SignalBlock.TYPE`): an entry signal holds trains while the section
/// beyond is occupied; a cross signal while any section of the chain beyond it up to the next
/// entry signal is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SignalType {
    #[default]
    Entry,
    Cross,
}

/// A curve point a block picked (`BezierTrackPointLocation`): the curve's other end
/// (`curveTarget`) and the segment the player pointed at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Bezier {
    pub key: [i32; 3],
    pub segment: i32,
}

/// What a station, signal or track observer picked with its item (`TrackTargetingBehaviour`):
/// its track block (`targetTrack`, here where it is, not from the block), `targetDirection`
/// (`front`: true for `POSITIVE`) and, on a curve, the curve point (`targetBezier`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub track: [i32; 3],
    pub front: bool,
    pub bezier: Option<Bezier>,
}

/// What a point picked on the graph meets (`TrackTargetingBlockItem.OverlapResult`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlap {
    Valid,
    Occupied,
    Junction,
    NoTrack,
}

impl Overlap {
    /// The `create.track_target.*` key of its message (`feedback`), None when valid.
    pub fn feedback(self) -> Option<&'static str> {
        match self {
            Overlap::Valid => None,
            Overlap::Occupied => Some("occupied"),
            Overlap::Junction => Some("no_junctions"),
            Overlap::NoTrack => Some("invalid"),
        }
    }
}

/// The kind of point a targeting item places (`EdgePointType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointKind {
    Station,
    Signal,
    Observer,
}

impl Target {
    /// `TrackTargetingBlockItem.useOn`'s pick on the track block `track` of `shape` looked at
    /// along `look` (`getNearestTrackAxis`: `front` when the look runs against the nearest
    /// axis, flattened). None on a junction (more than one axis).
    pub fn pick(track: [i32; 3], shape: TrackShape, look: [f64; 3]) -> Option<Target> {
        let [axis] = shape.axes() else {
            return None;
        };
        let flat = normalize([axis[0], 0.0, axis[2]]);
        let front = dot(look, flat) < 0.0;
        Some(Target {
            track,
            front,
            bezier: None,
        })
    }

    /// Its step along the track's axis (`AxisDirection.getStep`).
    pub fn step(self) -> f64 {
        if self.front { 1.0 } else { -1.0 }
    }
}

/// A signal boundary (`SignalBoundary`): where it stands (on the piece's even edge), and for each
/// side, the signal blocks standing for the trains running that way (side 0: along the even
/// edge, side 1: along its reverse) and the side's type (`types`: its first block's), and the
/// signals ending the chain a cross signal looks down (`collectChainedSignals`: boundary and
/// side, leaving the section beyond).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Boundary {
    pub at: Location,
    pub blocks: [Vec<Place>; 2],
    pub types: [SignalType; 2],
    pub chain: [Vec<(usize, usize)>; 2],
}

/// The side of a boundary a train running along `edge` passes it from.
#[inline]
pub fn side_of(edge: usize) -> usize {
    edge & 1
}

/// A piece of track between two places: a track block's run (its block), a crossing's half, or
/// a curve.
struct Segment {
    ends: [NodeKey; 2],
    turn: Option<Curve>,
    block: Option<Place>,
    direction: Vec3,
    /// A portal link: its ends are nodes (`DiscoveredLocation.forceNode`).
    link: bool,
    /// A primary curve: its track block and its other end (`BezierConnection.getKey`).
    curve: Option<(Place, [i32; 3])>,
    /// Another mod's material it is laid from; none for Create's own track.
    material: Option<Arc<str>>,
}

/// What another mod's track is laid from (`TrackMaterial`): the material id of each track block
/// that isn't Create's own, and the materials this game has with their types. Track of a material
/// it doesn't have is Create's own to the graph (`TrackMaterial.deserialize` falls back to
/// andesite), its id kept.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Laid {
    pub blocks: HashMap<Place, Arc<str>>,
    pub materials: HashMap<Arc<str>, TrackType>,
}

impl Laid {
    /// Material `id` when this game has it.
    fn known(&self, id: &str) -> Option<Arc<str>> {
        self.materials.get_key_value(id).map(|(id, _)| id.clone())
    }

    /// The material of the track block at `pos`, none for Create's own.
    fn block(&self, pos: &Place) -> Option<Arc<str>> {
        self.known(self.blocks.get(pos)?)
    }

    /// The track type of a piece's `material`.
    fn track_type(&self, material: Option<&Arc<str>>) -> TrackType {
        self.materials.get(material?)?.clone()
    }
}

/// The track graph of every level and what stands on it (`TrackGraph`).
#[derive(Clone, Debug, Default)]
pub struct Network {
    pub graph: Graph,
    pub nodes: HashMap<NodeKey, usize>,
    pub keys: Vec<NodeKey>,
    /// Straight track blocks: the edge they lie on and how far along it their centre is.
    pub blocks: HashMap<Place, Location>,
    /// Stations bound to the graph: their block and where on it (`edgeLocation`, the edge the
    /// trains it takes run along: `canApproachFrom`).
    pub stations: Vec<(Place, Location)>,
    /// Stations with no pick of their own (placed by a command, or saved before stations kept
    /// one), bound to the track beside them: trains stop at them from either way.
    pub two_way: std::collections::HashSet<usize>,
    /// What each bound station, signal and observer targets: its own pick, or for one with none,
    /// the track beside it and the way the port gives it.
    pub bound: HashMap<Place, Target>,
    /// Each primary curve's edge from its track block's end to its other end, by track block and
    /// other end.
    pub curve_edges: HashMap<(Place, [i32; 3]), usize>,
    /// Signal boundaries (`SignalBoundary`), each where its track block's centre is.
    pub signals: Vec<Boundary>,
    /// Each bound signal block's boundary and side.
    signal_sides: HashMap<Place, (usize, usize)>,
    /// Track observers bound to the graph, Create's own and addons' edge points
    /// (`create::api::trains::points`): their block, where on the piece's even edge, and the
    /// way their target faces.
    pub observers: Vec<ObserverPoint>,
    /// The cost of each addon edge point bound to this graph, by its block: only bound points
    /// have one.
    edge_penalties: HashMap<Place, PointPenalty>,
    /// Per edge, what stands on it, by how far along it.
    pub marks: Vec<Vec<(f64, Mark)>>,
    /// Signal sections: each piece of track's first slot (its stretches between signals are
    /// consecutive slots), and each slot's section.
    slot_base: Vec<usize>,
    section_of: Vec<usize>,
    /// The next section of those that cross each other, for each slot (`intersecting`).
    pub(crate) crossing: Arc<[usize]>,
}

/// A track observer on the graph (`TrackObserver`), Create's own or an addon's edge point: its
/// block (`owner`), where it stands on its piece's even edge (`at`), and whether the edge its
/// target faces along (the trains it looks at run along: `target_location`) is that even edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ObserverPoint {
    pub owner: Place,
    pub at: Location,
    pub even_forward: bool,
}

/// What an addon edge point costs a route search that crosses it: `penalty` (saturating at
/// `i32::MAX`), charged both ways, or with `directional` only along the way its target faces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointPenalty {
    pub penalty: u32,
    pub directional: bool,
}

impl Network {
    /// Sets (`Some`) or clears (`None`) the cost of the addon edge point at `owner` on this
    /// graph, in place: the next route search sees it. Only [`Network::bind_points`] binds a
    /// point; a cost set for a block bound as no observer here is never charged.
    pub fn set_point_penalty(&mut self, owner: Place, penalty: Option<PointPenalty>) {
        match penalty {
            Some(p) => {
                self.edge_penalties.insert(owner, p);
            }
            None => {
                self.edge_penalties.remove(&owner);
            }
        }
    }

    /// Whether the addon edge point at `owner` is bound on this graph (and so has a cost).
    pub fn has_point(&self, owner: Place) -> bool {
        self.edge_penalties.contains_key(&owner)
    }

    /// The cost a route search running along `edge` adds crossing observer `index`: 0 for one of
    /// Create's own or one with no cost, 0 for a directional point crossed against the way its
    /// target faces, else its penalty saturated to `i32::MAX`.
    pub fn observer_penalty(&self, index: usize, edge: usize) -> i32 {
        let Some(o) = self.observers.get(index) else {
            return 0;
        };
        let Some(p) = self.edge_penalties.get(&o.owner) else {
            return 0;
        };
        if p.directional && edge.is_multiple_of(2) != o.even_forward {
            return 0;
        }
        i32::try_from(p.penalty).unwrap_or(i32::MAX)
    }
}

/// The straight track a station or signal looks at (`TrackTargetingBehaviour`, as this port
/// places it): the track block beside it running straight along x or z.
pub fn target_track(tracks: &HashMap<Place, TrackShape>, pos: Place) -> Option<Place> {
    for o in [[0, 0, -1], [0, 0, 1], [-1, 0, 0], [1, 0, 0]] {
        let t = Place {
            dim: pos.dim,
            pos: [pos.pos[0] + o[0], pos.pos[1], pos.pos[2] + o[2]],
        };
        if matches!(tracks.get(&t), Some(TrackShape::Xo | TrackShape::Zo)) {
            return Some(t);
        }
    }
    None
}

/// `TrackPropagator.isValidGraphNodeLocation` for a place and the pieces meeting there.
fn is_node(at: NodeKey, here: &[usize], segments: &[Segment]) -> bool {
    if here.len() != 2 || here.iter().any(|&s| segments[s].link) {
        return true;
    }
    // `viaTurn` forces a node at both ends of a curve.
    if here.iter().any(|&s| segments[s].turn.is_some()) {
        return true;
    }
    // `differentMaterials`.
    if segments[here[0]].material != segments[here[1]].material {
        return true;
    }
    // `notInLineWith`: either way within about 29°.
    let (a, b) = (segments[here[0]].direction, segments[here[1]].direction);
    if dot(a, b).abs() < 7.0 / 8.0 {
        return true;
    }
    let v = key_position(at.key);
    let centred_x = (v[0] - round(v[0]) as f64).abs() >= 1.0e-5;
    let centred_z = (v[2] - round(v[2]) as f64).abs() >= 1.0e-5;
    if centred_x && !centred_z {
        return round(v[2]) % 16 == 0;
    }
    round(v[0]) % 16 == 0
}

/// The middle of a track block's run (`getElevationAtCenter`: half a block up on a slope).
fn centre(p: Place, shape: TrackShape) -> Vec3 {
    let elevation = if shape.axes()[0][1] != 0.0 { 0.5 } else { 0.0 };
    [
        f64::from(p.pos[0]) + 0.5,
        f64::from(p.pos[1]) + elevation,
        f64::from(p.pos[2]) + 0.5,
    ]
}

impl Network {
    /// The graph of `tracks` (block → shape) and the `curves` between them (each level's, by its
    /// index; only those whose both blocks are track), with `stations` and `signals` bound to the
    /// track beside them: those that picked their track and way (`targets`) to that, the others to
    /// the track beside them. A level's pieces join only its own, but for the links `portals` gives
    /// (a portal track, the track it is bound to): levels are disjoint graphs otherwise. What each
    /// piece is `laid` from gives its edges their track type, and parts a run where it changes.
    pub fn build_world<'a>(
        tracks: &HashMap<Place, TrackShape>,
        laid: &Laid,
        curves: impl IntoIterator<Item = (usize, &'a Curves)>,
        portals: &HashMap<Place, Place>,
        stations: &[Place],
        signals: &[(Place, SignalType)],
        targets: &HashMap<Place, Target>,
    ) -> Network {
        let mut segments: Vec<Segment> = Vec::new();
        let mut positions: Vec<Place> = tracks.keys().copied().collect();
        positions.sort_unstable();
        for p in &positions {
            let shape = tracks[p];
            if shape == TrackShape::None {
                continue;
            }
            let axes = shape.axes();
            let centre = centre(*p, shape);
            let node = |v: Vec3| NodeKey {
                dim: p.dim,
                key: key(v),
            };
            if let [axis] = axes {
                let half = scale(*axis, 0.5);
                segments.push(Segment {
                    ends: [node(sub(centre, half)), node(add(centre, half))],
                    turn: None,
                    block: Some(*p),
                    direction: normalize(*axis),
                    link: false,
                    curve: None,
                    material: laid.block(p),
                });
            } else {
                for axis in axes {
                    for side in [-0.5, 0.5] {
                        segments.push(Segment {
                            ends: [node(centre), node(add(centre, scale(*axis, side)))],
                            turn: None,
                            block: None,
                            direction: normalize(*axis),
                            link: false,
                            curve: None,
                            material: laid.block(p),
                        });
                    }
                }
            }
        }
        let mut turns: Vec<(usize, &[i32; 3], &crate::track_curves::Connection)> = curves
            .into_iter()
            .flat_map(|(dim, curves)| {
                curves.at.iter().flat_map(move |(p, list)| {
                    list.iter().filter(|c| c.primary).map(move |c| (dim, p, c))
                })
            })
            .filter(|(dim, p, c)| {
                tracks.contains_key(&Place {
                    dim: *dim,
                    pos: **p,
                }) && tracks.contains_key(&Place {
                    dim: *dim,
                    pos: c.to,
                })
            })
            .collect();
        turns.sort_unstable_by_key(|(dim, p, c)| (*dim, **p, c.to));
        for (dim, p, c) in turns {
            let node = |v: Vec3| NodeKey { dim, key: key(v) };
            segments.push(Segment {
                ends: [node(c.curve.starts[0]), node(c.curve.starts[1])],
                turn: Some(c.curve.clone()),
                block: None,
                direction: [0.0; 3],
                link: false,
                curve: Some((Place { dim, pos: *p }, c.to)),
                material: laid.known(&c.material),
            });
        }
        // `TrackBlock.getConnected`: a portal track's own axis end and its bound track's first axis
        // end, each in its own level; the link is the same one from either track.
        let mut links: Vec<([NodeKey; 2], Place)> = portals
            .iter()
            .filter_map(|(p, bound)| {
                let (shape, bound_shape) = (*tracks.get(p)?, *tracks.get(bound)?);
                let end = |p: Place, shape: TrackShape| NodeKey {
                    dim: p.dim,
                    key: key(add(centre(p, shape), scale(shape.axes()[0], 0.5))),
                };
                let ends = [end(*p, shape), end(*bound, bound_shape)];
                Some(if ends[0] <= ends[1] {
                    (ends, *bound)
                } else {
                    ([ends[1], ends[0]], *p)
                })
            })
            .collect();
        links.sort_unstable();
        links.dedup();
        for (ends, far) in links {
            segments.push(Segment {
                ends,
                turn: None,
                block: None,
                direction: [0.0; 3],
                link: true,
                curve: None,
                // Either track's in Create, whichever it reached last. Both tracks' own edges are
                // on the way through, so a train needs both types all the same.
                material: laid.block(&far),
            });
        }
        let mut at: HashMap<NodeKey, Vec<usize>> = HashMap::new();
        for (i, s) in segments.iter().enumerate() {
            at.entry(s.ends[0]).or_default().push(i);
            if s.ends[1] != s.ends[0] {
                at.entry(s.ends[1]).or_default().push(i);
            }
        }
        let mut places: Vec<NodeKey> = at.keys().copied().collect();
        places.sort_unstable();
        let mut net = Network::default();
        for &p in &places {
            if is_node(p, &at[&p], &segments) {
                net.add_node(p);
            }
        }
        // Walk each piece from its node to the next node: one edge.
        let mut used = vec![false; segments.len()];
        let mut on: Vec<(Place, f64)> = Vec::new();
        let mut n = 0;
        while n < net.keys.len() {
            let start = net.keys[n];
            n += 1;
            for &first in &at[&start] {
                if used[first] {
                    continue;
                }
                on.clear();
                let (mut here, mut s, mut run) = (start, first, 0.0);
                let end = loop {
                    used[s] = true;
                    let seg = &segments[s];
                    let next = if seg.ends[0] == here {
                        seg.ends[1]
                    } else {
                        seg.ends[0]
                    };
                    let step = length(sub(key_position(next.key), key_position(here.key)));
                    if let Some(b) = seg.block {
                        on.push((b, run + step / 2.0));
                    }
                    run += step;
                    if net.nodes.contains_key(&next) {
                        break next;
                    }
                    match at[&next].iter().find(|&&o| o != s && !used[o]) {
                        Some(&o) => {
                            here = next;
                            s = o;
                        }
                        // A loop with no node on it: one here.
                        None => break next,
                    }
                };
                let a = net.nodes[&start];
                let b = net.add_node(end);
                let turn = segments[first].turn.as_ref().map(|c| {
                    if segments[first].ends[0] == start {
                        c.clone()
                    } else {
                        Curve::new(
                            [c.starts[1], c.starts[0]],
                            [c.axes[1], c.axes[0]],
                            [c.normals[1], c.normals[0]],
                        )
                    }
                });
                let e = net.graph.edges.len();
                net.graph.connect(a, b, turn);
                // `TrackGraph.connectNodes`: the curve's material, or the run's, all one.
                let track = laid.track_type(segments[first].material.as_ref());
                net.graph.edges[e].track.clone_from(&track);
                net.graph.edges[Graph::reverse(e)].track = track;
                if let Some(c) = segments[first].curve {
                    let forward = segments[first].ends[0] == start;
                    net.curve_edges
                        .insert(c, if forward { e } else { Graph::reverse(e) });
                }
                for &(block, along) in &on {
                    net.blocks.insert(
                        block,
                        Location {
                            edge: e,
                            position: along,
                        },
                    );
                }
            }
        }
        net.marks = vec![Vec::new(); net.graph.edges.len()];
        for &pos in stations {
            let own = targets.get(&pos).copied();
            let Some((target, loc)) = net.bind(tracks, pos, own, PointKind::Station) else {
                continue;
            };
            let i = net.stations.len();
            if own.is_none() {
                net.two_way.insert(i);
            }
            net.bound.insert(pos, target);
            net.stations.push((pos, loc));
            net.mark(loc, Mark::Station(i));
        }
        for &(pos, kind) in signals {
            let own = targets.get(&pos).copied();
            let Some((target, loc)) = net.bind(tracks, pos, own, PointKind::Signal) else {
                continue;
            };
            net.bound.insert(pos, target);
            // On the piece's even edge; side 0 for the trains running along it.
            let side = side_of(loc.edge);
            let at = net.even(loc);
            let b =
                match net.signals.iter().position(|b| {
                    b.at.edge == at.edge && (b.at.position - at.position).abs() < 1.0e-6
                }) {
                    Some(b) => b,
                    None => {
                        net.signals.push(Boundary {
                            at,
                            ..Boundary::default()
                        });
                        net.mark(at, Mark::Signal(net.signals.len() - 1));
                        net.signals.len() - 1
                    }
                };
            let boundary = &mut net.signals[b];
            // `blockEntityAdded`: the side takes its first block's type.
            if boundary.blocks[side].is_empty() {
                boundary.types[side] = kind;
            }
            boundary.blocks[side].push(pos);
            net.signal_sides.insert(pos, (b, side));
        }
        for m in &mut net.marks {
            m.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
        net.sections();
        net.cross_sections();
        net.chains();
        net
    }

    /// Track observers on the track they picked (`TrackTargetingBehaviour`), or with none the
    /// track beside them, each on its piece's even edge; they split no section.
    pub fn bind_observers(
        &mut self,
        tracks: &HashMap<Place, TrackShape>,
        observers: &[Place],
        targets: &HashMap<Place, Target>,
    ) {
        for &pos in observers {
            let own = targets.get(&pos).copied();
            let Some((target, loc)) = self.bind(tracks, pos, own, PointKind::Observer) else {
                continue;
            };
            self.bound.insert(pos, target);
            self.observe(pos, loc);
        }
        for m in &mut self.marks {
            m.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
    }

    /// Addon edge points (`create::api::trains::points`), each a track observer of its own after
    /// Create's are bound: on its pick, or with none the track beside it, as a track observer
    /// binds, each charging its cost. In the order given (the railway's: those bound before
    /// first, then by place), each binds only where a track observer picked with the item could
    /// go (`overlap`): never on a junction, nor within 0.75 of a station, signal, track observer
    /// or edge point bound before it. Those refused stand on no track.
    pub fn bind_points(
        &mut self,
        tracks: &HashMap<Place, TrackShape>,
        points: &[(Place, PointPenalty)],
        targets: &HashMap<Place, Target>,
    ) {
        for &(pos, penalty) in points {
            let own = targets.get(&pos).copied();
            let Some((target, loc)) = self.bind(tracks, pos, own, PointKind::Observer) else {
                continue;
            };
            if self.overlap(tracks, pos.dim, &target, PointKind::Observer) != Overlap::Valid {
                continue;
            }
            self.bound.insert(pos, target);
            self.observe(pos, loc);
            self.edge_penalties.insert(pos, penalty);
        }
        for m in &mut self.marks {
            m.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
    }

    /// The observer at `pos` standing at `loc` (the edge its target faces along): on the piece's
    /// even edge, marked both ways.
    fn observe(&mut self, pos: Place, loc: Location) {
        let at = self.even(loc);
        let mark = Mark::Observer(self.observers.len());
        self.observers.push(ObserverPoint {
            owner: pos,
            at,
            even_forward: loc.edge.is_multiple_of(2),
        });
        self.mark(at, mark);
    }

    /// `loc` on its piece's even edge.
    fn even(&self, loc: Location) -> Location {
        if loc.edge.is_multiple_of(2) {
            loc
        } else {
            Location {
                edge: loc.edge ^ 1,
                position: self.graph.length(loc.edge) - loc.position,
            }
        }
    }

    /// Where the block at `pos` stands on the graph (`createEdgePoint`'s location, before a
    /// signal's swap): at its own pick, or with none at the track beside it, the way the port
    /// gives such a block (a signal or observer: the trains that have it on their right; a
    /// station: `POSITIVE`, Create's default). The target it is bound by, and the place.
    fn bind(
        &self,
        tracks: &HashMap<Place, TrackShape>,
        pos: Place,
        own: Option<Target>,
        kind: PointKind,
    ) -> Option<(Target, Location)> {
        let target = match own {
            Some(t) => t,
            None => {
                let track = target_track(tracks, pos)?;
                let loc = *self.blocks.get(&track)?;
                let shape = *tracks.get(&track)?;
                let front = match kind {
                    PointKind::Station => true,
                    // The way along the track the trains it stands for run.
                    PointKind::Signal | PointKind::Observer => {
                        let way = self.facing(self.even(loc).edge, track, pos);
                        let axis = shape.axes()[0];
                        let toward = f64::from(way[0]) * axis[0] + f64::from(way[1]) * axis[2];
                        toward < 0.0
                    }
                };
                Target {
                    track: track.pos,
                    front,
                    bezier: None,
                }
            }
        };
        let loc = self.target_location(tracks, pos.dim, &target)?;
        Some((target, loc))
    }

    /// `TrackGraphHelper.getGraphLocationAt` (straight track, along its first axis) or
    /// `getBezierGraphLocationAt` (a curve point) for `target` in level `dim`: the edge the point
    /// lies on, running from its back node to its front node (the way the trains it faces run),
    /// and how far along it. None off the graph or for a curve point off its curve.
    pub fn target_location(
        &self,
        tracks: &HashMap<Place, TrackShape>,
        dim: usize,
        target: &Target,
    ) -> Option<Location> {
        let track = Place {
            dim,
            pos: target.track,
        };
        let shape = *tracks.get(&track)?;
        if let Some(b) = target.bezier {
            let e = *self.curve_edges.get(&(track, b.key))?;
            let length = self.graph.length(e);
            let position = (f64::from(b.segment) + 1.0) / 2.0;
            // A segment off the curve (Create does not bound it) places nothing.
            if !(0.0..=length).contains(&position) {
                return None;
            }
            return Some(if target.front {
                Location {
                    edge: Graph::reverse(e),
                    position: length - position,
                }
            } else {
                Location { edge: e, position }
            });
        }
        // Toward the front node: against the axis by the step.
        let toward = scale(shape.axes()[0], -target.step());
        self.location_along(track, shape, toward)
    }

    /// `TrackGraphHelper.getGraphLocationAt`: the middle of the track block `track` of `shape`, on
    /// the edge that runs there the way `axis` points.
    fn location_along(&self, track: Place, shape: TrackShape, axis: Vec3) -> Option<Location> {
        let toward = [axis[0], 0.0, axis[2]];
        if shape.axes().len() > 1 {
            // A crossing's centre is a node ("Case 1"): the way out of it along the axis.
            let centre = *self.nodes.get(&NodeKey {
                dim: track.dim,
                key: key(centre(track, shape)),
            })?;
            let toward = normalize(toward);
            let edge = *self.graph.out[centre]
                .iter()
                .find(|&&e| length(sub(self.graph.direction(e, true), toward)) < 1.0 / 64.0)?;
            return Some(Location {
                edge,
                position: 0.0,
            });
        }
        let loc = *self.blocks.get(&track)?;
        let d = self.graph.direction(loc.edge, true);
        Some(if d[0] * toward[0] + d[2] * toward[2] > 0.0 {
            loc
        } else {
            Location {
                edge: Graph::reverse(loc.edge),
                position: self.graph.length(loc.edge) - loc.position,
            }
        })
    }

    /// Where a train clicked onto `target` starts (`TrainRelocator.relocate`): on a curve its
    /// point, `front` as there; on a track block its middle, along the axis nearest `look` and the
    /// way it points (`getNearestTrackAxis`), `front` left aside.
    pub fn relocation_start(
        &self,
        tracks: &HashMap<Place, TrackShape>,
        dim: usize,
        target: &Target,
        look: Vec3,
    ) -> Option<Location> {
        if target.bezier.is_some() {
            return self.target_location(tracks, dim, target);
        }
        let track = Place {
            dim,
            pos: target.track,
        };
        let shape = *tracks.get(&track)?;
        self.location_along(track, shape, shape.nearest_axis(look))
    }

    /// Which way `target` points along its track (`TrackTargetingBehaviour.prevDirection`:
    /// `TrackEdge.getDirectionAt`, turned around for a `POSITIVE` pick); none off the graph.
    pub fn pick_direction(
        &self,
        tracks: &HashMap<Place, TrackShape>,
        dim: usize,
        target: &Target,
    ) -> Option<Vec3> {
        let loc = self.target_location(tracks, dim, target)?;
        let length = self.graph.length(loc.edge);
        let (t, step) = (loc.position / length, 0.5 / length);
        let ahead = self.graph.position(loc.edge, (t + step).min(1.0));
        let behind = self.graph.position(loc.edge, (t - step).max(0.0));
        let way = normalize(sub(ahead, behind));
        Some(scale(way, if target.front { -1.0 } else { 1.0 }))
    }

    /// `TrackTargetingBlockItem.withGraphLocation`: what a `kind` picked at `target` (on track
    /// `shape`) meets. A curve point skips the junction check. Another point within 0.75 of it
    /// is `OCCUPIED`, but for a signal within 0.25 of another signal (`canCoexistWith`), which
    /// the new one joins.
    pub fn overlap(
        &self,
        tracks: &HashMap<Place, TrackShape>,
        dim: usize,
        target: &Target,
        kind: PointKind,
    ) -> Overlap {
        let Some(shape) = tracks.get(&Place {
            dim,
            pos: target.track,
        }) else {
            return Overlap::NoTrack;
        };
        if target.bezier.is_none() && shape.axes().len() > 1 {
            return Overlap::Junction;
        }
        let Some(loc) = self.target_location(tracks, dim, target) else {
            return Overlap::NoTrack;
        };
        let occupied = self.marks[loc.edge].iter().any(|&(at, mark)| {
            let d = (at - loc.position).abs();
            d <= 0.75 && !(kind == PointKind::Signal && matches!(mark, Mark::Signal(_)) && d < 0.25)
        });
        if occupied {
            Overlap::Occupied
        } else {
            Overlap::Valid
        }
    }

    /// Whether a train running along `edge` may stop at station `i` (`canApproachFrom`).
    pub fn approachable(&self, i: usize, edge: usize) -> bool {
        self.two_way.contains(&i) || self.stations[i].1.edge == edge
    }

    /// Whether the train whose wheel points are `points` (front first, all facing its front)
    /// stands over the place `at` (on an even edge): between its first and last point
    /// (`frontSignalListener` added it, `backSignalListener` not yet taken it off). Each stretch
    /// between neighbouring points is followed from the back one up to 8 edges on.
    pub fn covers(&self, points: &[Point], at: Location) -> bool {
        let g = &self.graph;
        // `at` along edge `e`, or None when it is on another piece.
        let along = |e: usize| -> Option<f64> {
            if e == at.edge {
                Some(at.position)
            } else if e == at.edge ^ 1 {
                Some(g.length(e) - at.position)
            } else {
                None
            }
        };
        for w in points.windows(2) {
            let (front, back) = (w[0], w[1]);
            if front.edge == back.edge {
                if along(back.edge).is_some_and(|p| p >= back.position && p <= front.position) {
                    return true;
                }
                continue;
            }
            if along(back.edge).is_some_and(|p| p >= back.position) {
                return true;
            }
            if along(front.edge).is_some_and(|p| p <= front.position) {
                return true;
            }
            // The edges between: the shortest way (in edges) from the back's edge to the front's.
            let mut parent: Vec<(usize, usize)> = vec![(back.edge, usize::MAX)];
            let mut frontier = vec![back.edge];
            let mut found = None;
            'search: for _ in 0..8 {
                let mut next = Vec::new();
                for &e in &frontier {
                    for n in g.onward_iter(e) {
                        if parent.iter().any(|(x, _)| *x == n) {
                            continue;
                        }
                        parent.push((n, e));
                        if n == front.edge {
                            found = Some(e);
                            break 'search;
                        }
                        next.push(n);
                    }
                }
                frontier = next;
            }
            let mut e = found.unwrap_or(back.edge);
            while e != back.edge {
                if along(e).is_some() {
                    return true;
                }
                e = parent
                    .iter()
                    .find(|(x, _)| *x == e)
                    .map_or(back.edge, |p| p.1);
            }
        }
        false
    }

    fn add_node(&mut self, k: NodeKey) -> usize {
        if let Some(&n) = self.nodes.get(&k) {
            return n;
        }
        let n = self.graph.node(k.dim, key_position(k.key));
        self.nodes.insert(k, n);
        self.keys.push(k);
        n
    }

    /// The way along the track a block beside it at `pos` looks, from the track block `track`
    /// it targets, on even edge `edge`: the edge's way when the block is on its right, else
    /// back (the trains a signal with no pick of its own stands for), snapped to x or z.
    fn facing(&self, edge: usize, track: Place, pos: Place) -> [i32; 2] {
        let d = self.graph.direction(edge, true);
        let right = [-d[2], 0.0, d[0]];
        let beside = [
            f64::from(pos.pos[0] - track.pos[0]),
            0.0,
            f64::from(pos.pos[2] - track.pos[2]),
        ];
        let s = if dot(right, beside) < 0.0 { -1.0 } else { 1.0 };
        [(d[0] * s).round() as i32, (d[2] * s).round() as i32]
    }

    /// `TrackTargetingBehaviour.render` for the signal at `pos`: what it targets and how its
    /// marker shows (`SignalBoundary.getOverlayFor`: the first block of the boundary's first side
    /// with one draws it, `DUAL` when the other side has blocks too; the rest skip). None when it
    /// is on no boundary or skips.
    pub fn signal_marker(&self, pos: Place) -> Option<(Target, bool)> {
        let target = *self.bound.get(&pos)?;
        let b = self
            .signals
            .iter()
            .find(|b| b.blocks.iter().any(|s| s.contains(&pos)))?;
        let first = if b.blocks[0].is_empty() { 1 } else { 0 };
        if b.blocks[first].first() != Some(&pos) {
            return None;
        }
        let dual = first == 0 && !b.blocks[1].is_empty();
        Some((target, dual))
    }

    fn mark(&mut self, loc: Location, mark: Mark) {
        let length = self.graph.length(loc.edge);
        self.marks[loc.edge].push((loc.position, mark));
        self.marks[Graph::reverse(loc.edge)].push((length - loc.position, mark));
    }

    /// `SignalPropagator`: the stretches between signals, joined through nodes.
    fn sections(&mut self) {
        let pieces = self.graph.edges.len() / 2;
        let mut base = Vec::with_capacity(pieces + 1);
        let mut slots = 0;
        for u in 0..pieces {
            base.push(slots);
            slots += 1 + self.signal_count(u);
        }
        base.push(slots);
        let mut parent: Vec<usize> = (0..slots).collect();
        fn find(parent: &mut [usize], mut i: usize) -> usize {
            while parent[i] != i {
                parent[i] = parent[parent[i]];
                i = parent[i];
            }
            i
        }
        for n in 0..self.graph.nodes.len() {
            let mut first = None;
            for &e in &self.graph.out[n] {
                let u = e / 2;
                // Leaving the node along a piece's own way: its first stretch; else its last.
                let slot = if e.is_multiple_of(2) {
                    base[u]
                } else {
                    base[u + 1] - 1
                };
                let root = find(&mut parent, slot);
                match first {
                    None => first = Some(root),
                    Some(f) if f != root => parent[root] = f,
                    _ => {}
                }
            }
        }
        self.section_of = (0..slots).map(|i| find(&mut parent, i)).collect();
        self.slot_base = base;
    }

    fn signal_count(&self, piece: usize) -> usize {
        self.marks[piece * 2]
            .iter()
            .filter(|(_, m)| matches!(m, Mark::Signal(_)))
            .count()
    }

    /// How many sections there can be (the size of an occupancy table).
    pub fn section_slots(&self) -> usize {
        self.section_of.len()
    }

    /// How many sections there are (`signalEdgeGroups`).
    pub fn section_count(&self) -> usize {
        let own = |(slot, section): (usize, &usize)| slot == *section;
        self.section_of
            .iter()
            .enumerate()
            .filter(|s| own(*s))
            .count()
    }

    /// The sections in the track's order, one for each stretch between signals.
    pub(crate) fn sections_in_order(&self) -> impl Iterator<Item = usize> {
        self.section_of.iter().copied()
    }

    /// The section of the stretch after the first `signals` signals along even edge `edge`.
    pub(crate) fn stretch_section(&self, edge: usize, signals: usize) -> usize {
        self.section_of[self.slot_base[edge / 2] + signals]
    }

    /// The section a place on an edge is in; one exactly at a signal is in the section beyond
    /// it, the way the edge runs.
    pub fn section(&self, edge: usize, position: f64) -> usize {
        let u = edge / 2;
        let length = self.graph.length(edge);
        let (along, beyond) = if edge.is_multiple_of(2) {
            (position, true)
        } else {
            (length - position, false)
        };
        let k = self.marks[u * 2]
            .iter()
            .filter(|(p, m)| {
                matches!(m, Mark::Signal(_)) && if beyond { *p <= along } else { *p < along }
            })
            .count();
        self.section_of[self.slot_base[u] + k]
    }

    /// The section a train enters passing boundary `b` from `side` (`getGroup`).
    pub fn beyond(&self, b: usize, side: usize) -> usize {
        let at = self.signals[b].at;
        if side == 0 {
            self.section(at.edge, at.position)
        } else {
            self.section(at.edge ^ 1, self.graph.length(at.edge) - at.position)
        }
    }

    /// The edges from the node at `from` to the one at `to`.
    pub fn edges_between(&self, from: NodeKey, to: NodeKey) -> impl Iterator<Item = usize> {
        let ends = self.nodes.get(&from).zip(self.nodes.get(&to));
        ends.into_iter().flat_map(move |(&a, &b)| {
            let out = self.graph.out[a].iter().copied();
            out.filter(move |&e| self.graph.edges[e].to == b)
        })
    }

    /// The boundary the signal block at `pos` stands on, and its side; None off the graph.
    pub fn signal_side(&self, pos: Place) -> Option<(usize, usize)> {
        self.signal_sides.get(&pos).copied()
    }

    /// `SignalBoundary.types.set`: the side's type, and the chain it looks down.
    pub fn set_signal_type(&mut self, b: usize, side: usize, kind: SignalType) {
        self.signals[b].types[side] = kind;
        self.signals[b].chain[side] = match kind {
            SignalType::Entry => Vec::new(),
            SignalType::Cross => self.chained_signals(b, side),
        };
    }

    fn chains(&mut self) {
        for b in 0..self.signals.len() {
            for side in 0..2 {
                if !self.signals[b].blocks[side].is_empty() {
                    self.set_signal_type(b, side, self.signals[b].types[side]);
                }
            }
        }
    }

    /// `SignalPropagator.collectChainedSignals`: the first boundary on each way a train may take
    /// (`canTravelTo`) past boundary `b` from `side`, and the side it passes it from.
    fn chained_signals(&self, b: usize, side: usize) -> Vec<(usize, usize)> {
        let first_signal = |edge: usize, from: f64| {
            self.marks[edge].iter().find_map(|&(pos, mark)| match mark {
                Mark::Signal(o) if pos > from => Some((o, side_of(edge))),
                _ => None,
            })
        };
        let at = self.signals[b].at;
        let (edge, position) = if side == 0 {
            (at.edge, at.position)
        } else {
            (
                Graph::reverse(at.edge),
                self.graph.length(at.edge) - at.position,
            )
        };
        if let Some(next) = first_signal(edge, position) {
            return vec![next];
        }
        let mut chain: Vec<(usize, usize)> = Vec::new();
        let mut visited = std::collections::HashSet::new();
        let mut frontier = std::collections::VecDeque::from([edge]);
        while let Some(edge) = frontier.pop_front() {
            for next in self.graph.onward_iter(edge) {
                if !visited.insert(next) {
                    continue;
                }
                visited.insert(Graph::reverse(next));
                match first_signal(next, f64::MIN) {
                    Some(found) if chain.contains(&found) => {}
                    Some(found) => chain.push(found),
                    None => frontier.push_back(next),
                }
            }
        }
        chain
    }

    /// `TrainMigration.tryMigratingTo` once the old edge is gone: the place `at` of level `dim`
    /// on a straight track running along `direction`. None where only another line crosses it.
    pub fn migrate(&self, dim: usize, at: Vec3, direction: Vec3) -> Option<Point> {
        const RADIUS: f64 = 1.0 / 64.0;
        let g = &self.graph;
        let along = normalize(direction);
        (0..g.edges.len())
            .filter(|&e| g.edges[e].turn.is_none() && !g.edges[e].interdimensional)
            .filter(|&e| self.keys[g.edges[e].from].dim == dim)
            .find_map(|e| {
                let from = g.nodes[g.edges[e].from];
                let way = normalize(sub(g.nodes[g.edges[e].to], from));
                let position = dot(sub(at, from), way);
                let off = length(sub(at, add(from, scale(way, position))));
                (dot(way, along) > 1.0 - 1.0e-5
                    && off < RADIUS
                    && (-RADIUS..=g.length(e) + RADIUS).contains(&position))
                .then(|| Point {
                    edge: e,
                    position: position.clamp(0.0, g.length(e)),
                    blocked: false,
                })
            })
    }

    /// The point on the track of level `dim` nearest `at` (within half a block) facing along
    /// `direction`, on either way of its edge.
    pub fn locate(&self, dim: usize, at: Vec3, direction: Vec3) -> Option<Point> {
        let g = &self.graph;
        let mut best: Option<(f64, usize, f64)> = None;
        for e in (0..g.edges.len()).step_by(2) {
            if self.keys[g.edges[e].from].dim != dim {
                continue;
            }
            let span = g.length(e);
            let (t, d) = match &g.edges[e].turn {
                None => {
                    let (a, b) = (g.nodes[g.edges[e].from], g.nodes[g.edges[e].to]);
                    let ab = sub(b, a);
                    let l2 = dot(ab, ab);
                    let t = if l2 == 0.0 {
                        0.0
                    } else {
                        (dot(sub(at, a), ab) / l2).clamp(0.0, 1.0)
                    };
                    (t, length(sub(at, add(a, scale(ab, t)))))
                }
                Some(c) => {
                    let steps = (c.length * 8.0).ceil().max(8.0) as usize;
                    let mut found = (0.0, f64::MAX);
                    for i in 0..=steps {
                        let t = i as f64 / steps as f64;
                        let d = length(sub(at, c.position(t)));
                        if d < found.1 {
                            found = (t, d);
                        }
                    }
                    found
                }
            };
            if d < 0.5 && best.is_none_or(|b| d < b.0) {
                best = Some((d, e, t * span));
            }
        }
        let (_, e, position) = best?;
        let p = Point {
            edge: e,
            position,
            blocked: false,
        };
        let span = g.length(e);
        let t = if span == 0.0 { 0.0 } else { position / span };
        let ahead = g.position(e, (t + 0.01).min(1.0));
        let behind = g.position(e, (t - 0.01).max(0.0));
        Some(if dot(sub(ahead, behind), direction) < 0.0 {
            p.flipped(g)
        } else {
            p
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::track_curves::Saved;

    const UP: Vec3 = [0.0, 1.0, 0.0];

    fn place(pos: [i32; 3]) -> Place {
        Place { dim: 0, pos }
    }

    fn node(k: Key) -> NodeKey {
        NodeKey { dim: 0, key: k }
    }

    fn build(
        tracks: &HashMap<Place, TrackShape>,
        curves: &Curves,
        stations: &[Place],
        signals: &[(Place, SignalType)],
    ) -> Network {
        Network::build_world(
            tracks,
            &Laid::default(),
            [(0, curves)],
            &HashMap::new(),
            stations,
            signals,
            &HashMap::new(),
        )
    }

    pub fn line(
        tracks: &mut HashMap<Place, TrackShape>,
        from: [i32; 3],
        step: [i32; 3],
        n: i32,
        shape: TrackShape,
    ) {
        for i in 0..n {
            tracks.insert(
                place([
                    from[0] + step[0] * i,
                    from[1] + step[1] * i,
                    from[2] + step[2] * i,
                ]),
                shape,
            );
        }
    }

    #[test]
    fn a_straight_line_is_one_edge_per_chunk() {
        let mut t = HashMap::new();
        line(&mut t, [1, 64, 3], [1, 0, 0], 10, TrackShape::Xo);
        let n = build(&t, &Curves::default(), &[], &[]);
        // Two nodes, one piece of track both ways.
        assert_eq!(n.graph.nodes.len(), 2);
        assert_eq!(n.graph.edges.len(), 2);
        assert!((n.graph.length(0) - 10.0).abs() < 1e-9);
        assert_eq!(n.graph.nodes[0], [1.0, 64.0, 3.5]);
        // Each block's centre on it.
        let loc = n.blocks[&place([4, 64, 3])];
        assert!((loc.position - 3.5).abs() < 1e-9, "{loc:?}");
        // Over a chunk line: a node there.
        let mut t = HashMap::new();
        line(&mut t, [10, 64, 3], [1, 0, 0], 10, TrackShape::Xo);
        let n = build(&t, &Curves::default(), &[], &[]);
        assert_eq!(n.graph.nodes.len(), 3);
        assert!(n.nodes.contains_key(&node(key([16.0, 64.0, 3.5]))));
        // A slope up and on: nodes where it bends.
        let mut t = HashMap::new();
        line(&mut t, [0, 64, 1], [0, 0, 1], 3, TrackShape::Zo);
        line(&mut t, [0, 64, 4], [0, 1, 1], 3, TrackShape::As);
        line(&mut t, [0, 67, 7], [0, 0, 1], 3, TrackShape::Zo);
        let n = build(&t, &Curves::default(), &[], &[]);
        assert_eq!(n.graph.edges.len(), 6, "{:?}", n.keys);
        let slope = n.blocks[&place([0, 65, 5])].edge;
        assert!((n.graph.length(slope) - 3.0 * 2f64.sqrt()).abs() < 1e-9);
        // A 45° bend is too sharp to run over (`canTravelTo`): Create's ramps onto a slope are
        // curves laid by the track item.
        let onward = n.graph.onward(n.blocks[&place([0, 64, 2])].edge);
        assert!(onward.is_empty());
        assert_eq!(n.graph.onward(slope).len(), 0);
    }

    /// Straight along x from x = -20 to 2 at z = 0, a quarter turn of radius 7.5 to the south,
    /// and straight on south at x = 10 from z = 8 to 30.
    pub fn l_shape() -> (HashMap<Place, TrackShape>, Curves) {
        let mut t = HashMap::new();
        line(&mut t, [-20, 64, 0], [1, 0, 0], 23, TrackShape::Xo);
        line(&mut t, [10, 64, 8], [0, 0, 1], 23, TrackShape::Zo);
        let mut c = Curves::default();
        c.add(Saved {
            from: [2, 64, 0],
            to: [10, 64, 8],
            starts: [[3.0, 64.0, 0.5], [10.5, 64.0, 8.0]],
            axes: [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0]],
            normals: [UP, UP],
            girder: false,
            material: crate::track::STOCK_MATERIAL.to_owned(),
        });
        (t, c)
    }

    /// A curve of any material is crossed as Create's own: an addon material's, and one whose
    /// material is unknown or inactive here (`TrackMaterial.deserialize` falls back to andesite);
    /// the id itself stays on the curve.
    #[test]
    fn curves_of_any_material_join_as_stock() {
        let (t, stock) = l_shape();
        let turns = |curves: &Curves| {
            let n = Network::build_world(
                &t,
                &Laid::default(),
                [(0, curves)],
                &HashMap::new(),
                &[],
                &[],
                &HashMap::new(),
            );
            n.graph.edges.iter().filter(|e| e.turn.is_some()).count()
        };
        assert_eq!(turns(&stock), 2);
        for material in ["mymod:oak", "mymod:removed"] {
            let mut other = Curves::default();
            let mut saved = stock.primaries()[0].clone();
            saved.material = material.to_owned();
            other.add(saved);
            assert_eq!(turns(&other), 2, "{material}");
            assert_eq!(other.primaries()[0].material, material);
        }
    }

    #[test]
    fn a_quarter_turn_joins_two_straights() {
        let (t, c) = l_shape();
        let n = build(&t, &c, &[], &[]);
        let turn = (0..n.graph.edges.len())
            .find(|&e| n.graph.edges[e].turn.is_some())
            .unwrap();
        assert!((n.graph.length(turn) - 11.78).abs() < 0.05);
        // From the x straight, through the turn and onto the z straight.
        let west = n.blocks[&place([0, 64, 0])].edge;
        let next = n.graph.onward(west);
        assert_eq!(next.len(), 1);
        let after = n.graph.onward(next[0]);
        assert_eq!(after.len(), 1);
        let south = n.blocks[&place([10, 64, 9])].edge;
        assert!(after[0] == south || n.graph.edges[after[0]].to == n.graph.edges[south].from);
        // Nothing runs off the end of the curve sideways.
        assert!(n.graph.edges.iter().all(|e| e.from != e.to));
    }

    #[test]
    fn a_junction_is_a_node_with_three_ways() {
        let (mut t, c) = l_shape();
        // The x straight goes on past where the turn leaves.
        line(&mut t, [3, 64, 0], [1, 0, 0], 10, TrackShape::Xo);
        let n = build(&t, &c, &[], &[]);
        let at = n.nodes[&node(key([3.0, 64.0, 0.5]))];
        assert_eq!(n.graph.out[at].len(), 3);
        let west = n.blocks[&place([1, 64, 0])].edge;
        let mut onward = n.graph.onward(west);
        onward.sort();
        assert_eq!(onward.len(), 2, "on east, or into the turn");
        assert_eq!(
            onward
                .iter()
                .filter(|&&e| n.graph.edges[e].turn.is_some())
                .count(),
            1
        );
        // A crossing: its centre is a node of four, and no train turns there.
        let mut t = HashMap::new();
        line(&mut t, [0, 64, 5], [1, 0, 0], 5, TrackShape::Xo);
        line(&mut t, [6, 64, 5], [1, 0, 0], 5, TrackShape::Xo);
        line(&mut t, [5, 64, 0], [0, 0, 1], 5, TrackShape::Zo);
        line(&mut t, [5, 64, 6], [0, 0, 1], 5, TrackShape::Zo);
        t.insert(place([5, 64, 5]), TrackShape::CrO);
        let n = build(&t, &Curves::default(), &[], &[]);
        let centre = n.nodes[&node(key([5.5, 64.0, 5.5]))];
        assert_eq!(n.graph.out[centre].len(), 4);
        let into = n.graph.out[centre]
            .iter()
            .map(|&e| Graph::reverse(e))
            .next()
            .unwrap();
        assert_eq!(n.graph.onward(into).len(), 1, "straight across only");
    }

    #[test]
    fn a_train_runs_straight_over_both_lines_of_every_crossing() {
        use TrackShape::{Nd, Pd, Xo, Zo};
        for lines in [(Xo, Zo), (Pd, Nd), (Xo, Pd), (Zo, Pd), (Xo, Nd), (Zo, Nd)] {
            let at = |s: TrackShape, n: i32| {
                let a = s.axes()[0];
                place([8 + a[0] as i32 * n, 64, 8 + a[2] as i32 * n])
            };
            let mut t = HashMap::from([(at(lines.0, 0), lines.0.overlay(lines.1))]);
            for shape in [lines.0, lines.1] {
                t.extend([-3, -2, -1, 1, 2, 3].map(|n| (at(shape, n), shape)));
            }
            let n = build(&t, &Curves::default(), &[], &[]);
            let centre = n.nodes[&node(key([8.5, 64.0, 8.5]))];
            assert_eq!(n.graph.out[centre].len(), 4, "{lines:?}");
            let arm = |s, side| n.blocks[&at(s, side)].edge;
            for (shape, side) in [(lines.0, 1), (lines.0, -1), (lines.1, 1), (lines.1, -1)] {
                let mut into = arm(shape, side);
                if n.graph.edges[into].to != centre {
                    into = Graph::reverse(into);
                }
                let on = n.graph.onward(into);
                assert_eq!(on.len(), 1, "{lines:?}: no train turns on it");
                assert_eq!(
                    on[0] / 2,
                    arm(shape, -side) / 2,
                    "{lines:?} along {shape:?}"
                );
            }
        }
    }

    #[test]
    fn signals_split_the_track_into_sections() {
        let mut t = HashMap::new();
        line(&mut t, [0, 64, 0], [1, 0, 0], 15, TrackShape::Xo);
        // Signals beside x = 5 and x = 10, a station beside x = 12.
        let n = build(
            &t,
            &Curves::default(),
            &[place([12, 64, 1])],
            &[
                (place([5, 64, 1]), SignalType::Entry),
                (place([10, 64, -1]), SignalType::Entry),
            ],
        );
        assert_eq!(n.signals.len(), 2);
        assert_eq!(n.stations.len(), 1);
        let e = n.blocks[&place([0, 64, 0])].edge;
        let (a, b, c) = (n.section(e, 2.0), n.section(e, 7.0), n.section(e, 13.0));
        assert!(a != b && b != c && a != c);
        // At the signal: the section beyond it, either way.
        assert_eq!(n.section(e, 5.5), b);
        assert_eq!(n.section(Graph::reverse(e), 15.0 - 5.5), a);
        // A point found again by where it is.
        let p = n.locate(0, [7.25, 64.0, 0.5], [-1.0, 0.0, 0.0]).unwrap();
        assert_eq!(p.edge, Graph::reverse(e));
        assert!((p.position - 7.75).abs() < 1e-6);
    }

    #[test]
    fn a_signal_stands_for_the_trains_that_have_it_on_their_right() {
        let mut t = HashMap::new();
        line(&mut t, [0, 64, 0], [1, 0, 0], 20, TrackShape::Xo);
        // South of the track at x = 5: for trains running east; north at x = 10: west; both
        // sides at x = 15 (one boundary, a cross signal for the trains running west).
        let n = build(
            &t,
            &Curves::default(),
            &[],
            &[
                (place([5, 64, 1]), SignalType::Entry),
                (place([10, 64, -1]), SignalType::Entry),
                (place([15, 64, 1]), SignalType::Entry),
                (place([15, 64, -1]), SignalType::Cross),
            ],
        );
        assert_eq!(n.signals.len(), 3, "the two at x = 15 are one boundary");
        let east = n.blocks[&place([0, 64, 0])].edge;
        let east_side = side_of(east);
        let at = |x: f64| {
            n.signals
                .iter()
                .find(|b| {
                    let p = if b.at.edge == east {
                        b.at.position
                    } else {
                        20.0 - b.at.position
                    };
                    (p - x).abs() < 1e-6
                })
                .unwrap()
        };
        assert_eq!(at(5.5).blocks[east_side], [place([5, 64, 1])]);
        assert!(at(5.5).blocks[1 - east_side].is_empty());
        assert_eq!(at(10.5).blocks[1 - east_side], [place([10, 64, -1])]);
        assert!(at(10.5).blocks[east_side].is_empty());
        let both = at(15.5);
        assert_eq!(both.types[east_side], SignalType::Entry);
        assert_eq!(both.types[1 - east_side], SignalType::Cross);
        // The cross signal (westbound at x = 15) looks down its section to the boundary at
        // x = 10, passed westward.
        let b15 = n
            .signals
            .iter()
            .position(|b| std::ptr::eq(b, both))
            .unwrap();
        let b10 = n
            .signals
            .iter()
            .position(|b| std::ptr::eq(b, at(10.5)))
            .unwrap();
        assert_eq!(both.chain[1 - east_side], [(b10, 1 - east_side)]);
        assert!(
            both.chain[east_side].is_empty(),
            "an entry side has no chain"
        );
        assert_ne!(n.beyond(b15, east_side), n.beyond(b15, 1 - east_side));
    }

    #[test]
    fn a_picked_signal_stands_for_the_way_the_player_looked() {
        let mut t = HashMap::new();
        line(&mut t, [0, 64, 0], [1, 0, 0], 20, TrackShape::Xo);
        // Looking east (along x) on the x track: not `front`; west: `front`.
        let east = Target::pick([5, 64, 0], TrackShape::Xo, [1.0, -0.5, 0.1]).unwrap();
        let west = Target::pick([10, 64, 0], TrackShape::Xo, [-1.0, -0.5, 0.1]).unwrap();
        assert!(!east.front && west.front);
        // Diagonal and sloped track take a pick too; a junction does not.
        assert!(Target::pick([0; 3], TrackShape::Pd, [1.0, 0.0, 1.0]).is_some());
        assert!(
            Target::pick([0; 3], TrackShape::Ae, [-1.0, 0.0, 0.0])
                .unwrap()
                .front
        );
        assert_eq!(Target::pick([0; 3], TrackShape::CrO, [1.0, 0.0, 0.0]), None);
        // North of the track (where the rule of the right would make them westbound) and one
        // further away, and a signal with no pick beside x = 15.
        let targets = HashMap::from([(place([5, 64, -1]), east), (place([10, 64, -3]), west)]);
        let n = Network::build_world(
            &t,
            &Laid::default(),
            [(0, &Curves::default())],
            &HashMap::new(),
            &[],
            &[
                (place([5, 64, -1]), SignalType::Entry),
                (place([10, 64, -3]), SignalType::Entry),
                (place([15, 64, -1]), SignalType::Entry),
            ],
            &targets,
        );
        assert_eq!(n.signals.len(), 3);
        let e = n.blocks[&place([0, 64, 0])].edge;
        let east_side = side_of(e);
        let at = |x: f64| {
            n.signals
                .iter()
                .find(|b| {
                    let p = if b.at.edge == e {
                        b.at.position
                    } else {
                        20.0 - b.at.position
                    };
                    (p - x).abs() < 1e-6
                })
                .unwrap()
        };
        assert_eq!(at(5.5).blocks[east_side], [place([5, 64, -1])]);
        assert_eq!(at(10.5).blocks[1 - east_side], [place([10, 64, -3])]);
        assert_eq!(at(15.5).blocks[1 - east_side], [place([15, 64, -1])]);
        // The marker turned by the pick's way: against the trains it stands for.
        let marker = |p| n.signal_marker(place(p)).map(|(t, _)| (t.track, t.front));
        assert_eq!(marker([5, 64, -1]), Some(([5, 64, 0], false)));
        assert_eq!(marker([10, 64, -3]), Some(([10, 64, 0], true)));
        assert_eq!(marker([15, 64, -1]), Some(([15, 64, 0], true)));
    }

    #[test]
    fn levels_built_together_are_disjoint_graphs() {
        // The same line of track at the same coordinates in two levels, a signal and a station
        // beside each, and a train's wheel looked for in either.
        let mut t = HashMap::new();
        for dim in [0, 1] {
            for x in 0..15 {
                t.insert(
                    Place {
                        dim,
                        pos: [x, 64, 0],
                    },
                    TrackShape::Xo,
                );
            }
        }
        let beside = |dim, x| Place {
            dim,
            pos: [x, 64, 1],
        };
        let c = Curves::default();
        let n = Network::build_world(
            &t,
            &Laid::default(),
            [(0, &c), (1, &c)],
            &HashMap::new(),
            &[beside(0, 12), beside(1, 3)],
            &[
                (beside(0, 5), SignalType::Entry),
                (beside(1, 5), SignalType::Cross),
            ],
            &HashMap::new(),
        );
        assert_eq!(
            n.graph.edges.len(),
            4,
            "one piece of track both ways in each level"
        );
        let edge = |dim| {
            n.blocks[&Place {
                dim,
                pos: [0, 64, 0],
            }]
                .edge
        };
        let (a, b) = (edge(0), edge(1));
        assert_ne!(a / 2, b / 2);
        assert!(n.graph.onward(a).is_empty() && n.graph.onward(b).is_empty());
        for dim in [0, 1] {
            let e = edge(dim);
            assert_eq!(n.keys[n.graph.edges[e].from].dim, dim);
            assert_eq!(n.keys[n.graph.edges[e].to].dim, dim);
            assert!((n.graph.length(e) - 15.0).abs() < 1e-9);
            let found = n.locate(dim, [7.25, 64.0, 0.5], [1.0, 0.0, 0.0]).unwrap();
            assert_eq!(found.edge / 2, e / 2);
        }
        assert_eq!(n.stations.len(), 2);
        assert_eq!(n.stations[0].0, beside(0, 12));
        assert_eq!(n.stations[1].0, beside(1, 3));
        assert_eq!(n.signals.len(), 2);
        for (dim, kind) in [(0, SignalType::Entry), (1, SignalType::Cross)] {
            let b = n
                .signals
                .iter()
                .find(|b| b.blocks.iter().flatten().any(|p| p.dim == dim))
                .unwrap();
            assert!(
                b.blocks
                    .iter()
                    .zip(b.types)
                    .any(|(blocks, t)| !blocks.is_empty() && t == kind)
            );
        }
        assert_ne!(
            n.section(a, 2.0),
            n.section(b, 2.0),
            "sections never join across levels"
        );
    }

    /// Level 0 east along x from 0 to 40 (a portal track at 40, whose portal is at 41), level 1
    /// from 100 to 140 (a portal track at 100, whose portal is at 99), the two bound together.
    fn portal_world() -> (HashMap<Place, TrackShape>, HashMap<Place, Place>) {
        let mut t = HashMap::new();
        for x in 0..40 {
            t.insert(
                Place {
                    dim: 0,
                    pos: [x, 64, 0],
                },
                TrackShape::Xo,
            );
        }
        for x in 101..141 {
            t.insert(
                Place {
                    dim: 1,
                    pos: [x, 64, 0],
                },
                TrackShape::Xo,
            );
        }
        let (a, b) = (
            Place {
                dim: 0,
                pos: [40, 64, 0],
            },
            Place {
                dim: 1,
                pos: [100, 64, 0],
            },
        );
        t.insert(a, TrackShape::Te);
        t.insert(b, TrackShape::Tw);
        (t, HashMap::from([(a, b), (b, a)]))
    }

    #[test]
    fn a_portal_link_joins_the_levels_through_a_node_at_each_side() {
        let (t, portals) = portal_world();
        let c = Curves::default();
        let n = Network::build_world(
            &t,
            &Laid::default(),
            [(0, &c), (1, &c)],
            &portals,
            &[],
            &[],
            &HashMap::new(),
        );
        // The link joins the east end of the track at x = 40 to the west end of the one at 100.
        let (a, b) = (
            n.nodes[&NodeKey {
                dim: 0,
                key: key([41.0, 64.0, 0.5]),
            }],
            n.nodes[&NodeKey {
                dim: 1,
                key: key([100.0, 64.0, 0.5]),
            }],
        );
        let link = n.graph.out[a]
            .iter()
            .copied()
            .find(|&e| n.graph.edges[e].to == b)
            .expect("a link");
        assert!(n.graph.edges[link].interdimensional);
        assert_eq!(n.graph.length(link), 0.0);
        // From the end of level 0's run a train goes on over it, and from there on in level 1; the
        // other way too. Nothing else joins the levels.
        let east = n.blocks[&Place {
            dim: 0,
            pos: [39, 64, 0],
        }]
            .edge;
        let east = if n.graph.edges[east].to == a {
            east
        } else {
            east ^ 1
        };
        assert_eq!(n.graph.onward(east), [link]);
        let into = n.graph.onward(link);
        assert_eq!(into.len(), 1);
        assert_eq!(n.keys[n.graph.edges[into[0]].from].dim, 1);
        assert_eq!(
            n.graph.edges.iter().filter(|e| e.interdimensional).count(),
            2
        );
        // Tracks bound to nothing, or to a block that is no track, are not linked.
        let n = Network::build_world(
            &t,
            &Laid::default(),
            [(0, &c), (1, &c)],
            &HashMap::new(),
            &[],
            &[],
            &HashMap::new(),
        );
        assert!(n.graph.edges.iter().all(|e| !e.interdimensional));
        let lost = HashMap::from([(
            Place {
                dim: 0,
                pos: [40, 64, 0],
            },
            Place {
                dim: 1,
                pos: [7, 64, 0],
            },
        )]);
        let n = Network::build_world(
            &t,
            &Laid::default(),
            [(0, &c), (1, &c)],
            &lost,
            &[],
            &[],
            &HashMap::new(),
        );
        assert!(n.graph.edges.iter().all(|e| !e.interdimensional));
    }

    #[test]
    fn signal_sections_join_across_a_portal_link() {
        let (t, portals) = portal_world();
        let c = Curves::default();
        let beside = |dim, x| Place {
            dim,
            pos: [x, 64, 1],
        };
        let n = Network::build_world(
            &t,
            &Laid::default(),
            [(0, &c), (1, &c)],
            &portals,
            &[],
            &[
                (beside(0, 20), SignalType::Entry),
                (beside(1, 120), SignalType::Entry),
            ],
            &HashMap::new(),
        );
        let on = |dim, x| {
            n.blocks[&Place {
                dim,
                pos: [x, 64, 0],
            }]
        };
        let section = |dim, x: i32| {
            let loc = on(dim, x);
            n.section(loc.edge, loc.position)
        };
        let (before, joined, after) = (section(0, 10), section(0, 30), section(1, 130));
        assert_eq!(
            section(1, 110),
            joined,
            "the track beyond the link is the same section"
        );
        assert_ne!(before, joined);
        assert_ne!(after, joined);
        assert_ne!(after, before);
    }

    #[test]
    fn an_edge_has_the_type_of_its_track_and_ends_where_the_material_changes() {
        let (t, mut c) = l_shape();
        for ends in c.at.values_mut() {
            for curve in ends {
                curve.material = "mymod:thin".into();
            }
        }
        let narrow = crate::track::track_type("mymod:narrow");
        let materials = HashMap::from([
            (Arc::from("mymod:thin"), narrow.clone()),
            (Arc::from("mymod:oak"), None),
        ]);
        let mut laid = Laid {
            blocks: HashMap::new(),
            materials,
        };
        let build = |laid: &Laid| {
            let none = HashMap::new();
            Network::build_world(&t, laid, [(0, &c)], &HashMap::new(), &[], &[], &none)
        };
        let plain = build(&laid);
        let typed = |n: &Network| n.graph.edges.iter().filter(|e| e.track == narrow).count();
        // The curve alone, both ways.
        assert_eq!(typed(&plain), 2);
        let curve = plain.graph.edges.iter().find(|e| e.turn.is_some()).unwrap();
        assert_eq!(curve.track, narrow);
        // Blocks -12 to -9 thin, -8 and -7 oak: nodes at -12, -8 and -6, only the thin run narrow.
        for x in -12..-8 {
            laid.blocks.insert(place([x, 64, 0]), "mymod:thin".into());
        }
        for x in [-8, -7] {
            laid.blocks.insert(place([x, 64, 0]), "mymod:oak".into());
        }
        let n = build(&laid);
        for x in [-12.0, -8.0, -6.0] {
            assert!(n.nodes.contains_key(&node(key([x, 64.0, 0.5]))), "{x}");
        }
        assert_eq!(n.keys.len(), plain.keys.len() + 3);
        assert_eq!(typed(&n), 4);
        let thin = n.blocks[&place([-10, 64, 0])].edge;
        assert_eq!(n.graph.edges[thin].track, narrow);
        assert_eq!(n.graph.edges[Graph::reverse(thin)].track, narrow);
        assert!((n.graph.length(thin) - 4.0).abs() < 1e-9);
        assert_eq!(
            n.graph.edges[n.blocks[&place([-7, 64, 0])].edge].track,
            None
        );
        // A material this game doesn't have parts nothing.
        laid.materials.clear();
        let n = build(&laid);
        assert_eq!((n.keys.len(), typed(&n)), (plain.keys.len(), 0));
    }

    #[test]
    fn a_portal_link_between_two_materials_is_one_link() {
        let (t, portals) = portal_world();
        let laid = Laid {
            blocks: HashMap::from([(*portals.keys().next().unwrap(), "mymod:thin".into())]),
            materials: HashMap::from([(
                Arc::from("mymod:thin"),
                crate::track::track_type("mymod:narrow"),
            )]),
        };
        let c = Curves::default();
        let levels = [(0, &c), (1, &c)];
        let n = Network::build_world(&t, &laid, levels, &portals, &[], &[], &HashMap::new());
        let links = n.graph.edges.iter().filter(|e| e.interdimensional);
        assert_eq!(links.count(), 2);
    }
}
