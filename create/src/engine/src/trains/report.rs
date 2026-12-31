//! `/create trains` (`DumpRailwaysCommand.fillReport`): what the railway is, line by line, and the
//! UUIDs its commands name trains by.

use super::{Railway, TrainOnTrack};
use crate::bezier::Vec3;
use crate::graph::Graph;
use crate::schedule::State;

/// `DumpRailwaysCommand`'s colours.
pub const WHITE: u32 = 0xff_ffff;
pub const BLUE: u32 = 0xaa_c8e0;
pub const DARK_BLUE: u32 = 0x88_a5b7;
const DARKER_BLUE: u32 = 0x6b_8694;
const BRIGHT: u32 = 0xff_efef;
pub const ORANGE: u32 = 0xff_ad60;

/// The nearest networks and trains told of.
const NEAREST: usize = 5;

#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Text(String, u32),
    /// A train's first line: what comes before its name, the name (empty for none) and what
    /// comes after.
    Train(String, String, String, u32),
    /// The buttons that run `/c train tp` and `/c train remove` for the train of this key and name.
    Teleport(u128, String),
    Remove(u128, String),
}

/// `UUID.toString`.
pub fn uuid_text(id: u128) -> String {
    let h = format!("{id:032x}");
    [&h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..]].join("-")
}

/// `UUID.fromString`: five groups of hex digits, each cut to its length.
pub fn parse_uuid(text: &str) -> Option<u128> {
    let mut groups = text.split('-');
    let mut id = 0;
    for bits in [32, 16, 16, 16, 48] {
        let group = groups.next()?;
        if group.is_empty() || group.starts_with('+') || text.len() > 36 {
            return None;
        }
        let group = u128::from_str_radix(group, 16).ok()?;
        id = id << bits | group & ((1 << bits) - 1);
    }
    groups.next().is_none().then_some(id)
}

/// `Train.getPresentDimensions` with `getPositionInDimension` of each.
pub fn places(t: &TrainOnTrack) -> Vec<(usize, Option<Vec3>)> {
    let mut out: Vec<(usize, Option<Vec3>)> = Vec::new();
    for d in t.train.presence.iter().flatten() {
        match out.iter_mut().find(|p| p.0 == d.dim) {
            Some(p) => p.1 = p.1.or(d.position_anchor),
            None => out.push((d.dim, d.position_anchor)),
        }
    }
    out
}

fn distance(a: Vec3, b: Vec3) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum()
}

fn nearest(of: impl Iterator<Item = Vec3>, to: Vec3) -> f64 {
    of.map(|at| distance(at, to)).fold(f64::MAX, f64::min)
}

/// The start of a network's id. Create gives each `TrackGraph` a random one; here it comes from the
/// network's least node, so it stays as long as that does.
fn network_id(g: &Graph, nodes: &[usize]) -> String {
    let node = |&n: &usize| (g.dims[n], g.nodes[n].map(|v| (v * 2.0).round() as i64));
    let least = nodes.iter().map(node).min().unwrap_or_default();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for v in [least.0 as i64].into_iter().chain(least.1) {
        for b in v.to_le_bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
        }
    }
    format!("{:05x}", h >> 44)
}

/// `fillReport` for one at `at` in level `dim`; `owner` names a player on the server, `level` a
/// level.
pub fn report(
    r: &Railway,
    (dim, at): (usize, Vec3),
    owner: impl Fn(u128) -> Option<String>,
    level: impl Fn(usize) -> String,
) -> Vec<Line> {
    let mut out = Vec::new();
    let mut say = |text: String, colour| out.push(Line::Text(text, colour));
    let g = &r.net.graph;
    let of = r.net.graph.networks();
    let mut networks = vec![Vec::new(); of.iter().max().map_or(0, |n| *n as usize + 1)];
    for (node, n) in of.iter().enumerate() {
        networks[*n as usize].push(node);
    }
    say(String::new(), WHITE);
    say("-+------<< Train Summary: >>------+-".into(), WHITE);
    say(format!("Track Networks: {}", networks.len()), BLUE);
    say(format!("Signal Groups: {}", r.net.section_count()), BLUE);
    say(format!("Trains: {}", r.trains.len()), BLUE);
    say(String::new(), WHITE);

    if !networks.is_empty() {
        say("Nearest Graphs: ".into(), ORANGE);
        say(String::new(), WHITE);
        let far = |nodes: &Vec<usize>| {
            nearest(
                nodes
                    .iter()
                    .filter(|n| g.dims[**n] == dim)
                    .map(|n| g.nodes[*n]),
                at,
            )
        };
        let mut sorted: Vec<_> = networks.iter().enumerate().collect();
        sorted.sort_by(|a, b| far(a.1).total_cmp(&far(b.1)));
        for (n, nodes) in sorted.into_iter().take(NEAREST) {
            let on = |edge: usize| of[g.edges[edge].from] as usize == n;
            let id = network_id(g, nodes);
            say(format!("{id} with {} Nodes", nodes.len()), WHITE);
            let signals = r.net.signals.iter().filter(|s| on(s.at.edge)).count();
            if signals > 0 {
                say(format!(" -> {signals} Signals"), BLUE);
            }
            let stations = r.net.stations.iter().filter(|s| on(s.1.edge)).count();
            if stations > 0 {
                say(format!(" -> {stations} Stations"), BLUE);
            }
        }
        say(String::new(), WHITE);
        if networks.len() > NEAREST {
            say("[...]".into(), WHITE);
            say(String::new(), WHITE);
        }
    }

    if !r.trains.is_empty() {
        say("Nearest Trains: ".into(), ORANGE);
        say(String::new(), WHITE);
        let far = |t: &TrainOnTrack| {
            let here = t.train.presence.iter().flatten().filter(|d| d.dim == dim);
            nearest(here.filter_map(|d| d.position_anchor), at)
        };
        let mut sorted: Vec<_> = r.trains.iter().collect();
        sorted.sort_by(|a, b| far(a).total_cmp(&far(b)));
        for t in sorted.into_iter().take(NEAREST) {
            let network = |edge: usize| network_id(g, &networks[of[g.edges[edge].from] as usize]);
            train(r, t, network, &owner, &level, &mut out);
        }
        if r.trains.len() > NEAREST {
            out.push(Line::Text("[...]".into(), WHITE));
            out.push(Line::Text(String::new(), WHITE));
        }
    }
    out.push(Line::Text(
        "-+--------------------------------+-".into(),
        WHITE,
    ));
    out
}

fn train(
    r: &Railway,
    t: &TrainOnTrack,
    network: impl Fn(usize) -> String,
    owner: &impl Fn(u128) -> Option<String>,
    level: &impl Fn(usize) -> String,
    out: &mut Vec<Line>,
) {
    out.push(Line::Train(
        format!("┬{}: ", &uuid_text(t.key)[..5]),
        t.name.clone(),
        format!(", {} Wagons", t.cars.len()),
        BRIGHT,
    ));
    let mut say = |text: String, colour| out.push(Line::Text(text, colour));
    let station = |p| r.stations.get(p).map_or("", String::as_str);
    if t.train.derailed {
        say("├─Derailed".into(), ORANGE);
    } else if t.train.bound
        && let Some(p) = t.train.points.first()
    {
        say(format!("├─On Track: {}", network(p.edge)), BLUE);
    }
    if let Some(name) = t.train.status.owner.and_then(owner) {
        say(format!("├─Owned by {name}"), BLUE);
    }
    if let Some(at) = t.train.current_station() {
        say(format!("├─Waiting at: {}", station(&at)), BLUE);
    } else if let Some(nav) = &t.train.nav {
        let to = nav.gone.as_deref().unwrap_or_else(|| station(&nav.station));
        let far = nav.distance.floor();
        say(format!("├─Travelling to {to} ({far}m away)"), DARK_BLUE);
    }
    if t.schedule.is_some() {
        let (state, colour) = match t.runtime.state {
            _ if t.runtime.paused => ("Paused", DARK_BLUE),
            State::PreTransit => ("PRE TRANSIT", BLUE),
            State::InTransit => ("IN TRANSIT", BLUE),
            State::PostTransit => ("POST TRANSIT", BLUE),
        };
        let entry = t.runtime.current;
        say(format!("├─Schedule, Entry {entry}, {state}"), colour);
    } else {
        say("├─Idle, No Schedule".into(), DARK_BLUE);
    }
    let places = places(t);
    if places.len() > 1 {
        say("├─Travelling between Dimensions:".into(), DARKER_BLUE);
    }
    for (dim, at) in places {
        if let Some([x, y, z]) = at.map(|at| at.map(|v| v.floor() as i32)) {
            let level = level(dim);
            say(format!("├─In {level} near [{x}, {y}, {z}]"), DARKER_BLUE);
        }
    }
    out.push(Line::Teleport(t.key, t.name.clone()));
    out.push(Line::Remove(t.key, t.name.clone()));
    out.push(Line::Text(String::new(), WHITE));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::SignalType;
    use crate::track_curves::Curves;
    use crate::trains::test_support::{assemble, at, straight};
    use crate::trains::{Event, SignalState};

    #[test]
    fn a_uuid_is_read_as_java_does() {
        let id = 0x0012_3456_7890_abcd_ef01_2345_6789_abcd;
        assert_eq!(uuid_text(id), "00123456-7890-abcd-ef01-23456789abcd");
        assert_eq!(parse_uuid(&uuid_text(id)), Some(id));
        assert_eq!(
            parse_uuid("1-2-3-4-5").map(uuid_text).as_deref(),
            Some("00000001-0002-0003-0004-000000000005")
        );
        assert_eq!(parse_uuid("1-52-3-4-5"), parse_uuid("1-70052-3-4-5"));
        for bad in [
            "",
            "1-2-3-4",
            "1-2-3-4-5-6",
            "1--3-4-5",
            "+1-2-3-4-5",
            "x-2-3-4-5",
        ] {
            assert_eq!(parse_uuid(bad), None, "{bad}");
        }
    }

    /// The signals and the observer a removed train held let go, and the tick knows it, though it
    /// was the last train and no observer was lit.
    #[test]
    fn a_removed_train_holds_nothing() {
        for watched in [true, false] {
            let mut r = straight(200);
            r.add_signal(at([100, 64, 1]), SignalType::Entry, false);
            if watched {
                r.add_observer(at([120, 64, 1]), false);
            }
            r.add_station(at([125, 64, 1]));
            let curves = Curves::default();
            r.ensure(std::iter::once((0, &curves)));
            let i = assemble(&mut r, &[[122, 64, 0], [118, 64, 0]], [1.0, 0.0, 0.0]);
            r.trains[i].train.at_station = Some(at([125, 64, 1]));
            r.set_track(at([250, 64, 0]), crate::track::TrackShape::Xo);
            r.ensure(std::iter::once((0, &curves)));
            let mut events: Vec<Event> = Vec::new();
            r.tick(&mut events);
            let light = |r: &Railway| r.lights.get(&at([100, 64, 1])).copied();
            let lit = |r: &Railway| r.observers.get(&at([120, 64, 1])).is_some_and(|o| o.lit);
            assert_eq!(light(&r), Some(SignalState::Red));
            assert_eq!(lit(&r), watched);
            assert_eq!(r.present_changes().len(), 1);

            let id = r.trains[i].id;
            assert_eq!(r.remove_train(id + 1), None);
            assert_eq!(r.remove_train(id).map(|t| t.id), Some(id));
            assert!(!r.idle(std::iter::once((0, &curves))), "a tick is due");
            for _ in 0..10 {
                r.tick(&mut events);
            }
            assert_eq!(light(&r), Some(SignalState::Green));
            assert!(!lit(&r));
            assert_eq!(r.present_changes().len(), 1);
            assert!(r.present_train(at([125, 64, 1])).is_none());
        }
    }

    #[test]
    fn the_report_tells_the_railway_and_its_nearest_trains() {
        let mut r = straight(200);
        for x in 0..20 {
            r.set_track(at([x, 64, 50]), crate::track::TrackShape::Xo);
        }
        r.add_signal(at([100, 64, 1]), SignalType::Entry, false);
        r.add_station(at([125, 64, 1]));
        r.ensure(std::iter::once((0, &Curves::default())));
        for x in [20, 40, 60, 80, 120, 140] {
            let i = assemble(&mut r, &[[x, 64, 0]], [1.0, 0.0, 0.0]);
            r.trains[i].name = format!("T{x}");
            r.trains[i].train.manage(&r.net.graph);
        }
        r.trains[4].train.at_station = Some(at([125, 64, 1]));
        r.trains[4].train.status.owner = Some(7);
        let lines = report(
            &r,
            (0, [121.0, 64.0, 0.0]),
            |id| (id == 7).then(|| "Alex".to_owned()),
            |_| "minecraft:overworld".to_owned(),
        );
        let text: Vec<&str> = (lines.iter())
            .filter_map(|l| match l {
                Line::Text(t, _) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        for has in [
            "Track Networks: 2",
            "Signal Groups: 3",
            "Trains: 6",
            " -> 1 Signals",
            " -> 1 Stations",
            "├─Owned by Alex",
            "├─Waiting at: Track Station",
            "├─Idle, No Schedule",
            "├─In minecraft:overworld near [120, 65, 0]",
            "[...]",
        ] {
            assert!(text.contains(&has), "{has} in {text:#?}");
        }
        let names: Vec<&str> = (lines.iter())
            .filter_map(|l| match l {
                Line::Train(_, name, ..) => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(names, ["T120", "T140", "T80", "T60", "T40"]);
        let removes = lines.iter().filter(|l| matches!(l, Line::Remove(..)));
        assert_eq!(removes.count(), 5);
    }
}
