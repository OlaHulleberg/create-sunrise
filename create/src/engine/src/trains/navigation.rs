//! Path search and driving to a station (`Navigation`, `Train.Penalties`, `TravellingPoint`'s junction
//! choices): the search, the signal scout, the nearest station a driver may approach.

use super::geometry::length;
use super::railway::Railway;
use super::signals::Occupancy;
use super::train::{SHORT_OF_SIGNAL, Train, TrainOnTrack};
use crate::graph::{Graph, Point};
use crate::network::{Mark, Network, NodeKey, Place, SignalType, side_of};
use crate::schedule::{Known, Order, Probes, Schedule};
use crate::track::TrackType;
use std::collections::{BinaryHeap, HashMap, HashSet};

/// `Train.Penalties`.
pub const STATION: i32 = 50;

pub const STATION_WITH_TRAIN: i32 = 300;

pub const MANUAL_TRAIN: i32 = 200;

pub const IDLE_TRAIN: i32 = 700;

pub const ARRIVING_TRAIN: i32 = 50;

pub const WAITING_TRAIN: i32 = 50;

pub const ANY_TRAIN: i32 = 25;

pub const RED_SIGNAL: i32 = 25;

pub const REDSTONE_RED_SIGNAL: i32 = 400;

/// Where a train is going (`Navigation`): the station, how far its leading point still has to
/// go, the edges to take at junctions on the way (`currentPath`), whether it backs there
/// (`destinationBehindTrain`), and the signal it waits before, if any. `route` is the path by its
/// edges' nodes, as it is saved and found again on a graph built anew ([`Train::remember`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Nav {
    pub station: Place,
    pub distance: f64,
    /// `distanceStartedAt`: the distance it set off with.
    pub started_at: f64,
    pub path: Vec<usize>,
    pub route: Vec<[NodeKey; 2]>,
    pub behind: bool,
    pub signal: Option<f64>,
    /// That signal is a cross signal.
    pub cross: bool,
    /// It stands where trains wait for a signal, red or green.
    pub at_signal: bool,
    pub ticks_waiting: i32,
    /// The name of its station, once that is gone from the track: the train drives on to where it
    /// was and stops 10 blocks past it (`Navigation.destination` still holds the station then).
    pub gone: Option<String>,
}

impl Nav {
    /// The station it is on its way to, while there is one.
    pub fn bound_for(&self) -> Option<Place> {
        self.gone.is_none().then_some(self.station)
    }
}

/// A path walked to its station: how far that is, the edges to take at the junctions there are, and
/// the signals on the way.
struct Walked {
    distance: f64,
    path: Vec<usize>,
    signals: Vec<(usize, usize)>,
}

/// A path found (`DiscoveredPath`).
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub distance: f64,
    pub cost: f64,
    pub path: Vec<usize>,
    pub station: usize,
    pub behind: bool,
}

/// A curve the train must slow for: not a straight, gentle slope (`controlSignalScout`'s turn
/// listener).
fn slows(g: &Graph, e: usize) -> bool {
    let Some(c) = &g.edges[e].turn else {
        return false;
    };
    let v = (c.starts[0][1] - c.starts[1][1]).abs();
    if v > 1.0 / 16.0 {
        let (a, b) = (c.axes[0], c.axes[1]);
        let flat = length([a[0] + b[0], 0.0, a[2] + b[2]]);
        if flat < 1.0 / 64.0 && v / c.length < 0.225 {
            return false;
        }
    }
    true
}

/// `TravellingPoint.follow(other)`: at a junction, the way toward the edge the point ahead is on,
/// else the first. Every way is searched an edge further in turn, up to 20 edges, so the shortest
/// wins over one that comes back round. Unlike Create's, a way that only meets the far end of
/// that edge (the straight past a siding's last curve) is not it.
pub(super) fn follow(g: &Graph, target: usize, candidates: &[usize]) -> usize {
    if let Some(i) = candidates.iter().position(|&c| c == target) {
        return i;
    }
    // Each way's edges seen, in order, and how many of them were gone on from.
    let mut ways: Vec<(Vec<usize>, usize)> = candidates.iter().map(|&c| (vec![c], 0)).collect();
    for _ in 0..20 {
        for (i, (seen, done)) in ways.iter_mut().enumerate() {
            for k in std::mem::replace(done, seen.len())..seen.len() {
                for n in g.onward_iter(seen[k]) {
                    if n == target {
                        return i;
                    }
                    if !seen.contains(&n) {
                        seen.push(n);
                    }
                }
            }
        }
    }
    0
}

/// `TravellingPoint.steer(direction, up)`: at a junction, the way whose start lies closest to
/// the side asked for (`targetDot`: -1 left, 0 straight on, 1 right) of the edge it leaves,
/// `from` in the way it goes. Create reads that edge the train's way round, also running
/// `backwards`, when the controls at its back have turned the steering round too.
fn steer(g: &Graph, from: usize, steer: i8, candidates: &[usize], backwards: bool) -> usize {
    let target = -f64::from(steer.signum());
    let edge = if backwards {
        Graph::reverse(from)
    } else {
        from
    };
    let t = g.direction(edge, false);
    // `trajectory.cross(up)` with up = (0, 1, 0).
    let normal = [-t[2], 0.0, t[0]];
    let mut best = 0;
    let mut closest = f64::MAX;
    for (i, &c) in candidates.iter().enumerate() {
        let d = g.direction(c, true);
        let dot = normal[0] * d[0] + normal[2] * d[2];
        let diff = (target - dot).abs();
        if diff > closest {
            continue;
        }
        closest = diff;
        best = i;
    }
    best
}

/// How the train's front point chooses at junctions: along a path (`navigateOptions`), or by the
/// controls' steering (`steer`).
pub enum Control<'a> {
    Path(&'a mut Vec<usize>),
    Steer(i8),
}

impl Control<'_> {
    pub(super) fn select(&mut self, g: &Graph, from: usize, c: &[usize], backwards: bool) -> usize {
        match self {
            Control::Path(path) => {
                if let Some(&want) = path.first()
                    && let Some(i) = c.iter().position(|&e| e == want)
                {
                    path.remove(0);
                    return i;
                }
                0
            }
            Control::Steer(s) => steer(g, from, *s, c, backwards),
        }
    }
}

/// The search frontier (`Navigation.FrontierEntry`), cheapest first.
struct Frontier {
    key: f64,
    distance: f64,
    penalty: i32,
    has_destination: bool,
    edge: usize,
}

impl PartialEq for Frontier {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for Frontier {}

impl PartialOrd for Frontier {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Frontier {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other.key.total_cmp(&self.key)
    }
}

/// Which of a train's ends may lead it to a station (`findPathTo`'s `canDriveForward` and
/// `canDriveBackward`), and whether of two paths the nearer is taken, not the cheaper (a
/// driver's approach, `maxCost == -1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Drive {
    pub forward: bool,
    pub backward: bool,
    pub nearest: bool,
}

/// What a search knows of the world besides the graph: the train asking, the penalties other
/// trains put on edges, the stations a train stands at, sections held and how long it waited.
pub struct SearchContext<'a> {
    pub me: u32,
    pub penalties: &'a HashMap<usize, i32>,
    pub present: &'a HashMap<Place, u32>,
    pub occupancy: &'a Occupancy,
    pub ticks_waiting: i32,
    /// The track types the train looks for its way over ([`Train::routes`]).
    pub routes: &'a [TrackType],
}

/// The penalty a signal boundary passed along `edge` adds to a search (`Navigation.search`), or
/// None when no train may pass it that way (`canNavigateVia`: no signal block on that side).
fn signal_penalty(
    net: &Network,
    cx: &SearchContext,
    b: usize,
    edge: usize,
    weight: &mut i32,
) -> Option<i32> {
    let side = side_of(edge);
    if net.signals[b].blocks[side].is_empty() {
        return None;
    }
    if cx.occupancy.forced_red(b, side) {
        return Some(REDSTONE_RED_SIGNAL);
    }
    if cx
        .occupancy
        .occupied_unless_boundary(net.beyond(b, side), b)
    {
        let p = *weight;
        *weight /= 2;
        return Some(p);
    }
    Some(0)
}

/// `Navigation.search` from `start` (facing the way it goes) for the first of `targets`
/// (station indices) it reaches, by distance plus penalties plus the octile distance left.
/// Penalties add up saturating at `i32::MAX`; an addon edge point's cost is charged once for
/// each edge the search enters that holds it, the way the edge runs (on the first edge, only
/// one ahead of `start`).
pub fn search(net: &Network, start: Point, targets: &[usize], cx: &SearchContext) -> Option<Found> {
    if cx.routes.is_empty() {
        return None;
    }
    let g = &net.graph;
    let initial = start.edge;
    let to_node2 = g.length(initial) - start.position;
    let mut signal_weight = (cx.ticks_waiting * 2).clamp(RED_SIGNAL, 200);
    let mut penalty = cx.penalties.get(&initial).copied().unwrap_or(0);
    for &(pos, mark) in &net.marks[initial] {
        if pos < start.position {
            continue;
        }
        match mark {
            Mark::Signal(b) => {
                let p = signal_penalty(net, cx, b, initial, &mut signal_weight)?;
                penalty = penalty.saturating_add(p);
            }
            Mark::Observer(i) => {
                penalty = penalty.saturating_add(net.observer_penalty(i, initial));
            }
            Mark::Station(i) => {
                let present = cx.present.get(&net.stations[i].0).copied();
                let own = present == Some(cx.me);
                if present.is_some() && !own {
                    penalty = penalty.saturating_add(STATION_WITH_TRAIN);
                }
                if targets.contains(&i) && net.approachable(i, initial) {
                    return Some(Found {
                        distance: pos - start.position,
                        cost: to_node2 + f64::from(penalty),
                        path: Vec::new(),
                        station: i,
                        behind: false,
                    });
                }
                if !own {
                    penalty = penalty.saturating_add(STATION);
                }
            }
        }
    }
    let mut frontier = BinaryHeap::new();
    frontier.push(Frontier {
        key: to_node2 + f64::from(penalty),
        distance: to_node2,
        penalty,
        has_destination: false,
        edge: initial,
    });
    let mut visited: HashSet<usize> = HashSet::new();
    let mut reached: HashMap<usize, (bool, usize)> = HashMap::new();
    while let Some(entry) = frontier.pop() {
        if !visited.insert(entry.edge) {
            continue;
        }
        let e = entry.edge;
        if entry.has_destination {
            for &(pos, mark) in &net.marks[e] {
                let Mark::Station(i) = mark else { continue };
                if !targets.contains(&i) || !net.approachable(i, e) {
                    continue;
                }
                let mut path = Vec::new();
                let mut at = e;
                while at != initial {
                    let Some(&(junction, previous)) = reached.get(&at) else {
                        break;
                    };
                    if junction {
                        path.push(at);
                    }
                    at = previous;
                }
                path.reverse();
                return Some(Found {
                    distance: entry.distance - (g.length(e) - pos),
                    cost: f64::from(entry.penalty),
                    path,
                    station: i,
                    behind: false,
                });
            }
        }
        let next: Vec<usize> = g.onward(e);
        'next: for &n in &next {
            // The edge it starts on is not asked.
            if !cx.routes.contains(&g.edges[n].track) {
                continue;
            }
            let mut penalty = entry
                .penalty
                .saturating_add(cx.penalties.get(&n).copied().unwrap_or(0));
            let distance = entry.distance + g.length(n);
            let mut has_destination = false;
            for &(_, mark) in &net.marks[n] {
                match mark {
                    Mark::Signal(b) => {
                        match signal_penalty(net, cx, b, n, &mut signal_weight) {
                            Some(p) => penalty = penalty.saturating_add(p),
                            // `continue Search`: not this way.
                            None => continue 'next,
                        }
                    }
                    Mark::Observer(i) => {
                        penalty = penalty.saturating_add(net.observer_penalty(i, n));
                    }
                    Mark::Station(i) => {
                        let present = cx.present.get(&net.stations[i].0).copied();
                        let own = present == Some(cx.me);
                        if present.is_some() && !own {
                            penalty = penalty.saturating_add(STATION_WITH_TRAIN);
                        }
                        if targets.contains(&i) && net.approachable(i, n) {
                            has_destination = true;
                            break;
                        }
                        if !own {
                            penalty = penalty.saturating_add(STATION);
                        }
                    }
                }
            }
            // The octile distance from the new node to each target's first node.
            let node = g.nodes[g.edges[n].to];
            let mut remaining = 0.0f64;
            if !targets.is_empty() {
                remaining = f64::MAX;
                for &t in targets {
                    let loc = net.stations[t].1;
                    let first = g.edges[loc.edge].from;
                    let d = g.nodes[first];
                    let mut v = [
                        (node[0] - d[0]).abs(),
                        (node[1] - d[1]).abs(),
                        (node[2] - d[2]).abs(),
                    ];
                    v.sort_by(f64::total_cmp);
                    let mut r = 0.317_837_245_195_782 * v[0]
                        + 0.414_213_562_373_095 * v[1]
                        + v[2]
                        + loc.position;
                    if g.edges[e].to == first {
                        r -= g.length(n) * 2.0;
                    }
                    remaining = remaining.min(r);
                }
            }
            reached.entry(n).or_insert((next.len() > 1, e));
            frontier.push(Frontier {
                key: distance + f64::from(penalty) + remaining,
                distance,
                penalty,
                has_destination,
                edge: n,
            });
        }
    }
    None
}

/// What lies ahead of a navigating train (`Navigation.tick`'s signal scout): the signal it must
/// wait at (its distance), and the nearest curve.
pub(super) struct Scouted {
    pub(super) signal: Option<f64>,
    pub(super) cross: bool,
    pub(super) at_signal: bool,
    pub(super) curve: Option<f64>,
}

impl Train {
    /// `Navigation.tick`'s scout: from the leading point along the path, the signals ahead
    /// within the braking distance (`scan`). An entry signal whose section another train holds
    /// (or redstone holds red) stops it; a free one within reach is reserved for it. A cross
    /// signal starts a chain of sections up to the next entry signal: the train waits at the
    /// cross signal while any of them is held, and reserves them all when none is.
    pub(super) fn scout(
        &mut self,
        net: &Network,
        occ: &mut Occupancy,
        me: u32,
        nav: &Nav,
    ) -> Scouted {
        let g = &net.graph;
        let lead = self.leading(g, !nav.behind);
        let braking = self.pace().braking(self.speed);
        let no_flicker = braking + 3.0 - braking % 3.0;
        let look_ahead = if self.at_station.is_some() { 4.5 } else { 0.0 };
        // `Mth.clamp(value, min, max)`.
        let scan = if no_flicker < look_ahead {
            look_ahead
        } else {
            no_flicker.min(nav.distance)
        };
        let manual = self.manual.is_some_and(|m| m.throttle != 0.0);
        // On a curve already: it counts from here (`edgeTraversedFrom` on the first edge).
        let mut curve = slows(g, lead.edge).then_some(0.0);
        let mut waiting: Option<f64> = None;
        let mut at_cross = false;
        let mut at_signal = false;
        let mut tracking: Option<f64> = None;
        let mut chain: Vec<(usize, usize)> = Vec::new();
        let mut forced_chain = false;
        let (mut edge, mut base, mut cursor) = (lead.edge, -lead.position, 0);
        let limit = nav.distance + 50.0;
        let mut first = true;
        'walk: loop {
            for &(pos, mark) in &net.marks[edge] {
                if first && pos <= lead.position {
                    continue;
                }
                let d = base + pos;
                match mark {
                    Mark::Signal(b) => {
                        if tracking.is_none() && d > scan {
                            break 'walk;
                        }
                        at_signal |= d <= SHORT_OF_SIGNAL;
                        let side = side_of(edge);
                        let entering = net.beyond(b, side);
                        let cross = net.signals[b].types[side] == SignalType::Cross;
                        let forced = !manual && occ.forced_red(b, side);
                        let occupied = forced || !manual && occ.occupied_unless(entering, me);
                        forced_chain |= forced && (cross || tracking.is_some());
                        match tracking {
                            None => {
                                if cross {
                                    tracking = Some(d);
                                    chain.push((b, side));
                                }
                                if occupied {
                                    waiting = Some(d);
                                    at_cross = cross;
                                    if !cross {
                                        break 'walk;
                                    }
                                }
                                if !occupied
                                    && !cross
                                    && d < waiting.unwrap_or(f64::MAX) + 0.25
                                    && d < no_flicker
                                {
                                    occ.reserve(entering, b);
                                }
                            }
                            Some(start) => {
                                chain.push((b, side));
                                if occupied {
                                    waiting = Some(start);
                                    at_cross = true;
                                    if !cross {
                                        break 'walk;
                                    }
                                }
                                if !cross {
                                    if d < waiting.unwrap_or(f64::MAX) + 0.25 {
                                        tracking = None;
                                        self.reserve_chain(net, occ, &mut chain);
                                    } else {
                                        break 'walk;
                                    }
                                }
                            }
                        }
                    }
                    Mark::Observer(_) => {}
                    Mark::Station(i) => {
                        if nav.bound_for() == Some(net.stations[i].0) {
                            break 'walk;
                        }
                    }
                }
            }
            base += g.length(edge);
            if base > limit {
                break;
            }
            let mut next = None;
            let mut count = 0;
            for c in g.onward_iter(edge) {
                count += 1;
                if next.is_none() {
                    next = Some(c);
                }
                if nav.path.get(cursor) == Some(&c) {
                    next = Some(c);
                }
            }
            let Some(n) = next else {
                break;
            };
            if count > 1 && nav.path.get(cursor) == Some(&n) {
                cursor += 1;
            }
            if curve.is_none() && slows(g, n) {
                curve = Some(base.max(0.0));
            }
            edge = n;
            first = false;
        }
        if tracking.is_some() && waiting.is_none() {
            self.reserve_chain(net, occ, &mut chain);
        }
        // `currentSignalResolved`.
        if forced_chain && waiting.is_some() {
            self.reserved.clear();
        }
        Scouted {
            signal: waiting,
            cross: at_cross,
            at_signal,
            curve,
        }
    }

    /// `reserveChain`: the train holds the chain's sections, each reserved through its signal.
    fn reserve_chain(
        &mut self,
        net: &Network,
        occ: &mut Occupancy,
        chain: &mut Vec<(usize, usize)>,
    ) {
        for (b, side) in chain.drain(..) {
            if let Some(&p) = net.signals[b].blocks[side].first()
                && !self.reserved.contains(&p)
            {
                self.reserved.push(p);
            }
            occ.reserve(net.beyond(b, side), b);
        }
    }

    /// Its path from where it is now to its station; None where the path doesn't say which way to
    /// take at a junction, a signal lets no train through or the station isn't on it.
    fn walk(&self, net: &Network) -> Option<Walked> {
        let nav = self.nav.as_ref()?;
        let g = &net.graph;
        let lead = self.leading(g, !nav.behind);
        let (mut edge, mut base, mut wanted) = (lead.edge, -lead.position, nav.path.iter());
        let mut want = wanted.next();
        let (mut path, mut signals) = (Vec::new(), Vec::new());
        // A path takes no edge twice.
        for _ in 0..g.edges.len() {
            for &(pos, mark) in &net.marks[edge] {
                let d = base + pos;
                match mark {
                    Mark::Station(i)
                        if d >= 0.0
                            && net.stations[i].0 == nav.station
                            && net.approachable(i, edge) =>
                    {
                        return Some(Walked {
                            distance: d,
                            path,
                            signals,
                        });
                    }
                    Mark::Signal(b) if d > 0.0 => {
                        let side = side_of(edge);
                        if net.signals[b].blocks[side].is_empty() {
                            return None;
                        }
                        signals.push((b, side));
                    }
                    _ => {}
                }
            }
            base += g.length(edge);
            let onward = g.onward(edge);
            edge = if let Some(&e) = want.filter(|e| onward.contains(e)) {
                want = wanted.next();
                e
            } else if let [only] = onward[..] {
                only
            } else {
                return None;
            };
            if onward.len() > 1 {
                path.push(edge);
            }
        }
        None
    }

    /// Goes on along its path on a graph built anew (`Navigation.read`, whose path keeps its nodes);
    /// false when that no longer leads to its station.
    pub(super) fn resume(&mut self, net: &Network) -> bool {
        let Some(nav) = self.nav.as_mut() else {
            return false;
        };
        if nav.gone.is_some() {
            nav.path = (nav.route.iter())
                .map_while(|[from, to]| net.edges_between(*from, *to).next())
                .collect();
            self.reserved.retain(|p| net.signal_side(*p).is_some());
            return true;
        }
        let edges = (nav.route.iter()).map(|[from, to]| net.edges_between(*from, *to).next());
        let Some(path) = edges.collect::<Option<Vec<_>>>() else {
            return false;
        };
        nav.path = path;
        let Some(way) = self.walk(net) else {
            return false;
        };
        self.reserved.retain(|p| {
            net.signal_side(*p)
                .is_some_and(|s| way.signals.contains(&s))
        });
        if let Some(nav) = self.nav.as_mut() {
            nav.distance = way.distance;
            nav.path = way.path;
        }
        true
    }

    /// Takes back those of `held` whose signal is still on the way to its station.
    pub(super) fn hold_on_route(&mut self, net: &Network, held: Vec<Place>) {
        if held.is_empty() {
            return;
        }
        let ahead = self.walk(net).map_or_else(Vec::new, |w| w.signals);
        self.reserved = held;
        self.reserved
            .retain(|p| net.signal_side(*p).is_some_and(|s| ahead.contains(&s)));
    }

    /// `Navigation.findPathTo`: searched ahead of its front and behind its back (not back
    /// out of a path it is already running), only toward an end that may lead (`drive`); of
    /// two, the cheaper, or the nearer when `drive.nearest`.
    pub fn find_path(
        &self,
        net: &Network,
        targets: &[usize],
        cx: &SearchContext,
        drive: Drive,
    ) -> Option<Found> {
        let g = &net.graph;
        let mut found: [Option<Found>; 2] = [None, None];
        for (k, forward) in [true, false].into_iter().enumerate() {
            if !(if forward {
                drive.forward
            } else {
                drive.backward
            }) {
                continue;
            }
            if let Some(nav) = &self.nav
                && nav.behind == forward
            {
                continue;
            }
            found[k] = search(net, self.leading(g, forward), targets, cx).map(|mut f| {
                f.behind = !forward;
                f
            });
        }
        let [front, back] = found;
        match (front, back) {
            (None, b) => b,
            (f, None) => f,
            (Some(f), Some(b)) => Some(if drive.nearest {
                if b.distance.abs() > f.distance.abs() {
                    f
                } else {
                    b
                }
            } else if b.cost > f.cost {
                f
            } else {
                b
            }),
        }
    }

    /// `startNavigation`.
    pub fn start(&mut self, net: &Network, found: Found) {
        self.manual = None;
        self.reserved.clear();
        self.will_announce(found.distance.abs());
        let started_at = (self.nav.as_ref()).map_or(found.distance.abs(), |nav| nav.started_at);
        self.nav = Some(Nav {
            station: net.stations[found.station].0,
            distance: found.distance.abs(),
            started_at,
            path: found.path,
            route: Vec::new(),
            behind: found.behind,
            signal: None,
            cross: false,
            at_signal: false,
            ticks_waiting: 0,
            gone: None,
        });
    }
}

impl TrainOnTrack {
    /// It may look for its way again after its next move ([`Railway::reroute`]).
    fn may_reroute(&self) -> bool {
        let near = |n: &Nav| {
            let past = n.distance % 100.0 - 20.0;
            n.distance > 100.0 && past > 0.0 && past <= self.train.speed.abs() + 1.0
                || n.cross && n.ticks_waiting % 100 == 49
        };
        !self.runtime.paused
            && self.train.reserved.is_empty()
            && self.train.nav.as_ref().is_some_and(near)
    }

    /// Whether what its instruction does must be found out before this tick: only when the tick acts
    /// on the answer, or it may look for its way again on the way.
    pub fn start_wanted(&self, known: Known) -> bool {
        self.schedule.as_ref().is_some_and(|s| {
            let on_the_way = || {
                self.may_reroute()
                    && (s.entries.get(self.runtime.current))
                        .is_some_and(|e| e.instruction.asked() && e.runnable_with(known))
            };
            if self.train.nav.is_some() {
                return on_the_way();
            }
            let ticks = self.train.bound && !self.train.crashed;
            ticks && self.runtime.start_wanted_with(s, known)
        })
    }
}

impl Railway {
    /// Train `i` finds its way to the cheapest of `targets` and sets off (`findPathTo`,
    /// `startNavigation`); false when there is none.
    pub fn navigate(&mut self, i: usize, targets: &[usize]) -> bool {
        let paused = self.trains[i].runtime.paused;
        self.navigate_by(i, targets, false, paused)
    }

    /// `updateNavigationTarget`: after a move of train `i`, which had a distance to go and had waited
    /// `before`, its schedule looks for the way again every 100 blocks (120, 220 and so on before its
    /// station) and once it has waited 50 ticks at a cross signal: another station of its entry's may
    /// be the better one now, or another way. Where it stands it keeps its turn ([`Railway::turns`]),
    /// which Create's gives up. Not while it holds sections past a cross signal, nor
    /// one driven by hand. With no way found it goes on.
    pub(super) fn reroute(
        &mut self,
        i: usize,
        before: Option<(f64, i32)>,
        probes: &Probes,
        known: Known,
    ) {
        let t = &mut self.trains[i];
        let (Some((was, waited)), Some(nav)) = (before, &t.train.nav) else {
            return;
        };
        let due = was > 100.0 && was % 100.0 > 20.0 && nav.distance % 100.0 <= 20.0
            || nav.cross && nav.ticks_waiting != waited && nav.ticks_waiting % 100 == 50;
        if !due || !t.train.reserved.is_empty() || t.runtime.paused {
            return;
        }
        let Some(schedule) = t.schedule.take() else {
            return;
        };
        let asked =
            (schedule.entries.get(t.runtime.current)).is_some_and(|e| e.instruction.asked());
        let order = if asked && probes.packages.is_none() && probes.start.is_none() {
            Order::Nothing
        } else {
            let conductor = t.has_conductor(true) || t.has_conductor(false);
            (t.runtime).start_current_with(&schedule, conductor, probes, known)
        };
        t.schedule = Some(schedule);
        let targets = match &order {
            Order::Navigate(filter) => self.matching(filter),
            Order::NavigateTo(stations) => self.open_stations(stations),
            Order::Throttle(p) => {
                self.trains[i].train.set_throttle(*p);
                return;
            }
            Order::NoConductor | Order::NoPackageTarget(_) => {
                self.tell_unanswered(i, &order);
                return;
            }
            Order::Nothing => return,
        };
        // At a platform it waits for a signal further off (`preDepartureLookAhead`).
        let t = &self.trains[i].train;
        let waits = |n: &Nav| n.at_signal || n.signal.is_some() && t.speed == 0.0;
        let stood = t.nav.as_ref().map(|n| (n.behind, waits(n)));
        if !self.navigate(i, &targets) {
            self.trains[i].runtime.no_path();
            self.tell_unanswered(i, &order);
        } else if let Some(nav) = &mut self.trains[i].train.nav {
            nav.at_signal = stood == Some((nav.behind, true));
        }
    }

    /// Those of `stations` on the graph that are not in assembly mode.
    pub(super) fn open_stations(&self, stations: &[Place]) -> Vec<usize> {
        (stations.iter())
            .filter(|p| !self.assembling.contains_key(*p))
            .filter_map(|p| self.station_index(*p))
            .collect()
    }

    /// `enterAssemblyMode`: the station at `pos` is no destination now. Trains on their way to it
    /// go on to another one of their schedule's ahead, or have their trip cancelled
    /// (`startCurrentInstruction`, `startNavigation`).
    pub fn closes(&mut self, pos: Place, known: Known) {
        for i in 0..self.trains.len() {
            let t = &mut self.trains[i];
            if t.train.nav.as_ref().and_then(Nav::bound_for) != Some(pos) {
                continue;
            }
            let conductor = t.has_conductor(true) || t.has_conductor(false);
            // What such an instruction does is measured before a tick only ([`Probes`]): such a trip is
            // looked for again in the next one.
            let asked = |s: &Schedule| {
                (s.entries.get(t.runtime.current)).is_some_and(|e| e.instruction.asked())
            };
            let order = match &t.schedule {
                Some(s) if !t.runtime.paused && !asked(s) => {
                    (t.runtime).start_current_with(s, conductor, &t.probes, known)
                }
                _ => Order::Nothing,
            };
            let targets: Vec<usize> = match &order {
                Order::Navigate(filter) => self.matching(filter),
                Order::NavigateTo(stations) => self.open_stations(stations),
                _ => Vec::new(),
            };
            if !self.navigate(i, &targets) {
                self.tell_unanswered(i, &order);
                self.trains[i].cancel_navigation();
            }
        }
    }

    /// A driver approaches the nearer target (`maxCost == -1`), without other trains' path
    /// penalties. Used by the controls while space is held.
    pub(super) fn approach(&mut self, i: usize, targets: &[usize]) -> bool {
        let paused = self.trains[i].runtime.paused;
        self.navigate_by(i, targets, true, paused)
    }

    fn navigate_by(&mut self, i: usize, targets: &[usize], nearest: bool, paused: bool) -> bool {
        if targets.is_empty() || !self.trains[i].train.bound || self.trains[i].train.derailed {
            return false;
        }
        let t = &self.trains[i];
        let drive = Drive {
            forward: paused || t.has_conductor(true),
            backward: paused || (t.train.double_ended && t.has_conductor(false)),
            nearest,
        };
        let me = t.id;
        // Other trains weigh on the edges their ends stand on.
        let mut penalties: HashMap<usize, i32> = HashMap::new();
        let present = self.present_trains();
        if !nearest {
            for t in &self.trains {
                if t.id == me || !t.train.bound {
                    continue;
                }
                let p = t.navigation_penalty();
                if let (Some(a), Some(b)) = (t.train.points.first(), t.train.points.last()) {
                    for e in [a.edge, b.edge] {
                        for e in [e, Graph::reverse(e)] {
                            *penalties.entry(e).or_default() += p / 2;
                        }
                    }
                }
            }
        }
        let cx = SearchContext {
            me,
            penalties: &penalties,
            present: &present,
            occupancy: &self.occupancy,
            ticks_waiting: self.trains[i]
                .train
                .nav
                .as_ref()
                .map_or(0, |n| n.ticks_waiting),
            routes: &self.trains[i].train.routes(),
        };
        match self.trains[i]
            .train
            .find_path(&self.net, targets, &cx, drive)
        {
            Some(found) => {
                self.trains[i].train.start(&self.net, found);
                true
            }
            None => false,
        }
    }

    /// `Navigation.findNearestApproachable`: the nearest station ahead of train `i` (from its
    /// front, or its back when not `forward`) further than three quarters of its braking
    /// distance and within 32 blocks or one and a half braking distances, no other train
    /// standing at it; never past a signal from a side without blocks (`canNavigateVia`), nor over
    /// track it takes no way over ([`Train::routes`]).
    pub fn nearest_approachable(&self, i: usize, forward: bool) -> Option<usize> {
        let t = &self.trains[i];
        let g = &self.net.graph;
        let braking = t.train.speed * t.train.speed / (2.0 * t.train.pace().acceleration);
        let (min, max) = (0.75 * braking, (1.5 * braking).max(32.0));
        let start = t.train.leading(g, forward);
        // `getPresentTrain` is another train.
        let other_at = |s: usize| {
            self.present_train(self.net.stations[s].0)
                .is_some_and(|o| o.id != t.id)
        };
        let routes = t.train.routes();
        if routes.is_empty() {
            return None;
        }
        let initial = start.edge;
        let to_end = g.length(initial) - start.position;
        for &(pos, mark) in &self.net.marks[initial] {
            if pos < start.position {
                continue;
            }
            match mark {
                Mark::Signal(b) if self.net.signals[b].blocks[side_of(initial)].is_empty() => {
                    return None;
                }
                Mark::Station(s)
                    if to_end >= min
                        && pos - start.position >= min
                        && !other_at(s)
                        && self.net.approachable(s, initial) =>
                {
                    return Some(s);
                }
                _ => {}
            }
        }
        let mut frontier = BinaryHeap::new();
        frontier.push(Frontier {
            key: to_end,
            distance: to_end,
            penalty: 0,
            has_destination: false,
            edge: initial,
        });
        let mut visited: HashSet<usize> = HashSet::new();
        while let Some(entry) = frontier.pop() {
            if !visited.insert(entry.edge) || entry.distance > max {
                continue;
            }
            let e = entry.edge;
            if entry.has_destination {
                let len = g.length(e);
                for &(pos, mark) in &self.net.marks[e] {
                    let Mark::Station(s) = mark else { continue };
                    if entry.distance >= min
                        && entry.distance - (len - pos) >= min
                        && !other_at(s)
                        && self.net.approachable(s, e)
                    {
                        return Some(s);
                    }
                }
            }
            'next: for n in g.onward_iter(e) {
                if !routes.contains(&g.edges[n].track) {
                    continue;
                }
                let mut has_destination = false;
                for &(_, mark) in &self.net.marks[n] {
                    match mark {
                        Mark::Signal(b) if self.net.signals[b].blocks[side_of(n)].is_empty() => {
                            continue 'next;
                        }
                        Mark::Station(s) if self.net.approachable(s, n) => has_destination = true,
                        _ => {}
                    }
                }
                let distance = entry.distance + g.length(n);
                frontier.push(Frontier {
                    key: distance,
                    distance,
                    penalty: 0,
                    has_destination,
                    edge: n,
                });
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::{Entry, Schedule};
    use crate::track::TrackShape;
    use crate::track_curves::Curves;
    use crate::trains::test_support::{
        assemble, at, l_curves, l_shape, line, portal_railway, straight,
    };
    use crate::trains::train::Run;

    #[test]
    fn a_crashed_train_at_a_station_does_not_hold_it_against_another() {
        let mut r = straight(30);
        let station = at([20, 64, 1]);
        r.add_station(station);
        r.ensure(std::iter::once((0, &Curves::default())));
        let standing = assemble(&mut r, &[[15, 64, 0]], [1.0, 0.0, 0.0]);
        let other = assemble(&mut r, &[[2, 64, 0]], [1.0, 0.0, 0.0]);
        let target = r.station_index(station).unwrap();
        r.trains[standing].train.at_station = Some(station);
        // `getPresentTrain` is the train standing there: the other one may not approach it.
        assert_eq!(r.nearest_approachable(other, true), None);
        r.trains[standing].train.crash();
        // A crashed train has no graph and so no current station: not the station's present train.
        assert_eq!(r.nearest_approachable(other, true), Some(target));
    }

    #[test]
    fn a_carriage_follows_the_short_way_and_not_one_that_comes_back_round() {
        use crate::bezier::Curve;
        let up = [0.0, 1.0, 0.0];
        let mut g = Graph::default();
        let a = g.node(0, [0.0, 0.0, 0.0]);
        let b = g.node(0, [10.0, 0.0, 0.0]);
        g.connect(a, b, None);
        // A ring back to `a`, leaving `b` first.
        let corners = [
            ([10.0, 0.0], [18.0, 8.0], [1.0, 0.0], [0.0, -1.0]),
            ([18.0, 12.0], [10.0, 20.0], [0.0, 1.0], [1.0, 0.0]),
            ([0.0, 20.0], [-8.0, 12.0], [-1.0, 0.0], [0.0, 1.0]),
            ([-8.0, 8.0], [0.0, 0.0], [0.0, -1.0], [-1.0, 0.0]),
        ];
        let flat = |[x, z]: [f64; 2]| [x, 0.0, z];
        let mut last = b;
        for (i, (from, to, out, back)) in corners.into_iter().enumerate() {
            let start = if i == 0 { b } else { g.node(0, flat(from)) };
            if i > 0 {
                g.connect(last, start, None);
            }
            last = if i == 3 { a } else { g.node(0, flat(to)) };
            let turn = Curve::new([flat(from), flat(to)], [flat(out), flat(back)], [up, up]);
            g.connect(start, last, Some(turn));
        }
        let mut ahead = b;
        for x in [11.0, 12.0, 30.0] {
            let next = g.node(0, [x, 0.0, 0.0]);
            g.connect(ahead, next, None);
            ahead = next;
        }
        let onward = g.onward(0);
        let straight = onward.iter().position(|&e| g.edges[e].turn.is_none());
        assert_eq!((onward.len(), straight), (2, Some(1)));
        // The carriage ahead is on the last edge, two past the junction.
        let target = g.edges.len() - 2;
        assert_eq!(follow(&g, target, &onward), 1);
        let round = [onward[1], onward[0]];
        assert_eq!(follow(&g, target, &round), 0);
    }

    /// The last curve of a passing siding ends where the straight past it does.
    #[test]
    fn a_carriage_follows_the_one_ahead_through_a_siding_and_not_past_it() {
        use crate::bezier::Curve;
        let up = [0.0, 1.0, 0.0];
        for straight_first in [true, false] {
            let mut g = Graph::default();
            let [before, a, b, c, d] = [
                [-20.0, 0.0],
                [0.0, 0.0],
                [10.0, 5.0],
                [14.0, 5.0],
                [24.0, 0.0],
            ]
            .map(|[x, z]| g.node(0, [x, 0.0, z]));
            g.connect(before, a, None);
            if straight_first {
                g.connect(a, d, None);
            }
            for (from, to) in [(a, b), (c, d)] {
                let ends = [g.nodes[from], g.nodes[to]];
                let axes = [[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0]];
                g.connect(from, to, Some(Curve::new(ends, axes, [up, up])));
            }
            g.connect(b, c, None);
            if !straight_first {
                g.connect(a, d, None);
            }
            let between = |from, to| {
                let found =
                    (0..g.edges.len()).find(|&e| (g.edges[e].from, g.edges[e].to) == (from, to));
                found.unwrap()
            };
            let onward = g.onward(0);
            assert_eq!(onward.len(), 2);
            for ahead in [between(b, c), between(c, d)] {
                assert_eq!(onward[follow(&g, ahead, &onward)], between(a, b));
            }
        }
    }

    #[test]
    fn pathfinding_takes_the_branch_that_leads_to_the_station() {
        let mut r = l_shape();
        // The x straight goes on east past the turn to x = 40, with a station by x = 30.
        let mut t = HashMap::new();
        line(&mut t, [3, 64, 0], [1, 0, 0], 38, TrackShape::Xo);
        for (p, s) in t {
            r.set_track(at(p), s);
        }
        r.add_station(at([30, 64, 1]));
        r.add_station(at([11, 64, 40]));
        r.ensure(std::iter::once((0, &l_curves())));
        let i = assemble(&mut r, &[[-30, 64, 0]], [1.0, 0.0, 0.0]);
        let turn = (0..r.net.graph.edges.len())
            .find(|&e| r.net.graph.edges[e].turn.is_some())
            .unwrap();
        let east = r.station_index(at([30, 64, 1])).unwrap();
        let south = r.station_index(at([11, 64, 40])).unwrap();
        assert!(r.navigate(i, &[south]));
        let nav = r.trains[i].train.nav.clone().unwrap();
        assert_eq!(nav.path, vec![turn], "into the turn at the junction");
        assert!(r.navigate(i, &[east]));
        let nav = r.trains[i].train.nav.clone().unwrap();
        assert_eq!(nav.path.len(), 1);
        assert!(r.net.graph.edges[nav.path[0]].turn.is_none(), "straight on");
        // It runs there, past the junction.
        let mut events = Vec::new();
        for _ in 0..1000 {
            r.tick(&mut events);
            if events.iter().any(|e| e.run == Run::Arrived) {
                break;
            }
        }
        let front = r.trains[i].train.points[0].at(&r.net.graph);
        assert!(
            (front[0] - 30.5).abs() < 0.5 && front[2] == 0.5,
            "{front:?}"
        );
    }

    #[test]
    fn a_picked_station_takes_trains_only_the_way_it_was_picked() {
        use crate::network::Target;
        let mut r = straight(40);
        let station = at([20, 64, 1]);
        r.add_station(station);
        // Picked looking west (`POSITIVE` on the x track): trains running west stop there.
        r.set_target(
            station,
            Some(Target {
                track: [20, 64, 0],
                front: true,
                bezier: None,
            }),
        );
        r.ensure(std::iter::once((0, &Curves::default())));
        let target = r.station_index(station).unwrap();
        let east = assemble(&mut r, &[[5, 64, 0]], [1.0, 0.0, 0.0]);
        let west = assemble(&mut r, &[[35, 64, 0]], [-1.0, 0.0, 0.0]);
        assert!(
            !r.navigate(east, &[target]),
            "it can't stop there running east"
        );
        assert!(r.navigate(west, &[target]));
        // A station with no pick of its own still takes trains either way.
        r.set_target(station, None);
        r.ensure(std::iter::once((0, &Curves::default())));
        assert!(r.navigate(east, &[target]));
    }

    #[test]
    fn a_station_picked_on_a_curve_stands_on_its_curve() {
        use crate::network::{Bezier, Overlap, PointKind, Target};
        let mut r = l_shape();
        let station = at([5, 64, 4]);
        r.add_station(station);
        let picked = Target {
            track: [2, 64, 0],
            front: false,
            bezier: Some(Bezier {
                key: [10, 64, 8],
                segment: 3,
            }),
        };
        r.set_target(station, Some(picked));
        r.ensure(std::iter::once((0, &l_curves())));
        let i = r.station_index(station).unwrap();
        let loc = r.net.stations[i].1;
        assert!(r.net.graph.edges[loc.edge].turn.is_some(), "on the curve");
        assert!((loc.position - 2.0).abs() < 1e-9, "(segment + 1) / 2 along");
        // `POSITIVE` is the same point from the curve's other end.
        let back = Target {
            front: true,
            ..picked
        };
        let other = r.net.target_location(&r.tracks, 0, &back).unwrap();
        assert_eq!(other.edge, loc.edge ^ 1);
        let length = r.net.graph.length(loc.edge);
        assert!((other.position - (length - 2.0)).abs() < 1e-9);
        // Another point there is occupied; a segment off the curve is no track.
        assert_eq!(
            r.net.overlap(&r.tracks, 0, &picked, PointKind::Signal),
            Overlap::Occupied
        );
        let off = Target {
            bezier: Some(Bezier {
                key: [10, 64, 8],
                segment: 10_000,
            }),
            ..picked
        };
        assert_eq!(
            r.net.overlap(&r.tracks, 0, &off, PointKind::Station),
            Overlap::NoTrack
        );
        // A train sent there stops on the curve.
        let train = assemble(&mut r, &[[-30, 64, 0]], [1.0, 0.0, 0.0]);
        assert!(r.navigate(train, &[i]));
        let mut events = Vec::new();
        for _ in 0..1000 {
            r.tick(&mut events);
            if events.iter().any(|e| e.run == Run::Arrived) {
                break;
            }
        }
        let front = r.trains[train].train.points[0];
        assert_eq!(front.edge, loc.edge);
        assert!((front.position - loc.position).abs() < 0.5, "{front:?}");
    }

    #[test]
    fn a_diagonal_pick_binds_a_signal_to_diagonal_track() {
        use crate::network::{PointKind, Target};
        let mut r = Railway::default();
        let mut t = HashMap::new();
        line(&mut t, [0, 64, 0], [1, 0, 1], 12, TrackShape::Pd);
        for (p, s) in t {
            r.set_track(at(p), s);
        }
        let look = [1.0, 0.0, 1.0];
        let target = Target::pick([6, 64, 6], TrackShape::Pd, look).unwrap();
        assert!(!target.front);
        assert_eq!(
            r.net.overlap(&r.tracks, 0, &target, PointKind::Signal),
            crate::network::Overlap::NoTrack,
            "no graph yet"
        );
        r.add_signal(at([7, 64, 5]), SignalType::Entry, false);
        r.set_target(at([7, 64, 5]), Some(target));
        r.ensure(std::iter::once((0, &Curves::default())));
        assert_eq!(r.net.signals.len(), 1);
        let loc = r.net.target_location(&r.tracks, 0, &target).unwrap();
        let d = r.net.graph.direction(loc.edge, true);
        assert!(d[0] > 0.0 && d[2] > 0.0, "the way the player looked: {d:?}");
        let b = &r.net.signals[0];
        assert_eq!(
            b.blocks[crate::network::side_of(loc.edge)],
            [at([7, 64, 5])]
        );
    }

    fn two_way_line() -> (Railway, usize, usize, usize) {
        let mut r = straight(100);
        r.add_station(at([10, 64, 1]));
        r.add_station(at([80, 64, 1]));
        r.stations.insert(at([10, 64, 1]), "Back".into());
        r.stations.insert(at([80, 64, 1]), "Front".into());
        r.ensure(std::iter::once((0, &Curves::default())));
        let a = assemble(&mut r, &[[40, 64, 0]], [1.0, 0.0, 0.0]);
        r.trains[a].schedule = Some(Schedule::default());
        let back = r.station_index(at([10, 64, 1])).unwrap();
        let front = r.station_index(at([80, 64, 1])).unwrap();
        (r, a, back, front)
    }

    #[test]
    fn only_the_end_with_a_conductor_can_drive_a_schedule() {
        let (mut r, a, back, front) = two_way_line();
        r.trains[a].conductors = vec![[true, false]];
        assert!(r.navigate(a, &[back, front]));
        assert!(!r.trains[a].train.nav.as_ref().unwrap().behind);

        r.trains[a].train.nav = None;
        r.trains[a].conductors = vec![[false, true]];
        // As `canDriveBackward`: a back-facing mob cannot drive a single-ended train.
        r.trains[a].train.double_ended = false;
        assert!(!r.navigate(a, &[back, front]));
        r.trains[a].train.double_ended = true;
        assert!(r.navigate(a, &[back, front]));
        assert!(r.trains[a].train.nav.as_ref().unwrap().behind);

        r.trains[a].train.nav = None;
        r.trains[a].conductors = vec![[false, false]];
        assert!(!r.navigate(a, &[back, front]));
        // A paused driver's approach may use either end, even on a single-ended train.
        r.trains[a].runtime.paused = true;
        assert!(r.navigate(a, &[back, front]));
    }

    #[test]
    fn a_moving_train_can_choose_a_new_path_behind_it() {
        let (mut r, a, back, _) = two_way_line();
        r.trains[a].conductors = vec![[false, true]];
        r.trains[a].train.speed = 1.0;
        assert!(r.trains[a].train.nav.is_none());
        assert!(r.navigate(a, &[back]));
        assert!(r.trains[a].train.nav.as_ref().unwrap().behind);
    }

    /// A train that can go both ways, bound for "Front" at x 80, with more stations of that
    /// name at the x of `others`.
    fn bound_for_a_closing_station(others: &[i32]) -> (Railway, usize) {
        let (mut r, a, _, _) = two_way_line();
        for x in others {
            r.add_station(at([*x, 64, 1]));
            r.stations.insert(at([*x, 64, 1]), "Front".into());
        }
        r.ensure(std::iter::once((0, &Curves::default())));
        r.trains[a].train.double_ended = true;
        r.trains[a].conductors = vec![[true, true]];
        r.trains[a].schedule = Some(Schedule {
            entries: vec![Entry::station("Front", Vec::new())],
            cyclic: true,
            saved_progress: 0,
        });
        let front = r.station_index(at([80, 64, 1])).unwrap();
        assert!(r.navigate(a, &[front]));
        r.trains[a].runtime.started();
        r.assembling.insert(at([80, 64, 1]), [1, 0, 0]);
        r.closes(at([80, 64, 1]), Known::NONE);
        (r, a)
    }

    #[test]
    fn a_train_goes_on_to_a_station_ahead_as_its_own_closes() {
        use crate::schedule::State;
        let (r, a) = bound_for_a_closing_station(&[20, 90]);
        let t = &r.trains[a];
        assert_eq!(t.train.nav.as_ref().unwrap().station, at([90, 64, 1]));
        assert_eq!(t.runtime.state, State::InTransit);
    }

    /// What packages there are, or what another mod's instruction does, isn't known as a station
    /// closes: the train looks for it again in its next tick, and doesn't pass over the entry.
    #[test]
    fn a_trip_for_packages_keeps_its_entry_as_its_station_closes() {
        use crate::schedule::{Instruction, Part, State};
        let known = Known {
            instruction: &|_: &str| Some(true),
            ..Known::NONE
        };
        for instruction in [
            Instruction::FetchPackages("*".into()),
            Instruction::DeliverPackages,
            Instruction::Addon(Part::new("m:go", Vec::new())),
        ] {
            let (mut r, a, front, _) = two_way_line();
            r.trains[a].conductors = vec![[true, true]];
            r.trains[a].schedule = Some(Schedule {
                entries: vec![
                    Entry {
                        instruction,
                        conditions: Vec::new(),
                    },
                    Entry::station("Back", Vec::new()),
                ],
                cyclic: true,
                saved_progress: 0,
            });
            assert!(r.navigate(a, &[front]));
            r.trains[a].runtime.started();
            let closing = r.net.stations[front].0;
            r.assembling.insert(closing, [1, 0, 0]);
            r.closes(closing, known);
            let t = &r.trains[a];
            assert!(t.train.nav.is_none() && t.start_wanted(known));
            assert_eq!((t.runtime.current, t.runtime.state), (0, State::PreTransit));
        }
    }

    #[test]
    fn a_trip_is_cancelled_as_its_station_closes_with_none_ahead() {
        use crate::schedule::State;
        let (r, a) = bound_for_a_closing_station(&[20]);
        let t = &r.trains[a];
        assert!(t.train.nav.is_none());
        assert_eq!(t.runtime.state, State::PreTransit);
    }

    #[test]
    fn losing_the_driver_at_the_navigating_end_cancels_the_trip() {
        use crate::schedule::State;
        let (mut r, a, _, front) = two_way_line();
        r.trains[a].schedule = Some(Schedule {
            entries: vec![Entry::station("Front", Vec::new())],
            cyclic: true,
            saved_progress: 0,
        });
        r.trains[a].conductors = vec![[true, false]];
        assert!(r.navigate(a, &[front]));
        r.trains[a].runtime.started();
        r.trains[a].train.reserved.push(at([0, 64, 0]));
        // A conductor at the other end does not keep a forward trip alive.
        r.trains[a].conductors = vec![[false, true]];
        let mut events = Vec::new();
        r.tick(&mut events);
        assert!(r.trains[a].train.nav.is_none());
        assert!(r.trains[a].train.reserved.is_empty());
        assert_eq!(r.trains[a].runtime.state, State::PreTransit);
        // The runtime ticked first, as in Create; the next looks for a driver and waits.
        assert_eq!(r.trains[a].runtime.cooldown, 0);
        r.tick(&mut events);
        assert_eq!(r.trains[a].runtime.cooldown, crate::schedule::INTERVAL);
    }

    #[test]
    fn a_schedule_tick_cannot_bypass_the_conductor_check() {
        let (mut r, a, _, _) = two_way_line();
        r.trains[a].schedule = Some(Schedule {
            entries: vec![Entry::station("Front", Vec::new())],
            cyclic: true,
            saved_progress: 0,
        });
        r.trains[a].conductors = vec![[false, false]];
        let mut events = Vec::new();
        r.tick(&mut events);
        assert!(r.trains[a].train.nav.is_none());
        assert_eq!(r.trains[a].runtime.cooldown, crate::schedule::INTERVAL);
    }

    #[test]
    fn a_driver_takes_the_nearer_path_without_train_penalties() {
        let (mut r, a, back, front) = two_way_line();
        let _idle_on_the_back_edge = assemble(&mut r, &[[15, 64, 0]], [1.0, 0.0, 0.0]);
        // Cost-based schedule navigation avoids the idle train despite the station beyond it.
        assert!(r.navigate(a, &[back, front]));
        assert!(!r.trains[a].train.nav.as_ref().unwrap().behind);
        r.trains[a].train.nav = None;
        r.trains[a].runtime.paused = true;
        // A driver's approach ignores train penalties and simply takes the nearer station.
        assert!(r.approach(a, &[back, front]));
        assert!(r.trains[a].train.nav.as_ref().unwrap().behind);
    }

    #[test]
    fn a_train_waits_before_a_signal_whose_section_is_held() {
        let mut r = Railway::default();
        let mut t = HashMap::new();
        line(&mut t, [0, 64, 0], [1, 0, 0], 200, TrackShape::Xo);
        for (p, s) in t {
            r.set_track(at(p), s);
        }
        r.add_signal(at([100, 64, 1]), SignalType::Entry, false);
        r.add_station(at([180, 64, 1]));
        r.ensure(std::iter::once((0, &Curves::default())));
        let a = assemble(&mut r, &[[10, 64, 0]], [1.0, 0.0, 0.0]);
        let b = assemble(&mut r, &[[150, 64, 0]], [1.0, 0.0, 0.0]);
        let station = r.station_index(at([180, 64, 1])).unwrap();
        assert!(r.navigate(a, &[station]));
        let mut events = Vec::new();
        for _ in 0..1500 {
            r.tick(&mut events);
        }
        let front = r.trains[a].train.points[0].at(&r.net.graph);
        assert!(
            front[0] < 100.5 && front[0] > 99.0,
            "waits before the signal: {front:?}"
        );
        assert!(r.trains[a].train.nav.is_some(), "still going there");
        // The other train leaves the section: it goes on.
        r.trains.remove(b);
        for _ in 0..1500 {
            r.tick(&mut events);
            if events.iter().any(|e| e.run == Run::Arrived) {
                break;
            }
        }
        let front = r.trains[a].train.points[0].at(&r.net.graph);
        assert!((front[0] - 180.5).abs() < 0.5, "{front:?}");
    }

    #[test]
    fn a_train_finds_a_station_beyond_a_portal_and_stops_there() {
        let mut r = portal_railway();
        let station = Place {
            dim: 1,
            pos: [130, 64, 1],
        };
        r.add_station(station);
        let curves = Curves::default();
        r.ensure([(0, &curves), (1, &curves)].into_iter());
        let i = assemble(&mut r, &[[30, 64, 0]], [1.0, 0.0, 0.0]);
        let target = r.station_index(station).unwrap();
        assert!(r.navigate(i, &[target]));
        // 0.5 to the chunk line, 9 to the portal, none across it, 12 + 16 to the chunk line
        // beyond and 2.5 along to the middle of the station's track block.
        let nav = r.trains[i].train.nav.clone().unwrap();
        assert!((nav.distance - 40.0).abs() < 1e-6, "{}", nav.distance);
        let mut events = Vec::new();
        for _ in 0..2000 {
            r.tick(&mut events);
            if events.iter().any(|e| e.run == Run::Arrived) {
                break;
            }
        }
        let t = &r.trains[i].train;
        assert_eq!(t.at_station, Some(station));
        assert_eq!(t.points[0].dim(&r.net.graph), 1);
    }
}
