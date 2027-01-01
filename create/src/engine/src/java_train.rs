//! A train as Create for Java saves it (`Train.write`), out of the railway file
//! ([`crate::java_railway`]): where its wheels are on the graph, what it was doing and, for the glue
//! to read on, the structure of each carriage ([`crate::java_contraption`]).

use crate::bezier::Vec3;
use crate::graph::{NodeAt, Point as GraphPoint};
use crate::network::{Network, NodeKey, key_position};
use crate::schedule::{Runtime, State, TBD};
use crate::schematic::Nbt;
use crate::schematic_java::place;
use crate::trains::{Dimensional, Placed};
use std::collections::BTreeMap;

/// The keys of what only a carriage's structure and riders need, which a first look leaves out.
pub const CONTENTS: [&str; 7] = [
    "Entity",
    "Passengers",
    "items",
    "fluids",
    "Storage",
    "FluidStorage",
    "Schedule",
];

/// The most carriages a train is read with, and blocks between its bogeys.
const MOST_CARRIAGES: usize = 1 << 10;
const FARTHEST: i32 = 1 << 10;
/// How far out a wheel may be, the world's border and a bit.
const WORLD: f64 = 3.0e7 + 1024.0;
/// How near what Java says of a wheel must be to the track here, as where a wheel goes on over new
/// track (`TrainMigration.tryMigratingTo`).
const NEAR: f64 = 1.0 / 64.0;

/// `TrackNodeLocation`: its level's number in the file, twice its place, and the sixteenths it is
/// raised by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Node {
    pub level: i32,
    pub key: [i32; 3],
    raised: i32,
}

impl Node {
    fn read(tag: &Nbt) -> Option<Node> {
        let key = match tag.get("Pos") {
            Some(pos) => place(pos)?,
            None => place(tag)?,
        };
        let node = Node {
            level: int(tag, "D"),
            key,
            raised: int(tag, "YO"),
        };
        in_world(node.at()).then_some(node)
    }

    fn at(&self) -> Vec3 {
        let [x, y, z] = key_position(self.key);
        [x, y + f64::from(self.raised) / 16.0, z]
    }
}

/// A wheel (`TravellingPoint`, or `TrainMigration` of a train whose track is gone).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub nodes: [Node; 2],
    pub position: f64,
    /// Where it was, which only a migrating one says.
    at: Option<Vec3>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bogey {
    /// Its block.
    pub kind: String,
    /// `BogeyData`.
    pub data: Nbt,
    pub wheels: [Option<Point>; 2],
}

/// A carriage in one level (`DimensionalCarriageEntity`).
#[derive(Clone, Debug, PartialEq)]
pub struct Across {
    pub level: i32,
    /// The portal's node it crosses by there.
    pub pivot: Option<Vec3>,
    /// Its bogeys, or the wheels of its only one, a block over the track.
    ends: Option<[Vec3; 2]>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Carriage {
    pub bogeys: Vec<Bogey>,
    /// Blocks between its bogeys.
    pub spacing: i32,
    pub conductors: [bool; 2],
    pub across: Vec<Across>,
    /// `Contraption.writeNBT`, with what its storages hold now.
    pub structure: Option<Nbt>,
    /// The mobs on its seats, by the seat's number.
    pub passengers: Vec<(usize, Nbt)>,
    /// Ticks since its cargo last moved (`TicksSinceLastExchange`).
    pub idle: i32,
}

/// `Navigation`.
#[derive(Clone, Debug, PartialEq)]
pub struct Trip {
    /// Its station, by id.
    pub to: u128,
    pub distance: f64,
    pub started_at: f64,
    pub behind: bool,
    pub announce: bool,
    pub path: Vec<[Node; 2]>,
    pub waited: i32,
}

/// `ScheduleRuntime`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    /// `Schedule.write`.
    pub schedule: Option<Nbt>,
    current: i32,
    auto: bool,
    paused: bool,
    completed: bool,
    state: State,
    /// Of each column of conditions, how many are met and the ticks of the one it waits on.
    conditions: Vec<(usize, i32)>,
    counted: Option<i32>,
    transits: Vec<i32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Train {
    pub id: u128,
    pub owner: Option<u128>,
    /// A text component as JSON.
    pub name: String,
    /// `TrainIconType`: traditional, electric or modern.
    pub icon: u8,
    pub speed: f64,
    pub throttle: f64,
    pub fuel: i32,
    pub double_ended: bool,
    pub derailed: bool,
    /// It crashed, and has no track to go back to.
    pub crashed: bool,
    /// The station it stands at, by id.
    pub station: Option<u128>,
    pub carriages: Vec<Carriage>,
    /// Blocks between each carriage and the next.
    pub spacing: Vec<i32>,
    pub progress: Progress,
    pub trip: Option<Trip>,
}

impl Train {
    /// `Train.read`; why not for one that can't be.
    pub fn read(tag: &Nbt) -> Result<Train, &'static str> {
        let id = uuid(tag, "Id").ok_or("it has no id")?;
        let on_graph = tag.get("Graph").is_some();
        let carriages = list(tag, "Carriages");
        if carriages.is_empty() {
            return Err("it has no carriages");
        }
        if carriages.len() > MOST_CARRIAGES {
            return Err("it has too many carriages");
        }
        let carriages = carriages.iter().map(|c| carriage(c, on_graph));
        let mut carriages = carriages.collect::<Option<Vec<_>>>();
        let carriages = carriages.as_mut().ok_or("a carriage is damaged")?;
        let between = match tag.get("CarriageSpacing") {
            Some(Nbt::IntArray(v)) => v.clone(),
            _ => Vec::new(),
        };
        if between.len() + 1 < carriages.len() || !between.iter().all(apart) {
            return Err("its carriages' distances are damaged");
        }
        let migrating = list(tag, "MigratingPoints");
        if !on_graph {
            let points: Vec<_> = migrating.iter().map(migration).collect();
            let wheels = carriages.iter_mut().flat_map(|c| &mut c.bogeys);
            let wheels = wheels.flat_map(|b| &mut b.wheels);
            for (wheel, point) in wheels.zip(points) {
                *wheel = point;
            }
        }
        let derailed = flag(tag, "Derailed");
        // `crash` leaves it without a graph; lost track does too, but remembers where it was.
        let crashed = !on_graph && derailed && migrating.is_empty();
        let speed = number(tag.get("SpeedBeforeStall").or_else(|| tag.get("Speed")));
        let none = Nbt::Compound(BTreeMap::new());
        Ok(Train {
            id,
            owner: uuid(tag, "Owner"),
            name: text(tag, "Name").to_owned(),
            icon: match text(tag, "IconType").rsplit(':').next() {
                Some("electric") => 1,
                Some("modern") => 2,
                _ => 0,
            },
            speed: speed.unwrap_or(0.0).clamp(-FASTEST, FASTEST),
            throttle: number(tag.get("Throttle")).map_or(1.0, |t| t.clamp(0.0, 1.0)),
            fuel: int(tag, "Fuel").max(0),
            double_ended: flag(tag, "DoubleEnded"),
            derailed: derailed && (on_graph || crashed),
            crashed,
            station: uuid(tag, "Station").filter(|_| on_graph),
            spacing: between[..carriages.len() - 1].to_vec(),
            carriages: std::mem::take(carriages),
            progress: progress(tag.get("Runtime").unwrap_or(&none)),
            trip: (tag.get("Navigation").filter(|_| on_graph)).and_then(trip),
        })
    }

    /// Its wheels as a train here keeps them, `halves` being half of each bogey's wheel spacing and
    /// `level` the level of a number of the file's. None where one of them can't be told.
    pub fn placed(
        &self,
        halves: &[f64],
        level: impl Fn(i32) -> Option<usize>,
    ) -> Option<Vec<Placed>> {
        let mut placed = Vec::new();
        let mut halves = halves.iter();
        for c in &self.carriages {
            for (b, bogey) in c.bogeys.iter().enumerate() {
                let half = *halves.next()?;
                for (i, wheel) in bogey.wheels.iter().enumerate() {
                    let on = wheel.map(|w| w.nodes[0].level);
                    let stood = c.stood(b, half, on);
                    placed.push(match wheel {
                        Some(wheel) => wheel.placed(stood.map(|s| s.1[i]), &level)?,
                        None => {
                            let (on, [front, back]) = stood?;
                            let (dim, at) = (level(on)?, [front, back][i]);
                            // No track: nodes a block on and back, for the way it faces.
                            let near = |to: f64| {
                                let key = |i: usize| (at[i] + (front[i] - back[i]) * to) * 2.0;
                                let key = [0, 1, 2].map(|i| key(i).round() as i32);
                                NodeKey { dim, key }
                            };
                            Placed {
                                from: near(-1.0),
                                to: near(1.0),
                                position: 0.0,
                                at,
                            }
                        }
                    });
                }
            }
        }
        Some(placed)
    }

    /// The portals its carriages are in, for [`crate::trains::Train::presence`].
    pub fn presence(&self, level: impl Fn(i32) -> Option<usize>) -> Vec<Vec<Dimensional>> {
        let of = |c: &Carriage| {
            let across = c.across.iter().filter_map(|a| {
                let (dim, at) = (level(a.level)?, a.pivot?);
                Some(Dimensional::across(dim, Some(NodeAt { dim, at })))
            });
            across.collect()
        };
        self.carriages.iter().map(of).collect()
    }
}

/// Faster than any train goes, in blocks a tick.
const FASTEST: f64 = 16.0;

impl Carriage {
    /// Where the front and the back wheel of its bogey `b` stood by the carriage's own place, and in
    /// which level, `on` if it was there.
    fn stood(&self, b: usize, half: f64, on: Option<i32>) -> Option<(i32, [Vec3; 2])> {
        let here = self.across.iter().filter(|a| a.ends.is_some());
        let a = (here.clone().find(|a| Some(a.level) == on)).or(here.clone().next())?;
        let [front, back] = a.ends?.map(|[x, y, z]| [x, y - 1.0, z]);
        if self.bogeys.len() == 1 {
            return Some((a.level, [front, back]));
        }
        let way = unit(sub(front, back))?;
        let at = if b == 0 { front } else { back };
        let wheel = |to: f64| [0, 1, 2].map(|i| at[i] + way[i] * to);
        Some((a.level, [wheel(half), wheel(-half)]))
    }
}

impl Point {
    fn placed(&self, stood: Option<Vec3>, level: impl Fn(i32) -> Option<usize>) -> Option<Placed> {
        let [from, to] = self.nodes;
        let (a, b) = (from.at(), to.at());
        let along = || {
            if from.level != to.level {
                return Some(a);
            }
            let way = unit(sub(b, a))?;
            let at = [0, 1, 2].map(|i| a[i] + way[i] * self.position);
            // On a curve it isn't on the line.
            let off = |s: Vec3| length(sub(s, at));
            (self.position <= length(sub(b, a)) + NEAR && stood.is_none_or(|s| off(s) < 0.5))
                .then_some(at)
        };
        let at = self.at.or_else(along).or(stood).unwrap_or(a);
        let key = |n: Node| {
            let dim = level(n.level)?;
            Some(NodeKey { dim, key: n.key })
        };
        Some(Placed {
            from: key(from)?,
            to: key(to)?,
            position: self.position,
            at,
        })
    }
}

/// Whether the track there is now has a place for every one of the wheels `placed`, on one
/// railway.
pub fn fits(net: &Network, placed: &[Placed]) -> bool {
    let points: Option<Vec<GraphPoint>> = placed.iter().map(|p| p.on(net)).collect();
    points.is_some_and(|p| !p.is_empty() && net.graph.joins(&p))
}

impl Progress {
    /// As a train here goes on with a schedule of `columns` columns of conditions for each entry;
    /// `driving` while it is on its way.
    pub fn runtime(&self, columns: &[usize], driving: bool) -> Runtime {
        let mut r = Runtime::new();
        r.auto = self.auto;
        r.paused = self.paused;
        r.completed = self.completed;
        r.current = usize::try_from(self.current).unwrap_or(0);
        r.state = match self.state {
            State::InTransit if !driving => State::PreTransit,
            state => state,
        };
        r.predictions = vec![TBD; columns.len()];
        if self.transits.len() == columns.len() {
            r.predictions.clone_from(&self.transits);
        }
        if r.state == State::PostTransit {
            let n = columns.get(r.current).copied().unwrap_or(0);
            r.progress = vec![(0, 0); n];
            if self.conditions.len() == n {
                r.progress.clone_from(&self.conditions);
                r.counted = self.counted;
            }
        }
        r
    }

    /// It waits for its conductor to be told to go on.
    pub fn pause(&mut self) {
        self.paused = true;
    }
}

fn carriage(tag: &Nbt, on_graph: bool) -> Option<Carriage> {
    let bogeys = ["FirstBogey", "SecondBogey"].map(|key| tag.get(key));
    let [Some(_), _] = bogeys else { return None };
    let bogeys: Vec<_> = (bogeys.into_iter().flatten())
        .map(|b| bogey(b, on_graph))
        .collect();
    let spacing = int(tag, "Spacing");
    if !apart(&spacing) {
        return None;
    }
    let positions = list(tag, "EntityPositioning");
    let entity = tag.get("Entity");
    let structure = entity.and_then(|e| e.get("Contraption")).and_then(|c| {
        let Nbt::Compound(mut c) = c.clone() else {
            return None;
        };
        // The one storage of the carriage is written for each level it is in.
        let keys = ["items", "fluids", "Storage", "FluidStorage"];
        let full = positions
            .iter()
            .find(|p| keys.iter().any(|k| p.get(k).is_some()));
        for key in keys {
            let store = full.and_then(|p| p.get(key));
            c.extend(store.map(|store| (key.to_owned(), store.clone())));
        }
        Some(Nbt::Compound(c))
    });
    let mut passengers = Vec::new();
    if let Some(Nbt::Compound(all)) = tag.get("Passengers") {
        for (key, mob) in all {
            let seat = key.strip_prefix("Seat").and_then(|n| n.parse().ok());
            passengers.extend(seat.map(|seat| (seat, mob.clone())));
        }
    }
    Some(Carriage {
        bogeys,
        spacing,
        conductors: ["FrontConductor", "BackConductor"].map(|k| flag(tag, k)),
        across: positions.iter().take(MOST_LEVELS).map(across).collect(),
        structure,
        passengers,
        idle: (positions.first()).map_or(0, |p| int(p, "TicksSinceLastExchange").max(0)),
    })
}

/// The most levels a carriage is read in.
const MOST_LEVELS: usize = 16;

fn across(tag: &Nbt) -> Across {
    let vec = |v: &Nbt| {
        let axes = match v {
            Nbt::List(l) => l
                .iter()
                .map(|v| number(Some(v)))
                .collect::<Option<Vec<_>>>(),
            _ => None,
        };
        let at: Vec3 = axes?.try_into().ok()?;
        in_world(at).then_some(at)
    };
    let ends: Vec<_> = (list(tag, "RotationAnchors").iter())
        .filter_map(|a| vec(a.get("V")?))
        .collect();
    let pivot = tag.get("Pivot").and_then(Node::read);
    Across {
        level: int(tag, "Dim"),
        pivot: pivot.map(|p| p.at()),
        ends: ends.try_into().ok(),
    }
}

fn bogey(tag: &Nbt, on_graph: bool) -> Bogey {
    let mut wheels = [None; 2];
    if on_graph {
        for (wheel, tag) in wheels.iter_mut().zip(list(tag, "Points")) {
            *wheel = point(tag);
        }
    }
    Bogey {
        kind: text(tag, "Type").to_owned(),
        data: (tag.get("BogeyData").cloned()).unwrap_or(Nbt::Compound(BTreeMap::new())),
        wheels,
    }
}

fn point(tag: &Nbt) -> Option<Point> {
    Some(Point {
        nodes: nodes(tag)?,
        position: number(tag.get("Position")).filter(|p| (0.0..=WORLD).contains(p))?,
        at: None,
    })
}

/// `TrainMigration.read`.
fn migration(tag: &Nbt) -> Option<Point> {
    let fallback = tag.get("Fallback").map(Nbt::doubles3);
    Some(Point {
        at: Some(fallback.filter(|at| in_world(*at))?),
        ..point(tag)?
    })
}

fn nodes(tag: &Nbt) -> Option<[Node; 2]> {
    let nodes: Option<Vec<_>> = list(tag, "Nodes").iter().take(3).map(Node::read).collect();
    nodes?.try_into().ok()
}

fn trip(tag: &Nbt) -> Option<Trip> {
    Some(Trip {
        to: uuid(tag, "Destination")?,
        distance: number(tag.get("DistanceToDestination"))?,
        started_at: number(tag.get("DistanceStartedAt"))?,
        behind: flag(tag, "BehindTrain"),
        announce: flag(tag, "AnnounceArrival"),
        path: list(tag, "Path").iter().map(nodes).collect::<Option<_>>()?,
        waited: int(tag, "TicksWaitingForSignal").max(0),
    })
}

fn progress(tag: &Nbt) -> Progress {
    let ints = |key: &str| match tag.get(key) {
        Some(Nbt::IntArray(v)) => v.as_slice(),
        _ => &[],
    };
    let contexts = list(tag, "ConditionContext");
    let done = ints("ConditionProgress").iter().enumerate();
    Progress {
        schedule: tag.get("Schedule").cloned(),
        current: int(tag, "CurrentEntry"),
        auto: flag(tag, "AutoSchedule"),
        paused: flag(tag, "Paused"),
        completed: flag(tag, "Completed"),
        state: match text(tag, "State") {
            s if s.eq_ignore_ascii_case("IN_TRANSIT") => State::InTransit,
            s if s.eq_ignore_ascii_case("POST_TRANSIT") => State::PostTransit,
            _ => State::PreTransit,
        },
        conditions: done
            .map(|(i, done)| {
                let time = contexts.get(i).map_or(0, |c| int(c, "Time"));
                (usize::try_from(*done).unwrap_or(0), time.max(0))
            })
            .collect(),
        counted: (contexts.first()).and_then(|c| c.get("CurrentDisplay")?.int()),
        transits: ints("TransitTimes").to_vec(),
    }
}

fn apart(blocks: &i32) -> bool {
    (0..=FARTHEST).contains(blocks)
}

fn in_world(at: Vec3) -> bool {
    at.iter().all(|v| v.abs() <= WORLD)
}

fn list<'a>(tag: &'a Nbt, key: &str) -> &'a [Nbt] {
    match tag.get(key) {
        Some(Nbt::List(l)) if matches!(l.first(), Some(Nbt::Compound(_))) => l,
        _ => &[],
    }
}

fn int(tag: &Nbt, key: &str) -> i32 {
    tag.get(key).and_then(Nbt::int).unwrap_or(0)
}

fn flag(tag: &Nbt, key: &str) -> bool {
    int(tag, key) != 0
}

fn text<'a>(tag: &'a Nbt, key: &str) -> &'a str {
    tag.get(key).and_then(Nbt::text).unwrap_or_default()
}

fn number(tag: Option<&Nbt>) -> Option<f64> {
    match tag? {
        Nbt::Double(bits) => Some(f64::from_bits(*bits)).filter(|v| v.is_finite()),
        _ => None,
    }
}

fn uuid(tag: &Nbt, key: &str) -> Option<u128> {
    let Some(Nbt::IntArray(v)) = tag.get(key) else {
        return None;
    };
    let &[a, b, c, d] = v.as_slice() else {
        return None;
    };
    let id = [a, b, c, d].map(|v| u128::from(v as u32));
    Some(id[0] << 96 | id[1] << 64 | id[2] << 32 | id[3]).filter(|id| *id != 0)
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn length(a: Vec3) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

fn unit(a: Vec3) -> Option<Vec3> {
    let l = length(a);
    (l > 1.0e-4).then(|| a.map(|v| v / l))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::track_curves::Curves;
    use crate::trains::test_support::{assemble, l_curves, l_shape, portal_railway, straight};
    use crate::trains::{Railway, Train as Ours};

    fn ints(v: &[i32]) -> Nbt {
        Nbt::IntArray(v.to_vec())
    }

    fn double(v: f64) -> Nbt {
        Nbt::Double(v.to_bits())
    }

    fn vec(at: Vec3) -> Nbt {
        Nbt::List(at.map(double).to_vec())
    }

    fn byte(v: bool) -> Nbt {
        Nbt::Byte(i8::from(v))
    }

    fn node(n: NodeKey) -> Nbt {
        Nbt::compound([("Pos", ints(&n.key)), ("D", Nbt::Int(n.dim as i32))])
    }

    /// `ours` as `Train.write` has it, each level by its own number.
    fn written(ours: &Ours, more: &[(&str, Nbt)]) -> Nbt {
        let wheel = |p: &Placed| {
            Nbt::compound([
                ("Nodes", Nbt::List(vec![node(p.from), node(p.to)])),
                ("Position", double(p.position)),
                ("UpsideDown", byte(false)),
            ])
        };
        let bogey = |b: usize| {
            let points = ours.placed[2 * b..2 * b + 2].iter().map(wheel).collect();
            Nbt::compound([
                ("Type", Nbt::String("create:small_bogey".into())),
                ("Points", Nbt::List(points)),
            ])
        };
        let carriage = |(c, shape): (usize, &crate::trains::CarriageShape)| {
            let across = ours.presence[c].iter().map(|d| {
                let ends = d
                    .rotation_anchors
                    .map(|a| Nbt::compound([("V", vec(a.unwrap()))]));
                let mut all = vec![
                    ("RotationAnchors", Nbt::List(ends.to_vec())),
                    ("PositionAnchor", vec(d.position_anchor.unwrap())),
                    ("Dim", Nbt::Int(d.dim as i32)),
                ];
                all.extend(d.pivot.map(|p| {
                    let key = p.at.map(|v| (v * 2.0) as i32);
                    ("Pivot", Nbt::compound([("Pos", ints(&key))]))
                }));
                Nbt::compound(all)
            });
            let mut all = vec![
                ("FirstBogey", bogey(shape.first)),
                ("Spacing", Nbt::Int(shape.bogey_spacing)),
                ("EntityPositioning", Nbt::List(across.collect())),
            ];
            all.extend(shape.two.then(|| ("SecondBogey", bogey(shape.first + 1))));
            Nbt::compound(all)
        };
        let carriages = ours.carriages.iter().enumerate().map(carriage);
        let mut all = vec![
            ("Id", ints(&[0, 0, 0, 9])),
            ("Graph", ints(&[1, 2, 3, 4])),
            ("Carriages", Nbt::List(carriages.collect())),
            ("CarriageSpacing", ints(&ours.spacing)),
            ("Throttle", double(1.0)),
        ];
        all.extend_from_slice(more);
        Nbt::compound(all)
    }

    fn read(tag: &Nbt) -> Train {
        Train::read(tag).unwrap()
    }

    fn placed(train: &Train) -> Vec<Placed> {
        let bogeys = train.carriages.iter().map(|c| c.bogeys.len()).sum();
        let level = |n: i32| usize::try_from(n).ok();
        train.placed(&vec![1.0; bogeys], level).unwrap()
    }

    fn same(a: &[Placed], b: &[Placed]) {
        assert_eq!(a.len(), b.len());
        for (a, b) in a.iter().zip(b) {
            assert_eq!((a.from, a.to, a.position), (b.from, b.to, b.position));
            assert!(length(sub(a.at, b.at)) < 0.05, "{a:?} {b:?}");
        }
    }

    /// A train of each kind, its wheels as the railway keeps them.
    fn trains() -> Vec<(Railway, Ours)> {
        let mut all = Vec::new();
        let mut line = straight(60);
        line.ensure([(0, &Curves::default())].into_iter());
        let i = assemble(&mut line, &[[40, 64, 0], [33, 64, 0]], [1.0, 0.0, 0.0]);
        all.push((line, i, 0.0));
        let mut bend = l_shape();
        bend.ensure([(0, &l_curves())].into_iter());
        let i = assemble(&mut bend, &[[-4, 64, 0], [-9, 64, 0]], [1.0, 0.0, 0.0]);
        all.push((bend, i, 9.0));
        let mut portal = portal_railway();
        let i = assemble(&mut portal, &[[36, 64, 0]], [1.0, 0.0, 0.0]);
        all.push((portal, i, 4.5));
        let drive = |(mut r, i, far): (Railway, usize, f64)| {
            let mut gone = 0.0;
            r.trains[i].train.manage(&r.net.graph);
            while gone < far {
                r.trains[i].train.speed = 0.5;
                r.tick(&mut Vec::new());
                gone += 0.5;
            }
            r.trains[i].train.remember(&r.net);
            let train = r.trains[i].train.clone();
            (r, train)
        };
        all.into_iter().map(drive).collect()
    }

    #[test]
    fn a_train_s_wheels_are_where_they_were_on_straight_track_a_curve_and_across_a_portal() {
        for (r, ours) in trains() {
            let theirs = read(&written(&ours, &[]));
            let wheels = placed(&theirs);
            same(&wheels, &ours.placed);
            assert!(fits(&r.net, &wheels));
            let pivots = |p: &[Vec<Dimensional>]| {
                let all = p
                    .iter()
                    .flatten()
                    .filter_map(|d| d.pivot.map(|p| (d.dim, p.at)));
                all.collect::<Vec<_>>()
            };
            let level = |n: i32| usize::try_from(n).ok();
            assert_eq!(pivots(&theirs.presence(level)), pivots(&ours.presence));
        }
        let (r, ours) = trains().pop().unwrap();
        assert_eq!(ours.presence[0].len(), 2, "across the portal");
        let mut gone = placed(&read(&written(&ours, &[])));
        gone[0].from.key = [9000, 128, 1];
        gone[0].at = [4500.0, 64.0, 0.5];
        assert!(!fits(&r.net, &gone));
    }

    #[test]
    fn a_train_off_the_track_is_where_its_carriages_were() {
        for (_, ours) in trains().into_iter().take(2) {
            let off = |more: &[(&str, Nbt)]| {
                let Nbt::Compound(mut tag) = written(&ours, more) else {
                    panic!()
                };
                tag.remove("Graph");
                read(&Nbt::Compound(tag))
            };
            let crashed = off(&[("Derailed", byte(true))]);
            assert!(crashed.derailed && crashed.crashed);
            for (a, b) in placed(&crashed).iter().zip(&ours.placed) {
                assert!(length(sub(a.at, b.at)) < 0.25, "{a:?} {b:?}");
                assert!(length(sub(a.at, key_position(a.to.key))) < 2.5, "{a:?}");
            }
            // One whose track was broken under it says where each wheel was.
            let was = ours.placed.iter().map(|p| {
                Nbt::compound([
                    ("Fallback", vec(p.at)),
                    ("Position", double(p.position)),
                    ("Nodes", Nbt::List(vec![node(p.from), node(p.to)])),
                ])
            });
            let was = ("MigratingPoints", Nbt::List(was.collect()));
            let lost = off(&[("Derailed", byte(true)), was]);
            assert!(!lost.derailed && !lost.crashed);
            assert_eq!(placed(&lost), ours.placed);
        }
    }

    #[test]
    fn a_wait_goes_on_where_it_was() {
        let (_, ours) = trains().remove(0);
        let time = |t| Nbt::compound([("Time", Nbt::Int(t))]);
        let runtime = |state: &str| {
            Nbt::compound([
                ("CurrentEntry", Nbt::Int(1)),
                ("Paused", byte(true)),
                ("AutoSchedule", byte(true)),
                ("State", Nbt::String(state.into())),
                ("ConditionProgress", ints(&[0, 1])),
                ("ConditionContext", Nbt::List(vec![time(40), time(7)])),
                ("TransitTimes", ints(&[300, -1])),
            ])
        };
        let of = |state| read(&written(&ours, &[("Runtime", runtime(state))])).progress;
        let waits = of("POST_TRANSIT").runtime(&[1, 2], false);
        assert_eq!((waits.current, waits.state), (1, State::PostTransit));
        assert!(waits.paused && waits.auto && !waits.completed);
        assert_eq!(waits.progress, [(0, 40), (1, 7)]);
        assert_eq!(waits.predictions, [300, TBD]);
        let other = of("POST_TRANSIT").runtime(&[1, 1, 3], false);
        assert_eq!(other.progress, [(0, 0)], "its entry has other conditions");
        assert_eq!(other.predictions, [TBD; 3]);
        assert_eq!(
            of("IN_TRANSIT").runtime(&[1, 2], true).state,
            State::InTransit
        );
        assert_eq!(
            of("IN_TRANSIT").runtime(&[1, 2], false).state,
            State::PreTransit
        );
    }

    #[test]
    fn what_a_train_was_doing_is_read() {
        let (_, ours) = trains().remove(0);
        let way = [ours.placed[0].from, ours.placed[0].to].map(node);
        let trip = Nbt::compound([
            ("Destination", ints(&[0, 0, 0, 5])),
            ("DistanceToDestination", double(12.5)),
            ("DistanceStartedAt", double(90.0)),
            ("BehindTrain", byte(true)),
            ("AnnounceArrival", byte(true)),
            (
                "Path",
                Nbt::List(vec![Nbt::compound([("Nodes", Nbt::List(way.to_vec()))])]),
            ),
            ("TicksWaitingForSignal", Nbt::Int(33)),
        ]);
        let train = read(&written(
            &ours,
            &[
                ("Owner", ints(&[0, 0, 0, 6])),
                ("Name", Nbt::String("\"Express\"".into())),
                ("IconType", Nbt::String("create:modern".into())),
                ("Speed", double(0.0)),
                ("SpeedBeforeStall", double(-0.4)),
                ("Throttle", double(0.5)),
                ("Fuel", Nbt::Int(700)),
                ("DoubleEnded", byte(true)),
                ("Derailed", byte(true)),
                ("Station", ints(&[0, 0, 0, 7])),
                ("Navigation", trip),
            ],
        ));
        assert_eq!(
            (train.id, train.owner, train.station),
            (9, Some(6), Some(7))
        );
        assert_eq!((train.name.as_str(), train.icon), ("\"Express\"", 2));
        assert_eq!((train.speed, train.throttle, train.fuel), (-0.4, 0.5, 700));
        assert!(train.double_ended && train.derailed && !train.crashed);
        let trip = train.trip.unwrap();
        assert_eq!((trip.to, trip.distance, trip.started_at), (5, 12.5, 90.0));
        assert_eq!((trip.behind, trip.announce, trip.waited), (true, true, 33));
        assert_eq!(trip.path[0][1].key, ours.placed[0].to.key);
    }

    #[test]
    fn a_carriage_has_its_storage_once_and_who_sits_where() {
        let (_, ours) = trains().pop().unwrap();
        let Nbt::Compound(mut tag) = written(&ours, &[]) else {
            panic!()
        };
        let Some(Nbt::List(carriages)) = tag.get_mut("Carriages") else {
            panic!()
        };
        let Nbt::Compound(car) = &mut carriages[0] else {
            panic!()
        };
        let Some(Nbt::List(across)) = car.get_mut("EntityPositioning") else {
            panic!()
        };
        let stored = Nbt::List(vec![Nbt::compound([("pos", ints(&[1, 2, 3]))])]);
        for a in across {
            let Nbt::Compound(a) = a else { panic!() };
            a.insert("items".into(), stored.clone());
            a.insert("TicksSinceLastExchange".into(), Nbt::Int(50));
        }
        let inner = Nbt::compound([("Type", Nbt::String("create:carriage".into()))]);
        car.insert("Entity".into(), Nbt::compound([("Contraption", inner)]));
        let cow = Nbt::compound([("id", Nbt::String("minecraft:cow".into()))]);
        let seats = [("Seat2", cow.clone()), ("Chair", cow.clone())];
        car.insert("Passengers".into(), Nbt::compound(seats));
        let train = read(&Nbt::Compound(tag));
        let car = &train.carriages[0];
        assert_eq!(car.structure.as_ref().unwrap().get("items"), Some(&stored));
        assert_eq!((&car.passengers[..], car.idle), (&[(2, cow)][..], 50));
    }

    #[test]
    fn a_damaged_train_is_refused_or_read_and_never_panics() {
        fn bend(tag: &Nbt, to: &Nbt, all: &mut Vec<Nbt>) {
            all.push(to.clone());
            match tag {
                Nbt::Compound(c) => {
                    for (key, value) in c {
                        let mut each = Vec::new();
                        bend(value, to, &mut each);
                        all.extend(each.into_iter().map(|value| {
                            let mut c = c.clone();
                            c.insert(key.clone(), value);
                            Nbt::Compound(c)
                        }));
                        let mut without = c.clone();
                        without.remove(key);
                        all.push(Nbt::Compound(without));
                    }
                }
                Nbt::List(l) => {
                    for (i, value) in l.iter().enumerate() {
                        let mut each = Vec::new();
                        bend(value, to, &mut each);
                        all.extend(each.into_iter().map(|value| {
                            let mut l = l.clone();
                            l[i] = value;
                            Nbt::List(l)
                        }));
                    }
                }
                _ => {}
            }
        }
        let apart_enough = |blocks: &i32| (0..=1024).contains(blocks);
        for (r, ours) in trains() {
            let whole = written(&ours, &[("Speed", double(0.2)), ("Derailed", byte(false))]);
            let odd = [
                double(f64::NAN),
                double(f64::INFINITY),
                double(-1.0e300),
                Nbt::Int(i32::MIN),
                Nbt::Int(i32::MAX),
                ints(&[i32::MIN; 3]),
                ints(&[i32::MAX; 4]),
                ints(&[]),
                Nbt::List(Vec::new()),
                Nbt::String("?".into()),
                Nbt::compound([]),
            ];
            let (mut refused, mut kept) = (0, 0);
            for to in &odd {
                let mut all = Vec::new();
                bend(&whole, to, &mut all);
                for tag in &all {
                    let Ok(train) = Train::read(tag) else {
                        refused += 1;
                        continue;
                    };
                    assert!(train.speed.abs() <= FASTEST && (0.0..=1.0).contains(&train.throttle));
                    let between = train.carriages.iter().map(|c| &c.spacing);
                    assert!(between.chain(&train.spacing).all(apart_enough));
                    let bogeys = train.carriages.iter().map(|c| c.bogeys.len()).sum();
                    let level = |n: i32| usize::try_from(n).ok().filter(|n| *n < 2);
                    let wheels = train.placed(&vec![1.0; bogeys], level);
                    if let Some(wheels) = wheels {
                        kept += 1;
                        assert_eq!(wheels.len(), 2 * bogeys);
                        assert!(wheels.iter().all(|w| w.at.iter().all(|v| v.is_finite())));
                        let _ = fits(&r.net, &wheels);
                    }
                    let _ = train.progress.runtime(&[1], true);
                }
            }
            assert!(refused > 20 && kept > 20, "{refused} {kept}");
        }
    }
}
