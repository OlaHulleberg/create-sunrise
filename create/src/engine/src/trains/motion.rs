//! A train's motion as clients get it (`TrainPacket`, `CarriageContraptionEntity`'s synced position and
//! rotation): the poses, their message, when to send them.

use super::carriage::BogeySize;
use super::dimensional::{LocalRange, bogey_coord};
use super::navigation::Control;
use super::train::{CarBlocks, Run, TrainOnTrack};
use crate::bezier::Vec3;
use crate::network::Network;

/// What happened to a train in a tick, for the glue: how it ran, and whether it set off or its
/// speed changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub id: u32,
    pub run: Run,
    pub started: bool,
    pub accelerating: bool,
}

/// Ticks between motion updates while a train is on a curve (clients draw it gliding along the
/// chord, turning at a steady rate, in between).
pub const CURVE_UPDATE_TICKS: u64 = 2;

/// The mod message channels: trains and signal lights, server to client.
pub const CHANNEL: &str = "create:train";

pub const SIGNAL_CHANNEL: &str = "create:signal";

/// `CarriageContraptionEntity`'s yaw and pitch, degrees: the turn about up from the way the
/// train faced when assembled (`heading`, a unit along x or z) to `front`, counterclockwise
/// looking down (as the parts turn), and how far `front` climbs.
pub fn yaw_pitch(front: Vec3, heading: [i32; 2]) -> (f64, f64) {
    let angle = |x: f64, z: f64| (-z).atan2(x).to_degrees();
    let yaw = angle(front[0], front[2]) - angle(f64::from(heading[0]), f64::from(heading[1]));
    let yaw = (yaw + 540.0).rem_euclid(360.0) - 180.0;
    let flat = (front[0] * front[0] + front[2] * front[2]).sqrt();
    (yaw, front[1].atan2(flat).to_degrees())
}

/// A carriage's or a bogey's motion as clients get it: where it is (a carriage's pivot, its
/// leading bogey's anchor; a bogey's anchor), its velocity (blocks a second) and yaw rate
/// (degrees a second) until the next update, and its yaw and pitch from the train's heading.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Pose {
    pub at: Vec3,
    pub velocity: [f32; 3],
    pub yaw: f32,
    pub yaw_rate: f32,
    pub pitch: f32,
}

/// A carriage in the level a message is for: its pose there and what of it shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CarPose {
    pub pose: Pose,
    pub range: LocalRange,
}

/// A train's motion in one level as clients there get it: each carriage's pose in that level (none
/// where it is not in it), each bogey's size and pose there (none where its carriage is not in the
/// level or its cutoff hides the bogey, `CarriageContraptionVisual.animate`), the way it faced
/// when assembled, which bogeys each carriage stands on (its first bogey's index in `bogeys`, and
/// whether a second one follows it) and each carriage's blocks (only when clients must learn
/// them).
#[derive(Clone, Debug, PartialEq)]
pub struct Motion {
    pub id: u32,
    pub heading: [i32; 2],
    pub cars: Vec<Option<CarPose>>,
    pub bogeys: Vec<Option<(BogeySize, Pose)>>,
    pub shapes: Vec<(u8, bool)>,
    pub blocks: Option<Vec<CarBlocks>>,
}

const HEADINGS: [[i32; 2]; 4] = [[1, 0], [0, 1], [-1, 0], [0, -1]];

/// Blocks a message carries at most (a message stays under 32 KiB).
const MAX_SENT_BLOCKS: usize = 1800;

fn put_pose(out: &mut Vec<u8>, p: &Pose) {
    for v in p.at {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for v in p.velocity.into_iter().chain([p.yaw, p.yaw_rate, p.pitch]) {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

fn get_pose(d: &[u8], k: usize) -> Option<Pose> {
    let r = d.get(k..k + 48)?;
    let float = |i: usize| f64::from_le_bytes(r[i..i + 8].try_into().unwrap_or([0; 8]));
    let single = |i: usize| f32::from_le_bytes(r[i..i + 4].try_into().unwrap_or([0; 4]));
    Some(Pose {
        at: [float(0), float(8), float(16)],
        velocity: [single(24), single(28), single(32)],
        yaw: single(36),
        yaw_rate: single(40),
        pitch: single(44),
    })
}

impl Motion {
    /// The message: id, heading, carriage and bogey counts, whether blocks follow; each
    /// carriage's presence byte, then (when present) its pose and the range that shows; each
    /// bogey's byte (0 shown nowhere here, 1 small, 2 large), then (when shown) its pose; then
    /// each carriage's first bogey and whether it has a second; then each carriage's block count
    /// and blocks. A message of the id alone clears the train.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + 57 * self.cars.len() + 49 * self.bogeys.len());
        out.extend_from_slice(&self.id.to_le_bytes());
        out.push(
            HEADINGS
                .iter()
                .position(|h| *h == self.heading)
                .unwrap_or(0) as u8,
        );
        out.push(self.cars.len().min(255) as u8);
        out.push(self.bogeys.len().min(255) as u8);
        out.push(u8::from(self.blocks.is_some()));
        for c in self.cars.iter().take(255) {
            out.push(u8::from(c.is_some()));
            if let Some(c) = c {
                put_pose(&mut out, &c.pose);
                out.extend_from_slice(&c.range.min.to_le_bytes());
                out.extend_from_slice(&c.range.max.to_le_bytes());
            }
        }
        for bogey in self.bogeys.iter().take(255) {
            match bogey {
                Some((size, p)) => {
                    out.push(1 + u8::from(*size == BogeySize::Large));
                    put_pose(&mut out, p);
                }
                None => out.push(0),
            }
        }
        for (first, two) in self.shapes.iter().take(255) {
            out.push(*first);
            out.push(u8::from(*two));
        }
        if let Some(cars) = &self.blocks {
            let mut left = MAX_SENT_BLOCKS;
            for car in cars.iter().take(self.cars.len().min(255)) {
                let n = car.len().min(left);
                left -= n;
                out.extend_from_slice(&(n as u32).to_le_bytes());
                for (o, s) in &car[..n] {
                    for v in o {
                        out.extend_from_slice(&v.to_le_bytes());
                    }
                    out.extend_from_slice(&s.to_le_bytes());
                }
            }
        }
        out
    }

    /// The motion in a message, or the id of a train to clear.
    pub fn decode(d: &[u8]) -> Result<Motion, Option<u32>> {
        let word = |k: usize| -> Option<[u8; 4]> { d.get(k..k + 4)?.try_into().ok() };
        let Some(id) = word(0).map(u32::from_le_bytes) else {
            return Err(None);
        };
        if d.len() < 8 {
            return Err(Some(id));
        }
        let heading = HEADINGS[usize::from(d[4]).min(3)];
        let (n_cars, n_bogeys, with_blocks) = (usize::from(d[5]), usize::from(d[6]), d[7] != 0);
        let mut k = 8;
        let mut cars = Vec::with_capacity(n_cars);
        for _ in 0..n_cars {
            let here = *d.get(k).ok_or(Some(id))? != 0;
            k += 1;
            if !here {
                cars.push(None);
                continue;
            }
            let pose = get_pose(d, k).ok_or(Some(id))?;
            let range = d.get(k + 48..k + 56).ok_or(Some(id))?;
            let i =
                |j: usize| i32::from_le_bytes([range[j], range[j + 1], range[j + 2], range[j + 3]]);
            cars.push(Some(CarPose {
                pose,
                range: LocalRange {
                    min: i(0),
                    max: i(4),
                },
            }));
            k += 56;
        }
        let mut bogeys = Vec::with_capacity(n_bogeys);
        for _ in 0..n_bogeys {
            let size = match *d.get(k).ok_or(Some(id))? {
                0 => {
                    bogeys.push(None);
                    k += 1;
                    continue;
                }
                1 => BogeySize::Small,
                _ => BogeySize::Large,
            };
            bogeys.push(Some((size, get_pose(d, k + 1).ok_or(Some(id))?)));
            k += 49;
        }
        let mut shapes = Vec::with_capacity(n_cars);
        for _ in 0..n_cars {
            let r = d.get(k..k + 2).ok_or(Some(id))?;
            shapes.push((r[0], r[1] != 0));
            k += 2;
        }
        let blocks = if with_blocks {
            let mut all = Vec::with_capacity(n_cars);
            for _ in 0..n_cars {
                let n = word(k).map_or(0, u32::from_le_bytes) as usize;
                k += 4;
                let mut car = Vec::with_capacity(n.min(MAX_SENT_BLOCKS));
                for _ in 0..n {
                    let Some(r) = d.get(k..k + 16) else { break };
                    let i = |j: usize| i32::from_le_bytes([r[j], r[j + 1], r[j + 2], r[j + 3]]);
                    car.push(([i(0), i(4), i(8)], i(12) as u32));
                    k += 16;
                }
                all.push(car);
            }
            Some(all)
        } else {
            None
        };
        Ok(Motion {
            id,
            heading,
            cars,
            bogeys,
            shapes,
            blocks,
        })
    }
}

impl TrainOnTrack {
    /// Its motion now and as it will be `ticks` later at this speed along its path, for
    /// clients to draw in between: each carriage turning about its pivot, each bogey about
    /// its anchor. For the players of level `dim`: a carriage not in it has no pose.
    pub fn motion(&self, net: &Network, ticks: u64, full: bool, dim: usize) -> Motion {
        let g = &net.graph;
        let mut ahead = self.train.clone();
        let mut path = ahead
            .nav
            .as_ref()
            .map(|n| n.path.clone())
            .unwrap_or_default();
        let distance = self.train.speed * ticks as f64;
        let steer = self.train.manual.map_or(0, |m| m.steer);
        let mut control = if self.train.nav.is_some() {
            Control::Path(&mut path)
        } else {
            Control::Steer(steer)
        };
        ahead.travel(g, distance, &mut control, false);
        let seconds = ticks as f64 / 20.0;
        let pose = |(now, front): (Vec3, Vec3), (then, front_then): (Vec3, Vec3)| {
            let (yaw, pitch) = yaw_pitch(front, self.heading);
            let (yaw_then, _) = yaw_pitch(front_then, self.heading);
            let turn = (yaw_then - yaw + 540.0).rem_euclid(360.0) - 180.0;
            Pose {
                at: now,
                velocity: std::array::from_fn(|k| ((then[k] - now[k]) / seconds) as f32),
                yaw: yaw as f32,
                yaw_rate: (turn / seconds) as f32,
                pitch: pitch as f32,
            }
        };
        let cars = (0..self.train.carriages.len())
            .map(|c| {
                let now = self.train.level_pose(g, c, dim, self.heading)?;
                // A carriage across a portal has no anchors ahead: it stands for the update.
                let then = ahead.level_pose(g, c, dim, self.heading)?;
                Some(CarPose {
                    pose: pose(now, then),
                    range: self.train.level_range(c, dim),
                })
            })
            .collect();
        let mut bogeys = vec![None; self.train.bogeys.len()];
        for (c, shape) in self.train.carriages.iter().enumerate() {
            let range = self.train.level_range(c, dim);
            let last = self.train.last_bogey(c);
            for (b, slot) in bogeys
                .iter_mut()
                .enumerate()
                .take(last + 1)
                .skip(shape.first)
            {
                let leading = b == shape.first;
                if range.hides(bogey_coord(self.heading, shape.bogey_spacing, leading)) {
                    continue;
                }
                let Some(now) = self.train.level_bogey_pose(g, c, b, dim, self.heading) else {
                    continue;
                };
                let then = ahead
                    .level_bogey_pose(g, c, b, dim, self.heading)
                    .unwrap_or(now);
                *slot = Some((self.train.bogeys[b], pose(now, then)));
            }
        }
        Motion {
            id: self.id,
            heading: self.heading,
            cars,
            bogeys,
            shapes: self
                .train
                .carriages
                .iter()
                .map(|s| (s.first.min(255) as u8, s.two))
                .collect(),
            blocks: full.then(|| self.cars.clone()),
        }
    }

    /// Whether clients must be told of it after a tick (`event`): when it sets off, arrives or
    /// stops, every few ticks on a curve, when its leading point passes onto another edge, and
    /// every ten ticks while its speed changes.
    pub fn due(&self, net: &Network, tick: u64, event: &Event) -> bool {
        let g = &net.graph;
        let lead = self.train.points.first().map_or(0, |p| p.edge);
        let on_turn = self
            .train
            .points
            .iter()
            .any(|p| g.edges.get(p.edge).is_some_and(|e| e.turn.is_some()));
        event.started
            || matches!(event.run, Run::Arrived | Run::Blocked | Run::Derailed)
            || self.train.speed == 0.0
            || (on_turn && tick >= self.sent_tick + CURVE_UPDATE_TICKS)
            || lead != self.sent_edge
            || (event.accelerating && tick.is_multiple_of(10))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trains::geometry::distance;
    use crate::trains::test_support::{assemble, at, l_curves, l_shape};

    #[test]
    fn a_motion_carries_which_bogeys_each_carriage_stands_on() {
        let pose = Pose {
            at: [1.0, 2.0, 3.0],
            velocity: [0.5, 0.0, -0.5],
            yaw: 90.0,
            yaw_rate: 3.0,
            pitch: -5.0,
        };
        let car = Some(CarPose {
            pose,
            range: LocalRange::WHOLE,
        });
        let motion = Motion {
            id: 9,
            heading: [0, -1],
            cars: vec![car, None, car],
            bogeys: vec![
                Some((BogeySize::Small, pose)),
                None,
                Some((BogeySize::Large, pose)),
            ],
            shapes: vec![(0, true), (2, false), (2, true)],
            blocks: None,
        };
        assert_eq!(Motion::decode(&motion.encode()), Ok(motion.clone()));
        let mut bytes = motion.encode();
        bytes.truncate(bytes.len() - 1);
        assert_eq!(Motion::decode(&bytes), Err(Some(9)));
    }

    #[test]
    fn clients_get_the_pose_and_its_turn_on_a_curve() {
        let mut r = l_shape();
        r.add_station(at([11, 64, 40]));
        r.ensure(std::iter::once((0, &l_curves())));
        let i = assemble(&mut r, &[[-30, 64, 0]], [1.0, 0.0, 0.0]);
        r.trains[i].cars = vec![vec![([0, 0, 0], 7), ([0, 1, 0], 9)]];
        let m = r.trains[i].motion(&r.net, 2, true, 0);
        let c = m.cars[0].expect("in level 0").pose;
        assert_eq!((c.yaw, c.yaw_rate, c.pitch), (0.0, 0.0, 0.0));
        assert!((c.at[0] + 29.5).abs() < 1e-6 && c.at[2] == 0.5);
        assert_eq!(m.bogeys.len(), 1);
        assert_eq!(m.shapes, [(0, false)]);
        let (size, bogey) = m.bogeys[0].expect("a whole carriage shows its bogey");
        assert_eq!(size, BogeySize::Small);
        // A bogey in its own level is where its wheels put it.
        let anchor = r.trains[i].train.bogey_pose(&r.net.graph, 0).0;
        assert!(
            distance(bogey.at, anchor) < 1e-6,
            "{:?} {anchor:?}",
            bogey.at
        );
        assert_eq!(Motion::decode(&m.encode()), Ok(m.clone()));
        let moving = Motion { blocks: None, ..m };
        assert_eq!(Motion::decode(&moving.encode()), Ok(moving));
        assert_eq!(Motion::decode(&7u32.to_le_bytes()), Err(Some(7)));
        // Mid-turn: turning clockwise looking down (east to south), so its yaw falls.
        let south = r.station_index(at([11, 64, 40])).unwrap();
        assert!(r.navigate(i, &[south]));
        let mut events = Vec::new();
        while r.net.graph.edges[r.trains[i].train.points[1].edge]
            .turn
            .is_none()
        {
            r.tick(&mut events);
        }
        r.tick(&mut events);
        let m = r.trains[i].motion(&r.net, 2, false, 0);
        let c = m.cars[0].expect("in level 0").pose;
        assert!(c.yaw < 0.0 && c.yaw > -90.0, "{}", c.yaw);
        assert!(c.yaw_rate < 0.0, "{}", c.yaw_rate);
        assert!(r.trains[i].due(&r.net, 1000, &events[0]));
        // East along x is yaw 0; facing south is a quarter turn clockwise.
        assert_eq!(yaw_pitch([0.0, 0.0, 1.0], [1, 0]).0, -90.0);
        let (_, pitch) = yaw_pitch([0.0, 1.0, 1.0], [0, 1]);
        assert!((pitch - 45.0).abs() < 1e-9);
    }
}
