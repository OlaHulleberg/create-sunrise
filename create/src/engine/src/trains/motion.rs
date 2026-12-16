//! A train's motion as clients get it (`TrainPacket`, `CarriageContraptionEntity`'s synced position and
//! rotation): the poses, their message, when to send them.

use super::carriage::BogeySize;
use super::dimensional::{LocalRange, bogey_coord};
use super::navigation::Control;
use super::train::{CarBlocks, Run, Train, TrainOnTrack};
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

/// Ticks between motion updates while a train turns, climbs or changes speed
/// (`CarriageContraptionEntity`'s update interval): as many as a message has the steps of.
pub const MOTION_UPDATE_TICKS: u64 = 3;

/// What clients were last told of a train: when, the leading edge and the speed then, and whether
/// it ran straight on at that speed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sent {
    pub tick: u64,
    pub edge: usize,
    pub speed: f64,
    pub steady: bool,
}

impl Default for Sent {
    fn default() -> Self {
        Sent {
            tick: 0,
            edge: usize::MAX,
            speed: 0.0,
            steady: false,
        }
    }
}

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
/// leading bogey's anchor; a bogey's anchor), its yaw and pitch from the train's heading in degrees,
/// and its steps along the track until the next update. The last goes on after that.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Pose {
    pub at: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub steps: [Step; MOTION_UPDATE_TICKS as usize],
}

/// How far a carriage or a bogey goes and turns in a tick.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Step {
    pub by: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
}

/// A carriage in the level a message is for: its pose there and what of it shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CarPose {
    pub pose: Pose,
    pub range: LocalRange,
}

/// A bogey in the level a message is for: its size, its pose there and whether it shows (its
/// carriage's cutoff may hide it, `CarriageContraptionVisual.animate`; a coupling still hangs from
/// it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BogeyPose {
    pub size: BogeySize,
    pub pose: Pose,
    pub shown: bool,
}

/// A train's motion in one level as clients there get it: each carriage's pose in that level (none
/// where it is not in it), each bogey there (none where its carriage is not in the level), the way
/// it faced when assembled, which bogeys each carriage stands on (its first bogey's index in
/// `bogeys`, and whether a second one follows it), and, only when clients must learn them, each
/// carriage's blocks with the gaps between the carriages (`Train.carriageSpacing`).
#[derive(Clone, Debug, PartialEq)]
pub struct Motion {
    pub id: u32,
    /// The server's tick it is as of.
    pub tick: u32,
    pub heading: [i32; 2],
    pub cars: Vec<Option<CarPose>>,
    pub bogeys: Vec<Option<BogeyPose>>,
    pub shapes: Vec<(u8, bool)>,
    pub blocks: Option<Vec<CarBlocks>>,
    /// Empty without `blocks`.
    pub spacing: Vec<i32>,
    /// `CarriageContraptionEntity.hasSchedule`.
    pub scheduled: bool,
}

const HEADINGS: [[i32; 2]; 4] = [[1, 0], [0, 1], [-1, 0], [0, -1]];

/// Blocks a message carries at most (a message stays under 32 KiB).
const MAX_SENT_BLOCKS: usize = 1800;

const POSE_BYTES: usize = 32 + 20 * MOTION_UPDATE_TICKS as usize;

fn put_pose(out: &mut Vec<u8>, p: &Pose) {
    for v in p.at {
        out.extend_from_slice(&v.to_le_bytes());
    }
    let steps = p
        .steps
        .iter()
        .flat_map(|s| s.by.into_iter().chain([s.yaw, s.pitch]));
    for v in [p.yaw, p.pitch].into_iter().chain(steps) {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

fn get_pose(d: &[u8], k: usize) -> Option<Pose> {
    let r = d.get(k..k + POSE_BYTES)?;
    let float = |i: usize| f64::from_le_bytes(r[i..i + 8].try_into().unwrap_or([0; 8]));
    let single = |i: usize| f32::from_le_bytes(r[i..i + 4].try_into().unwrap_or([0; 4]));
    Some(Pose {
        at: [float(0), float(8), float(16)],
        yaw: single(24),
        pitch: single(28),
        steps: std::array::from_fn(|i| {
            let at = 32 + 20 * i;
            Step {
                by: [single(at), single(at + 4), single(at + 8)],
                yaw: single(at + 12),
                pitch: single(at + 16),
            }
        }),
    })
}

impl Motion {
    /// Whether every carriage runs straight on at `speed` blocks a tick.
    fn steady(&self, speed: f64) -> bool {
        self.cars.iter().flatten().all(|c| {
            c.pose.steps.iter().all(|s| {
                let way: f64 = s.by.iter().map(|v| f64::from(*v).powi(2)).sum();
                s.yaw.abs() < 1.0e-4
                    && s.pitch.abs() < 1.0e-4
                    && (way.sqrt() - speed.abs()).abs() < 1.0e-4
            })
        })
    }

    /// The motion for a client that tracks none of the train's carriages: it stands nowhere.
    pub fn unseen(mut self) -> Motion {
        self.cars.fill(None);
        self.bogeys.fill(None);
        self
    }

    /// The message: id, tick, heading, carriage and bogey counts, whether blocks follow (and 2
    /// more when it has a schedule); each
    /// carriage's presence byte, then (when present) its pose and the range that shows; each
    /// bogey's byte (0 not here, 1 small, 2 large, 2 more when hidden), then (when here) its pose;
    /// then each carriage's first bogey and whether it has a second; then each carriage's block
    /// count and blocks, and the gaps between the carriages. A message of the id alone clears the
    /// train.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(
            12 + (POSE_BYTES + 9) * self.cars.len() + (POSE_BYTES + 1) * self.bogeys.len(),
        );
        out.extend_from_slice(&self.id.to_le_bytes());
        out.extend_from_slice(&self.tick.to_le_bytes());
        out.push(
            HEADINGS
                .iter()
                .position(|h| *h == self.heading)
                .unwrap_or(0) as u8,
        );
        out.push(self.cars.len().min(255) as u8);
        out.push(self.bogeys.len().min(255) as u8);
        out.push(u8::from(self.blocks.is_some()) + 2 * u8::from(self.scheduled));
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
                Some(b) => {
                    out.push(
                        1 + u8::from(b.size == BogeySize::Large) + if b.shown { 0 } else { 2 },
                    );
                    put_pose(&mut out, &b.pose);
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
            for gap in 1..self.cars.len().min(255) {
                let gap = self.spacing.get(gap - 1).copied().unwrap_or(0);
                out.extend_from_slice(&gap.to_le_bytes());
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
        if d.len() < 12 {
            return Err(Some(id));
        }
        let tick = word(4).map_or(0, u32::from_le_bytes);
        let heading = HEADINGS[usize::from(d[8]).min(3)];
        let (n_cars, n_bogeys, with_blocks) =
            (usize::from(d[9]), usize::from(d[10]), d[11] & 1 != 0);
        let scheduled = d[11] & 2 != 0;
        let mut k = 12;
        let mut cars = Vec::with_capacity(n_cars);
        for _ in 0..n_cars {
            let here = *d.get(k).ok_or(Some(id))? != 0;
            k += 1;
            if !here {
                cars.push(None);
                continue;
            }
            let pose = get_pose(d, k).ok_or(Some(id))?;
            let range = d.get(k + POSE_BYTES..k + POSE_BYTES + 8).ok_or(Some(id))?;
            let i =
                |j: usize| i32::from_le_bytes([range[j], range[j + 1], range[j + 2], range[j + 3]]);
            cars.push(Some(CarPose {
                pose,
                range: LocalRange {
                    min: i(0),
                    max: i(4),
                },
            }));
            k += POSE_BYTES + 8;
        }
        let mut bogeys = Vec::with_capacity(n_bogeys);
        for _ in 0..n_bogeys {
            let (size, shown) = match *d.get(k).ok_or(Some(id))? {
                0 => {
                    bogeys.push(None);
                    k += 1;
                    continue;
                }
                b => (
                    if b % 2 == 1 {
                        BogeySize::Small
                    } else {
                        BogeySize::Large
                    },
                    b < 3,
                ),
            };
            let pose = get_pose(d, k + 1).ok_or(Some(id))?;
            bogeys.push(Some(BogeyPose { size, pose, shown }));
            k += POSE_BYTES + 1;
        }
        let mut shapes = Vec::with_capacity(n_cars);
        for _ in 0..n_cars {
            let r = d.get(k..k + 2).ok_or(Some(id))?;
            shapes.push((r[0], r[1] != 0));
            k += 2;
        }
        let mut spacing = Vec::new();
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
            for _ in 1..n_cars {
                spacing.push(i32::from_le_bytes(word(k).ok_or(Some(id))?));
                k += 4;
            }
            Some(all)
        } else {
            None
        };
        Ok(Motion {
            id,
            tick,
            heading,
            cars,
            bogeys,
            shapes,
            blocks,
            spacing,
            scheduled,
        })
    }
}

impl TrainOnTrack {
    /// Its motion now, at server tick `tick`, and its steps until the next update at this speed along
    /// its path, for clients to draw in between: each carriage turning about its pivot, each
    /// bogey about its anchor. For the players of level `dim`: a carriage not in it has no pose.
    pub fn motion(&self, net: &Network, tick: u64, full: bool, dim: usize) -> Motion {
        let g = &net.graph;
        let mut ahead = self.train.clone();
        let mut path = ahead
            .nav
            .as_ref()
            .map(|n| n.path.clone())
            .unwrap_or_default();
        let speed = self.train.running_speed();
        let steer = self.train.manual.map_or(0, |m| m.steer);
        let mut control = if self.train.nav.is_some() {
            Control::Path(&mut path)
        } else {
            Control::Steer(steer)
        };
        let trains: [Train; MOTION_UPDATE_TICKS as usize] = std::array::from_fn(|_| {
            if speed != 0.0 {
                ahead.travel(g, speed, &mut control, false);
            }
            ahead.clone()
        });
        // A carriage across a portal has no anchors ahead: it stands for the update.
        let pose = |find: &dyn Fn(&Train) -> Option<(Vec3, Vec3)>| {
            let (at, front) = find(&self.train)?;
            let (yaw, pitch) = yaw_pitch(front, self.heading);
            let mut was = (at, yaw, pitch);
            let steps = std::array::from_fn(|i| {
                let Some((at, front)) = find(&trains[i]) else {
                    return Step::default();
                };
                let (yaw, pitch) = yaw_pitch(front, self.heading);
                let last = std::mem::replace(&mut was, (at, yaw, pitch));
                Step {
                    by: std::array::from_fn(|k| (at[k] - last.0[k]) as f32),
                    yaw: ((yaw - last.1 + 540.0).rem_euclid(360.0) - 180.0) as f32,
                    pitch: (pitch - last.2) as f32,
                }
            });
            Some(Pose {
                at,
                yaw: yaw as f32,
                pitch: pitch as f32,
                steps,
            })
        };
        let cars = (0..self.train.carriages.len())
            .map(|c| {
                Some(CarPose {
                    pose: pose(&|t| t.level_pose(g, c, dim, self.heading))?,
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
                let shown = !range.hides(bogey_coord(self.heading, shape.bogey_spacing, leading));
                let at = pose(&|t| t.level_bogey_pose(g, c, b, dim, self.heading));
                *slot = at.map(|pose| BogeyPose {
                    size: self.train.bogeys[b],
                    pose,
                    shown,
                });
            }
        }
        Motion {
            id: self.id,
            tick: tick as u32,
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
            spacing: if full {
                self.train.spacing.clone()
            } else {
                Vec::new()
            },
            scheduled: self.schedule.is_some(),
        }
    }

    /// Its motion as `m`, at server tick `tick`, goes to all the clients of a level.
    pub fn sent(&mut self, tick: u64, m: &Motion) {
        let speed = self.train.running_speed();
        let same_speed = if tick == self.sent.tick {
            self.sent.steady
        } else {
            speed == self.sent.speed
        };
        self.sent = Sent {
            tick,
            edge: self.train.points.first().map_or(0, |p| p.edge),
            speed,
            steady: same_speed && m.steady(speed),
        };
    }

    /// Whether clients must be told of it after a tick (`event`): when it sets off, arrives or
    /// stops, when its leading point passes onto another edge, and every few ticks until it runs
    /// straight on at one speed, as clients then have it run.
    pub fn due(&self, net: &Network, tick: u64, event: &Event) -> bool {
        let g = &net.graph;
        let speed = self.train.running_speed();
        let lead = self.train.points.first().map_or(0, |p| p.edge);
        let on_turn = self
            .train
            .points
            .iter()
            .any(|p| g.edges.get(p.edge).is_some_and(|e| e.turn.is_some()));
        event.started
            || matches!(event.run, Run::Arrived | Run::Blocked | Run::Derailed)
            || speed == 0.0
            || lead != self.sent.edge
            || (tick >= self.sent.tick + MOTION_UPDATE_TICKS
                && (on_turn || !self.sent.steady || speed != self.sent.speed))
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
            yaw: 90.0,
            pitch: -5.0,
            steps: [
                Step {
                    by: [0.5, 0.0, -0.5],
                    yaw: 3.0,
                    pitch: 1.5,
                },
                Step {
                    by: [0.25, 1.0, 2.0],
                    yaw: -4.0,
                    pitch: 0.5,
                },
                Step::default(),
            ],
        };
        let car = Some(CarPose {
            pose,
            range: LocalRange::WHOLE,
        });
        let bogey = |size| {
            Some(BogeyPose {
                size,
                pose,
                shown: size == BogeySize::Small,
            })
        };
        let motion = Motion {
            id: 9,
            tick: 1200,
            heading: [0, -1],
            cars: vec![car, None, car],
            bogeys: vec![bogey(BogeySize::Small), None, bogey(BogeySize::Large)],
            shapes: vec![(0, true), (2, false), (2, true)],
            blocks: None,
            spacing: Vec::new(),
            scheduled: true,
        };
        assert_eq!(Motion::decode(&motion.encode()), Ok(motion.clone()));
        let whole = Motion {
            blocks: Some(vec![vec![([0, 1, 2], 7)], vec![], vec![([0; 3], 9)]]),
            spacing: vec![3, 5],
            scheduled: false,
            ..motion.clone()
        };
        assert_eq!(Motion::decode(&whole.encode()), Ok(whole.clone()));
        let unseen = whole.unseen();
        assert_eq!(
            (&unseen.cars, &unseen.bogeys),
            (&vec![None; 3], &vec![None; 3])
        );
        assert_eq!(Motion::decode(&unseen.encode()), Ok(unseen));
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
        let m = r.trains[i].motion(&r.net, 0, true, 0);
        let c = m.cars[0].expect("in level 0").pose;
        assert_eq!((c.yaw, c.pitch, c.steps), (0.0, 0.0, Default::default()));
        assert!((c.at[0] + 29.5).abs() < 1e-6 && c.at[2] == 0.5);
        assert_eq!(m.bogeys.len(), 1);
        assert_eq!(m.shapes, [(0, false)]);
        let bogey = m.bogeys[0].expect("the bogey of a whole carriage");
        assert_eq!((bogey.size, bogey.shown), (BogeySize::Small, true));
        let bogey = bogey.pose;
        // A bogey in its own level is where its wheels put it.
        let anchor = r.trains[i].train.bogey_pose(&r.net.graph, 0).0;
        assert!(
            distance(bogey.at, anchor) < 1e-6,
            "{:?} {anchor:?}",
            bogey.at
        );
        assert_eq!(Motion::decode(&m.encode()), Ok(m.clone()));
        let moving = Motion {
            blocks: None,
            spacing: Vec::new(),
            ..m
        };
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
        let m = r.trains[i].motion(&r.net, 0, false, 0);
        let c = m.cars[0].expect("in level 0").pose;
        assert!(c.yaw < 0.0 && c.yaw > -90.0, "{}", c.yaw);
        assert!(c.steps.iter().all(|s| s.yaw < 0.0), "{:?}", c.steps);
        assert!(r.trains[i].due(&r.net, 1000, &events[0]));
        // East along x is yaw 0; facing south is a quarter turn clockwise.
        assert_eq!(yaw_pitch([0.0, 0.0, 1.0], [1, 0]).0, -90.0);
        let (_, pitch) = yaw_pitch([0.0, 1.0, 1.0], [0, 1]);
        assert!((pitch - 45.0).abs() < 1e-9);
    }
}
