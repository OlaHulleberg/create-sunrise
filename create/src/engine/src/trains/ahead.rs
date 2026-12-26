//! The track a train has before it, for its clients to follow while the server's messages are held up.
//!
//! Create's client has the whole railway graph (`TrackGraphSync`) and moves its trains along it
//! (`CarriageSyncData.approach`), so they stay on their track whatever comes. Here a client is told only
//! of the track from a train's rear end to as far as it may run in the next seconds, and only where that
//! isn't straight on, with the stop it makes there.

use super::carriage::WHEEL_SPACING;
use super::drawn::Stance;
use super::geometry::{add, distance, length, mid, scale, sub, unit};
use super::motion::{MOTION_UPDATE_TICKS, Pose, yaw_pitch};
use super::navigation::{Control, follow};
use super::train::{Pace, SHORT_OF_SIGNAL, TrainOnTrack};
use crate::bezier::Vec3;
use crate::graph::{Graph, Point};
use crate::network::Network;
use std::sync::Arc;

/// The channel the way ahead is sent on, server to client.
pub const WAY_CHANNEL: &str = "create:train_way";

/// How many ticks of the way ahead a client has at least: a train brakes for 93 from its top speed, so
/// a stop is known before.
const KNOWN: f64 = 110.0;

/// How many it is sent, for a while to pass until the next.
const SENT: f64 = 200.0;

/// How often a train's way is looked at.
pub const WAY_TICKS: u64 = 5;

/// How far the line of a way may be off its track.
const OFF_TRACK: f64 = 0.02;

/// How far from its way a bogey may be and still be on it.
const BESIDE: f64 = 1.5;

/// The most points a way has. The sharpest curve takes 1.8 a block, so they reach 284 blocks from the
/// rear wheel of a train of at most 128: past [`KNOWN`] at its top speed.
const MAX_POINTS: usize = 512;

/// The ticks in which a bogey comes from its own speed to its train's: along a slope or a curve each has
/// its own, and a message that is only a little late must not be seen.
const EVENED: f64 = 4.0;

/// How many ticks a client's clock may be ahead of the messages without a stall.
const AHEAD: f64 = 2.0;

/// What is at the end of a way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// Nothing known: the train goes no farther until its next message.
    Unknown,
    /// The train brakes for a station or a red signal and stops there.
    Stop,
    /// A portal, which it runs on through.
    Portal,
}

/// The edges from a train's rear wheel to the end of its way, the way it moves, with where on the
/// first and on the last it starts and ends.
#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    edges: Vec<usize>,
    from: f64,
    to: f64,
    end: End,
    behind: bool,
}

impl Route {
    /// Whether a client that was sent `self` knows `now`.
    fn holds(&self, now: &Route) -> bool {
        let near = |a: f64, b: f64| (a - b).abs() < 0.5;
        (0..self.edges.len()).any(|i| {
            let ahead = &self.edges[i..];
            ahead.starts_with(&now.edges)
                && if ahead.len() > now.edges.len() {
                    now.end == End::Unknown
                } else if now.end == self.end && near(now.to, self.to) {
                    true
                } else {
                    now.end == End::Unknown && now.to < self.to
                }
        })
    }

    /// The level it is in.
    pub fn dim(&self, g: &Graph) -> usize {
        g.dims[g.edges[self.edges[0]].from]
    }

    /// Its line.
    fn points(&self, g: &Graph) -> Vec<Vec3> {
        let last = self.edges.len() - 1;
        let mut line = Vec::new();
        for (i, &e) in self.edges.iter().enumerate() {
            let length = g.length(e);
            let from = if i == 0 { self.from } else { 0.0 };
            let to = if i == last { self.to } else { length };
            let n = if g.edges[e].turn.is_some() {
                (((to - from) * 2.0).ceil() as usize).max(1)
            } else {
                1
            };
            for k in usize::from(i > 0)..=n {
                let at = from + (to - from) * k as f64 / n as f64;
                line.push(g.position(e, if length > 0.0 { at / length } else { 0.0 }));
            }
        }
        thinned(line)
    }
}

/// `line` without the points it is no more than [`OFF_TRACK`] off without.
fn thinned(mut line: Vec<Vec3>) -> Vec<Vec3> {
    let mut keep = vec![false; line.len()];
    (keep[0], keep[line.len() - 1]) = (true, true);
    let mut parts = vec![(0, line.len() - 1)];
    while let Some((a, b)) = parts.pop() {
        let off = |k: usize| beside(line[a], line[b], line[k]).0;
        let Some(most) = (a + 1..b).max_by(|&i, &k| off(i).total_cmp(&off(k))) else {
            continue;
        };
        if off(most) > OFF_TRACK {
            keep[most] = true;
            parts.extend([(a, most), (most, b)]);
        }
    }
    let mut kept = keep.into_iter();
    line.retain(|_| kept.next().unwrap_or(true));
    line
}

/// How far `p` is from the line between `a` and `b`, and how far along that it is nearest.
pub(super) fn beside(a: Vec3, b: Vec3, p: Vec3) -> (f64, f64) {
    let long = distance(a, b);
    let way = unit(sub(b, a));
    let d = sub(p, a);
    let along = (0..3).map(|i| d[i] * way[i]).sum::<f64>().clamp(0.0, long);
    (distance(p, add(a, scale(way, along))), along)
}

/// What clients were told of a train's way.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct WaySent {
    route: Option<Route>,
    /// They may have one, `route` or an older.
    any: bool,
}

impl WaySent {
    /// The graph was built anew, and a route's edges are others'.
    pub fn forget(&mut self) {
        self.route = None;
    }
}

impl TrainOnTrack {
    /// Its way for the next `ticks`. None while it stands, or is in no one level.
    fn route(&self, g: &Graph, ticks: f64) -> Option<Route> {
        let t = &self.train;
        let speed = t.shown_speed();
        if speed == 0.0 || !t.bound {
            return None;
        }
        let behind = speed < 0.0;
        let wheels: Vec<Point> = if behind {
            t.points.iter().map(|p| p.flipped(g)).collect()
        } else {
            t.points.iter().rev().copied().collect()
        };
        let (rear, lead) = (wheels.first()?, wheels.last()?);
        let mut edges = vec![rear.edge];
        let mut last = rear.edge;
        for w in &wheels {
            let mut tries = 0;
            while last != w.edge {
                let on = g.onward(last);
                tries += 1;
                if on.is_empty() || tries > 20 {
                    return None;
                }
                last = on[follow(g, w.edge, &on)];
                edges.push(last);
            }
        }
        if edges.iter().any(|&e| g.edges[e].interdimensional) {
            return None;
        }
        let mut left = speed.abs() * ticks;
        let mut end = End::Unknown;
        if let Some(nav) = &t.nav {
            // The signal was looked for before the train moved.
            let signal = nav.signal.map(|d| d - SHORT_OF_SIGNAL - speed.abs());
            let stop = signal.unwrap_or(nav.distance).max(0.0);
            if stop <= left {
                (left, end) = (stop, End::Stop);
            }
        }
        let mut path = t.nav.as_ref().map(|n| n.path.clone()).unwrap_or_default();
        let mut control = if t.nav.is_some() {
            Control::Path(&mut path)
        } else {
            Control::Steer(t.manual.map_or(0, |m| m.steer))
        };
        left += lead.position;
        while left > g.length(last) {
            let on = g.onward(last);
            let next = match on.len() {
                0 => None,
                1 => Some(on[0]),
                n => Some(on[control.select(g, last, &on, behind).min(n - 1)]),
            };
            let portal = next.is_some_and(|e| g.edges[e].interdimensional);
            let Some(next) = next.filter(|_| !portal) else {
                end = if portal { End::Portal } else { End::Unknown };
                left = g.length(last);
                break;
            };
            left -= g.length(last);
            last = next;
            edges.push(next);
        }
        Some(Route {
            edges,
            from: rear.position,
            to: left,
            end,
            behind,
        })
    }

    /// The way ahead clients must be told of now, if any: where the train is about to leave the
    /// straight line or to stop, and they don't know.
    pub fn way_due(&mut self, net: &Network) -> Option<(usize, Way)> {
        let g = &net.graph;
        let now = self.route(g, KNOWN)?;
        if self.way.route.as_ref().is_some_and(|r| r.holds(&now)) {
            return None;
        }
        let plain = |r: &Route| r.end == End::Unknown && r.points(g).len() == 2;
        let dim = now.dim(g);
        if plain(&now) {
            // Told of nothing they have it run on as its last message does.
            if !self.way.any {
                return None;
            }
            self.way = WaySent::default();
            return Some((dim, Way::none(self.id)));
        }
        self.way = WaySent {
            route: self.route(g, SENT),
            any: true,
        };
        Some((dim, self.way_told(net, dim)))
    }

    /// The way in level `dim` the clients there were last told of, or that there is none: for one who
    /// comes to it and may have an old one.
    pub fn way_told(&self, net: &Network, dim: usize) -> Way {
        let g = &net.graph;
        match self.way.route.as_ref().filter(|r| r.dim(g) == dim) {
            Some(r) => Way::new(self.id, r.behind, r.end, r.points(g)),
            None => Way::none(self.id),
        }
    }
}

/// A train's way as a client has it: a line along its track, from where its rear wheel was.
#[derive(Clone, Debug, PartialEq)]
pub struct Way {
    pub id: u32,
    /// The train runs along it with its back ahead.
    behind: bool,
    end: End,
    points: Vec<Vec3>,
    /// How far along each point is.
    along: Vec<f64>,
}

impl Way {
    fn new(id: u32, behind: bool, mut end: End, mut points: Vec<Vec3>) -> Way {
        if points.len() > MAX_POINTS {
            points.truncate(MAX_POINTS);
            end = End::Unknown;
        }
        let mut far = 0.0;
        let along = (0..points.len())
            .map(|i| {
                far += distance(points[i], points[i.saturating_sub(1)]);
                far
            })
            .collect();
        Way {
            id,
            behind,
            end,
            points,
            along,
        }
    }

    /// None: the train runs straight on.
    fn none(id: u32) -> Way {
        Way::new(id, false, End::Unknown, Vec::new())
    }

    pub fn is_none(&self) -> bool {
        self.points.len() < 2
    }

    /// The message: id, flags, the first point and the others from there.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = self.id.to_le_bytes().to_vec();
        out.push(u8::from(self.behind) + 2 * self.end as u8);
        let Some((first, rest)) = self.points.split_first() else {
            return out;
        };
        for v in first {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for p in rest {
            for v in sub(*p, *first) {
                out.extend_from_slice(&(v as f32).to_le_bytes());
            }
        }
        out
    }

    /// The way in a message, refused whole if it isn't one.
    pub fn decode(d: &[u8]) -> Option<Way> {
        let (id, d) = d.split_first_chunk::<4>()?;
        let (&flags, d) = d.split_first()?;
        let id = u32::from_le_bytes(*id);
        if d.is_empty() {
            return Some(Way::none(id));
        }
        let (first, rest) = d.split_first_chunk::<24>()?;
        let first: Vec3 =
            std::array::from_fn(|i| f64::from_le_bytes(std::array::from_fn(|k| first[8 * i + k])));
        let (rest, over) = rest.as_chunks::<12>();
        if !over.is_empty() || rest.len() >= MAX_POINTS {
            return None;
        }
        let mut points = vec![first];
        points.extend(rest.iter().map(|r| {
            let by = |i: usize| f32::from_le_bytes(std::array::from_fn(|k| r[4 * i + k]));
            add(first, std::array::from_fn(|i| f64::from(by(i))))
        }));
        let end = match flags / 2 {
            0 => End::Unknown,
            1 => End::Stop,
            2 => End::Portal,
            _ => return None,
        };
        // False for NaN too.
        let inside = points.iter().flatten().all(|v| v.abs() <= 3.2e7);
        inside.then(|| Way::new(id, flags % 2 == 1, end, points))
    }

    /// Where it is `s` along, straight on beyond its ends.
    fn at(&self, s: f64) -> Vec3 {
        let i = self.along.partition_point(|a| *a <= s);
        let i = i.clamp(1, self.points.len() - 1);
        let (a, b) = (self.points[i - 1], self.points[i]);
        add(a, scale(unit(sub(b, a)), s - self.along[i - 1]))
    }

    /// How far along `p` is for one who goes `toward`, if it is on the way or straight behind it.
    fn find(&self, p: Vec3, toward: Vec3) -> Option<f64> {
        let mut best = (BESIDE, None);
        for (i, w) in self.points.windows(2).enumerate() {
            let way = sub(w[1], w[0]);
            if (0..3).map(|k| way[k] * toward[k]).sum::<f64>() <= 0.0 {
                continue;
            }
            let (mut off, mut along) = beside(w[0], w[1], p);
            let behind = (0..3).map(|k| unit(way)[k] * (p[k] - w[0][k])).sum::<f64>();
            if i == 0 && behind < 0.0 {
                (off, along) = (distance(p, add(w[0], scale(unit(way), behind))), behind);
            }
            if off < best.0 - 1.0e-6 {
                best = (off, Some(self.along[i] + along));
            }
        }
        best.1
    }

    /// A bogey `s` along whose wheels are `spacing` apart: its anchor between its wheels, and its
    /// front.
    fn bogey(&self, s: f64, spacing: f64) -> (Vec3, Vec3) {
        let half = spacing / if self.behind { -2.0 } else { 2.0 };
        let (lead, trail) = (self.at(s + half), self.at(s - half));
        (mid(lead, trail), unit(sub(lead, trail)))
    }
}

/// What of a train is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Bogey(usize),
    /// A carriage, by its leading bogey and whether it stands on another.
    Carriage(usize, bool),
}

/// A client's train on its way: where its bogeys were on it, and how fast it ran, as its last message's
/// steps end.
#[derive(Clone, Debug)]
pub struct Course {
    way: Arc<Way>,
    heading: [i32; 2],
    speed: f64,
    /// The server's `trainAcceleration` ([`super::Pace`]).
    pace: Pace,
    /// Each bogey's place and what it runs faster than the train.
    bogeys: Vec<Option<(f64, f64)>>,
    /// Each bogey's wheel spacing ([`WHEEL_SPACING`] past its end).
    spacings: Vec<f64>,
    /// How far the train has to the end.
    left: f64,
}

impl Course {
    /// Of a train with its `bogeys` as its last message has them, each Create's own. None while it
    /// stands, or isn't on its way. It follows the way only from where the message's own steps end.
    pub fn new(way: &Arc<Way>, heading: [i32; 2], bogeys: &[Option<Pose>]) -> Option<Course> {
        Course::spaced(way, heading, bogeys, &[], Pace::default())
    }

    /// [`Course::new`] for bogeys whose wheels are `spacings[b]` apart ([`WHEEL_SPACING`] past its
    /// end), on a server whose trains have `pace`.
    pub fn spaced(
        way: &Arc<Way>,
        heading: [i32; 2],
        bogeys: &[Option<Pose>],
        spacings: &[f64],
        pace: Pace,
    ) -> Option<Course> {
        if way.is_none() {
            return None;
        }
        let step = |p: &Pose| p.steps[p.steps.len() - 1].by.map(f64::from);
        let speeds = || bogeys.iter().flatten().map(|p| length(step(p)));
        let speed = speeds().sum::<f64>() / speeds().count().max(1) as f64;
        if speed == 0.0 {
            return None;
        }
        let bogeys: Vec<Option<(f64, f64)>> = (bogeys.iter())
            .map(|p| {
                let p = p.as_ref()?;
                let at = way.find(p.told(Course::SINCE).at, step(p))?;
                Some((at, length(step(p)) - speed))
            })
            .collect();
        let spacing = |b: usize| spacings.get(b).copied().unwrap_or(WHEEL_SPACING);
        let (lead, first) = (bogeys.iter().enumerate())
            .filter_map(|(b, p)| Some((b, p.as_ref()?.0)))
            .reduce(|a, b| if b.1 > a.1 { b } else { a })?;
        let end = way.along.last()?;
        Some(Course {
            left: (end - first - spacing(lead) / 2.0).max(0.0),
            way: way.clone(),
            heading,
            speed,
            pace,
            bogeys,
            spacings: spacings.to_vec(),
        })
    }

    /// The ticks after a message for which a client repeats its last step: the steps are for
    /// [`MOTION_UPDATE_TICKS`], and its clock may be [`AHEAD`] ticks ahead with nothing held up.
    pub(super) const SINCE: f64 = MOTION_UPDATE_TICKS as f64 + AHEAD;

    /// How far it runs in `ticks`: on at its speed, and to a stop as `Train.tick` brakes.
    fn run(&self, ticks: f64) -> f64 {
        let on = self.speed * ticks;
        match self.way.end {
            End::Portal => on,
            End::Unknown => on.min(self.left),
            End::Stop => {
                let braking = self.pace.braking(self.speed).min(self.left);
                let before = self.left - braking;
                if on <= before {
                    return on;
                }
                // Evenly slower from there to the stop.
                let t = ticks - before / self.speed;
                let all = 2.0 * braking / self.speed;
                if t >= all {
                    return self.left;
                }
                before + self.speed * t * (1.0 - t / (2.0 * all))
            }
        }
    }

    /// `part`, `ticks` after [`Course::SINCE`].
    fn stance(&self, part: Part, ticks: f64) -> Option<Stance> {
        let run = self.run(ticks);
        let t = ticks.min(EVENED);
        let own = t * (1.0 - t / (2.0 * EVENED));
        let on = |b: usize| {
            let (at, faster) = (*self.bogeys.get(b)?)?;
            let spacing = self.spacings.get(b).copied().unwrap_or(WHEEL_SPACING);
            Some(self.way.bogey(at + (run + faster * own).max(0.0), spacing))
        };
        let (at, front) = match part {
            Part::Bogey(b) | Part::Carriage(b, false) => on(b)?,
            Part::Carriage(b, true) => {
                let (lead, trail) = (on(b)?.0, on(b + 1)?.0);
                (lead, unit(sub(lead, trail)))
            }
        };
        let (yaw, pitch) = yaw_pitch(front, self.heading);
        Some(Stance { at, yaw, pitch })
    }

    /// How far `part` goes and turns from [`Course::SINCE`] to `ticks` after the message.
    pub(super) fn moved(&self, part: Part, ticks: f64) -> Option<Stance> {
        let to = self.stance(part, ticks - Course::SINCE)?;
        Some(to.minus(&self.stance(part, 0.0)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::{Place, SignalType};
    use crate::track::TrackShape;
    use crate::track_curves::Curves;
    use crate::trains::test_support::{
        assemble, at, l_curves, l_shape, line, portal_railway, straight,
    };
    use crate::trains::train::Pace;
    use crate::trains::{Motion, Railway};
    use std::collections::HashMap;

    /// The ways a client is told of as train 0 runs to the station at `to`, by the tick.
    fn ways(r: &mut Railway, to: Place, ticks: u64) -> Vec<(u64, usize, Way)> {
        let to = r.station_index(to).unwrap();
        assert!(r.navigate(0, &[to]));
        let (mut events, mut out) = (Vec::new(), Vec::new());
        let mut turns = false;
        for tick in 1..=ticks {
            events.clear();
            r.tick(&mut events);
            let t = &mut r.trains[0];
            if events.iter().any(|e| t.due(&r.net, tick, e)) {
                let m = t.motion(&r.net, tick, false, 0);
                t.sent(tick, &m);
                let mut steps = m.bogeys.iter().flatten().flat_map(|b| b.pose.steps);
                turns = steps.any(|s| s.yaw != 0.0 || s.pitch != 0.0);
            }
            if tick % WAY_TICKS == 0 {
                let way = t.way_due(&r.net);
                let taken = way.as_ref().is_some_and(|(_, w)| w.is_none());
                assert!(!taken || !turns, "its last motion would turn it on and on");
                out.extend(way.map(|(dim, w)| (tick, dim, w)));
            }
        }
        out
    }

    fn front(r: &Railway) -> Vec3 {
        r.trains[0].train.points[0].at(&r.net.graph)
    }

    fn motion(r: &Railway) -> Motion {
        r.trains[0].motion(&r.net, 0, false, 0)
    }

    #[test]
    fn a_train_that_runs_straight_on_is_told_of_only_where_it_stops() {
        let mut r = straight(300);
        r.add_station(at([280, 64, 1]));
        r.ensure(std::iter::once((0, &Curves::default())));
        assemble(&mut r, &[[10, 64, 0]], [1.0, 0.0, 0.0]);
        let told = ways(&mut r, at([280, 64, 1]), 1500);
        assert_eq!(told.len(), 1, "{told:?}");
        let way = &told[0].2;
        assert_eq!((way.end, way.points.len()), (End::Stop, 2));
        let stop = way.points[1];
        assert!(distance(stop, front(&r)) < 0.6, "{stop:?} {:?}", front(&r));
    }

    #[test]
    fn a_way_ends_at_a_red_signal() {
        let mut r = straight(300);
        r.add_signal(at([100, 64, 1]), SignalType::Entry, true);
        r.add_station(at([280, 64, 1]));
        r.ensure(std::iter::once((0, &Curves::default())));
        assemble(&mut r, &[[10, 64, 0]], [1.0, 0.0, 0.0]);
        let told = ways(&mut r, at([280, 64, 1]), 1500);
        let way = &told.last().unwrap().2;
        assert_eq!(way.end, End::Stop);
        let stop = way.points[1];
        assert!(distance(stop, front(&r)) < 0.6, "{stop:?} {:?}", front(&r));
    }

    #[test]
    fn a_way_takes_the_turns_the_train_will() {
        for (to, south) in [([30, 64, 1], false), ([11, 64, 40], true)] {
            let mut r = l_shape();
            let mut t = HashMap::new();
            line(&mut t, [3, 64, 0], [1, 0, 0], 38, TrackShape::Xo);
            for (p, s) in t {
                r.set_track(at(p), s);
            }
            r.add_station(at(to));
            r.ensure(std::iter::once((0, &l_curves())));
            assemble(&mut r, &[[-30, 64, 0]], [1.0, 0.0, 0.0]);
            let told = ways(&mut r, at(to), 400);
            assert_eq!(told.iter().any(|(_, _, w)| w.points.len() > 2), south);
            let ends = told.last().unwrap().2.points.last().unwrap()[2];
            assert_eq!(ends > 30.0, south, "{told:?}");
        }
    }

    #[test]
    fn a_train_runs_on_through_a_portal_and_is_told_of_anew_beyond() {
        let mut r = portal_railway();
        let station = Place {
            dim: 1,
            pos: [130, 64, 1],
        };
        r.add_station(station);
        let curves = Curves::default();
        r.ensure([(0, &curves), (1, &curves)].into_iter());
        assemble(&mut r, &[[20, 64, 0]], [1.0, 0.0, 0.0]);
        let told = ways(&mut r, station, 1);
        assert!(told.is_empty());
        let m = motion(&r);
        let told = ways(&mut r, station, 400);
        let (_, dim, way) = &told[0];
        assert_eq!((*dim, way.end), (0, End::Portal));
        let poses: Vec<_> = m.bogeys.iter().map(|b| b.map(|b| b.pose)).collect();
        let course = Course::new(&Arc::new(way.clone()), m.heading, &poses).unwrap();
        let far = course.moved(Part::Bogey(0), 1000.0).unwrap().at[0];
        assert!(
            (far - course.speed * (1000.0 - Course::SINCE)).abs() < 1.0e-3,
            "{far}"
        );
        let (_, dim, way) = told.last().unwrap();
        assert_eq!((*dim, way.end), (1, End::Stop));
    }

    #[test]
    fn a_way_is_told_again_once_the_track_is_built_anew_and_taken_back_when_it_is_straight() {
        let mut r = l_shape();
        r.add_station(at([11, 64, 45]));
        r.ensure(std::iter::once((0, &l_curves())));
        assemble(&mut r, &[[-30, 64, 0]], [1.0, 0.0, 0.0]);
        let to = at([11, 64, 45]);
        let tick = (ways(&mut r, to, 100).last()).map(|w| w.0);
        assert!(tick.is_some());
        let t = &mut r.trains[0];
        assert!(t.way_due(&r.net).is_none(), "they know");
        t.way.forget();
        assert!(t.way_due(&r.net).is_some(), "they may not");
        // Beyond the turn, with nowhere to stop for long.
        for x in -34..-24 {
            let mut r = l_shape();
            line_south(&mut r);
            r.add_station(at([11, 64, 290]));
            r.ensure(std::iter::once((0, &l_curves())));
            assemble(&mut r, &[[x, 64, 0], [x - 5, 64, 0]], [1.0, 0.0, 0.0]);
            let told = ways(&mut r, at([11, 64, 290]), 260);
            let none = told.iter().position(|w| w.2.is_none());
            let after = &told[none.expect("taken back") + 1..];
            // And then told only of the stop, in time to brake for it.
            assert_eq!(after.len(), 1, "{told:?}");
            assert_eq!(after[0].2.end, End::Stop);
            let braking =
                Pace::default().top * Pace::default().top / (2.0 * Pace::default().acceleration);
            assert!(*after[0].2.along.last().unwrap() > braking, "{told:?}");
        }
    }

    fn line_south(r: &mut Railway) {
        let mut t = HashMap::new();
        line(&mut t, [10, 64, 51], [0, 0, 1], 250, TrackShape::Zo);
        for (p, s) in t {
            r.set_track(at(p), s);
        }
    }

    #[test]
    fn a_way_comes_as_it_was_sent_and_nothing_else_is_one() {
        let line = vec![
            [1.0e6, 64.0, 0.5],
            [1.0e6 + 8.0, 64.5, 0.5],
            [1.0e6 + 9.5, 66.0, 2.5],
        ];
        let way = Way::new(7, true, End::Stop, line);
        let sent = way.encode();
        assert_eq!(Way::decode(&sent), Some(way));
        assert_eq!(sent.len(), 5 + 24 + 2 * 12);
        let none = Way::decode(&Way::none(7).encode()).unwrap();
        assert!(none.is_none() && none.id == 7);
        for n in [0, 4, 6, 28, 30, sent.len() - 1] {
            assert_eq!(Way::decode(&sent[..n]), None, "{n}");
        }
        let with = |at: usize, v: &[u8]| {
            let mut d = sent.clone();
            d[at..at + v.len()].copy_from_slice(v);
            Way::decode(&d)
        };
        assert_eq!(with(4, &[6]), None);
        assert_eq!(with(5, &f64::NAN.to_le_bytes()), None);
        assert_eq!(with(29, &f32::INFINITY.to_le_bytes()), None);
        // One too long is cut, and refused from a server that doesn't.
        let long = Way::new(7, false, End::Stop, vec![[0.0; 3]; MAX_POINTS + 1]);
        assert_eq!((long.points.len(), long.end), (MAX_POINTS, End::Unknown));
        let mut sent = long.encode();
        assert_eq!(Way::decode(&sent), Some(long));
        sent.extend([0; 12]);
        assert_eq!(Way::decode(&sent), None);
    }

    #[test]
    fn a_train_off_its_way_or_standing_runs_as_its_message_has_it() {
        let way = Way::new(7, false, End::Unknown, vec![[0.0; 3], [50.0, 0.0, 0.0]]);
        let way = Arc::new(way);
        let pose = |at: Vec3, x: f32| {
            let mut p = Pose {
                at,
                ..Pose::default()
            };
            p.steps.iter_mut().for_each(|s| s.by[0] = x);
            [Some(p)]
        };
        let on = |p: [Option<Pose>; 1]| Course::new(&way, [1, 0], &p);
        assert!(on(pose([5.0, 0.0, 0.0], 1.0)).is_some());
        assert!(on(pose([-20.0, 0.0, 0.0], 1.0)).is_some(), "not there yet");
        assert!(on(pose([5.0, 0.0, 3.0], 1.0)).is_none(), "another track");
        assert!(on(pose([5.0, 0.0, 0.0], -1.0)).is_none(), "the other way");
        assert!(on(pose([5.0, 0.0, 0.0], 0.0)).is_none());
        // It knows of no more track than that.
        let moved = on(pose([5.0, 0.0, 0.0], 1.0))
            .unwrap()
            .moved(Part::Bogey(0), 100.0);
        assert!((moved.unwrap().at[0] - (44.0 - Course::SINCE)).abs() < 1.5);
    }

    #[test]
    fn a_course_stops_short_by_its_leading_bogey_s_own_half_spacing() {
        let way = Arc::new(Way::new(
            7,
            false,
            End::Unknown,
            vec![[0.0; 3], [50.0, 0.0, 0.0]],
        ));
        let mut p = Pose {
            at: [20.0, 0.0, 0.0],
            ..Pose::default()
        };
        p.steps.iter_mut().for_each(|s| s.by[0] = 1.0);
        let stock = Course::new(&way, [1, 0], &[Some(p)]).unwrap();
        let wide = Course::spaced(&way, [1, 0], &[Some(p)], &[5.0], Pace::default()).unwrap();
        assert!(
            (stock.left - wide.left - 1.5).abs() < 1.0e-9,
            "{} {}",
            stock.left,
            wide.left
        );
        // On the straight its anchor is where a stock bogey's would be, its run ends sooner.
        let far = |c: &Course| c.moved(Part::Bogey(0), 1000.0).unwrap().at[0];
        assert!((far(&stock) - far(&wide) - 1.5).abs() < 1.0e-6);
        let near = |c: &Course| c.moved(Part::Bogey(0), Course::SINCE + 2.0).unwrap().at[0];
        assert!((near(&stock) - near(&wide)).abs() < 1.0e-6);
    }

    #[test]
    fn a_bogey_runs_on_at_its_own_speed_and_comes_to_the_trains() {
        let way = Way::new(7, false, End::Unknown, vec![[0.0; 3], [90.0, 0.0, 0.0]]);
        let pose = |x: f64, by: f32| {
            let mut p = Pose {
                at: [x, 0.0, 0.0],
                ..Pose::default()
            };
            p.steps.iter_mut().for_each(|s| s.by[0] = by);
            Some(p)
        };
        let course = Course::new(&Arc::new(way), [1, 0], &[pose(20.0, 1.2), pose(10.0, 1.0)]);
        let course = course.unwrap();
        let step = |b: usize, n: f64| {
            let at = |n: f64| course.moved(Part::Bogey(b), Course::SINCE + n).unwrap().at[0];
            at(n) - at(n - 1.0)
        };
        for (b, own) in [(0, 1.2), (1, 1.0)] {
            assert!((step(b, 1.0) - own).abs() < 0.02, "{}", step(b, 1.0));
            assert!((step(b, EVENED + 1.0) - 1.1).abs() < 1.0e-6);
        }
    }
}
