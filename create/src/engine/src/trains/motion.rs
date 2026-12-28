//! A train's motion as clients get it (`TrainPacket`, `CarriageContraptionEntity`'s synced position and
//! rotation): the poses, their message, when to send them.

use super::assembly::MOST_BOGEYS;
use super::carriage::{BogeySize, valid_geometry};
use super::dimensional::{LocalRange, bogey_coord};
use super::navigation::Control;
use super::train::{CarBlocks, Run, Train, TrainOnTrack};
use crate::bezier::Vec3;
use crate::network::Network;
use crate::sane::MAX_OFFSET;
use std::sync::Arc;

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
    /// `isStalled`: an actor of its blocks holds the train.
    pub stalled: bool,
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

/// What clients draw a bogey as, told with a train's blocks: its wheels' radius and wheel point
/// spacing (blocks), and for another mod's bogey the state drawn for it, its style's block for its
/// size (the glue's number, as the carriages' blocks have; none for one of Create's, which is drawn
/// by its size), and the cell of its placed block in its carriage's blocks (from the leading
/// bogey's cell).
#[derive(Clone, Debug, PartialEq)]
pub struct BogeyKind {
    pub radius: f32,
    pub spacing: f32,
    pub block: Option<u32>,
    pub cell: [i32; 3],
    /// What another mod's bogey is, none for one of Create's.
    pub look: Option<Arc<BogeyLook>>,
}

/// What clients look another mod's bogey up by: its placed block and its style's ids, and its
/// `BogeyData` as the glue encodes it (empty when over [`MAX_BOGEY_DATA`] bytes).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BogeyLook {
    pub block: String,
    pub style: String,
    pub data: Vec<u8>,
}

/// The most bytes of a bogey's `BogeyData` clients are told.
pub const MAX_BOGEY_DATA: usize = 4096;
/// The longest block or style id clients are told; a longer one is told as none.
const MAX_ID: usize = 1024;
/// The most bytes of a message the glue sends (`net::MAX_BODY`).
const MAX_MESSAGE: usize = 1 << 20;

impl BogeyLook {
    /// The bytes [`BogeyLook::put`] writes with `data` bytes of its data.
    fn bytes(&self, data: usize) -> usize {
        let id = |id: &str| if id.len() > MAX_ID { 0 } else { id.len() };
        7 + id(&self.block) + id(&self.style) + data
    }

    /// Writes `look` in at most `room` bytes: without its data, or as none, when it takes more.
    fn put(look: Option<&BogeyLook>, room: usize, out: &mut Vec<u8>) {
        let Some(look) = look.filter(|l| l.bytes(0) <= room) else {
            out.push(0);
            return;
        };
        let whole = look.data.len() <= MAX_BOGEY_DATA && look.bytes(look.data.len()) <= room;
        let data: &[u8] = if whole { &look.data } else { &[] };
        out.push(1);
        for (bytes, most) in [
            (look.block.as_bytes(), MAX_ID),
            (look.style.as_bytes(), MAX_ID),
            (data, MAX_BOGEY_DATA),
        ] {
            let bytes = if bytes.len() > most { &[] } else { bytes };
            out.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(bytes);
        }
    }

    /// The look at `k` in a message, which it moves past it.
    fn get(d: &[u8], k: &mut usize) -> Option<Option<Arc<BogeyLook>>> {
        let there = *d.get(*k)?;
        *k += 1;
        if there == 0 {
            return Some(None);
        }
        let mut part = |most: usize| {
            let n = usize::from(u16::from_le_bytes(d.get(*k..*k + 2)?.try_into().ok()?));
            let bytes = d.get(*k + 2..*k + 2 + n).filter(|_| n <= most)?;
            *k += 2 + n;
            Some(bytes.to_vec())
        };
        Some(Some(Arc::new(BogeyLook {
            block: String::from_utf8(part(MAX_ID)?).ok()?,
            style: String::from_utf8(part(MAX_ID)?).ok()?,
            data: part(MAX_BOGEY_DATA)?,
        })))
    }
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
    /// Each bogey's kind; empty without `blocks`.
    pub kinds: Vec<BogeyKind>,
    /// `CarriageContraptionEntity.hasSchedule`.
    pub scheduled: bool,
    /// `Train.derailed`: it left the track, or the track under it is gone.
    pub off_track: bool,
    /// It has fuel left, and so runs at the powered pace ([`super::Paces`]).
    pub powered: bool,
}

const HEADINGS: [[i32; 2]; 4] = [[1, 0], [0, 1], [-1, 0], [0, -1]];

/// The most blocks a message carries, 992 KB of the 1 MiB it may have. At Create's own settings a
/// station's biggest train has 40,960.
const MAX_TRAIN_BLOCKS: usize = 62_000;

/// The most carriages, and bogeys, a message has: as many as any settings let a station assemble.
const MAX_CARS: usize = MOST_BOGEYS;

/// A bogey's kind when a message names none: Create's small bogey.
const STOCK_KIND: BogeyKind = BogeyKind {
    radius: (6.5 / 16.0) as f32,
    spacing: 2.0,
    block: None,
    cell: [0; 3],
    look: None,
};

/// The bytes each bogey's kind takes in a message, before its look.
const KIND_BYTES: usize = 24;

/// A little over vanilla's 30,000,000.
const MAX_COORDINATE: f64 = 3.1e7;

/// Blocks a tick: hundreds of times Create's fastest train.
const MAX_STEP: f32 = 1024.0;

/// The most trains a client keeps, and blocks in all of them: the trains of the one level it is in.
/// 1,048,576 blocks are 16 MiB, 16 of the biggest trains or 2048 of 512 blocks.
const MAX_KEPT_TRAINS: usize = 2048;
const MAX_KEPT_BLOCKS: usize = 1 << 20;

/// Whether a client that knows `trains` other trains, of `blocks` blocks in all, keeps one of `more`.
pub fn has_room(trains: usize, blocks: usize, more: usize) -> bool {
    trains < MAX_KEPT_TRAINS && blocks.saturating_add(more) <= MAX_KEPT_BLOCKS
}

/// Whether a client keeps `trains` trains of `blocks` blocks in all.
pub fn keeps(trains: usize, blocks: usize) -> bool {
    trains <= MAX_KEPT_TRAINS && blocks <= MAX_KEPT_BLOCKS
}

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
    let pose = Pose {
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
    };
    // False for NaN too.
    let turn = |v: f32| v.abs() <= 360.0;
    let fits = pose.at.iter().all(|v| v.abs() <= MAX_COORDINATE)
        && turn(pose.yaw)
        && turn(pose.pitch)
        && (pose.steps.iter())
            .all(|s| s.by.iter().all(|v| v.abs() <= MAX_STEP) && turn(s.yaw) && turn(s.pitch));
    fits.then_some(pose)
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
    /// more when it has a schedule, 4 when it is off the track); each carriage's presence byte (2 more when stalled), then
    /// (when present) its pose and the range that shows; each bogey's byte (0 not here, 1 small,
    /// 2 large, 2 more when hidden), then (when here) its pose; then each carriage's first bogey
    /// and whether it has a second; then each carriage's block count and blocks, and the gaps
    /// between the carriages, and each bogey's wheel radius, wheel spacing (`f32`s), carried state
    /// (0 for none), block cell (`i32`s from its carriage's leading bogey) and whether it is another
    /// mod's, then (when it is) its block's and style's ids and its data, each after its length
    /// (`u16`). A message of the id
    /// alone clears the train. Carriages, bogeys and blocks over the number [`Motion::decode`]
    /// takes are left out.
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
        out.push(self.cars.len().min(MAX_CARS) as u8);
        out.push(self.bogeys.len().min(MAX_CARS) as u8);
        out.push(
            u8::from(self.blocks.is_some())
                + 2 * u8::from(self.scheduled)
                + 4 * u8::from(self.off_track)
                + 8 * u8::from(self.powered),
        );
        for c in self.cars.iter().take(MAX_CARS) {
            let stalled = c.as_ref().is_some_and(|c| c.stalled);
            out.push(u8::from(c.is_some()) + 2 * u8::from(stalled));
            if let Some(c) = c {
                put_pose(&mut out, &c.pose);
                out.extend_from_slice(&c.range.min.to_le_bytes());
                out.extend_from_slice(&c.range.max.to_le_bytes());
            }
        }
        for bogey in self.bogeys.iter().take(MAX_CARS) {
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
        for (first, two) in self.shapes.iter().take(MAX_CARS) {
            out.push(*first);
            out.push(u8::from(*two));
        }
        if let Some(cars) = &self.blocks {
            let mut left = MAX_TRAIN_BLOCKS;
            for car in cars.iter().take(self.cars.len().min(MAX_CARS)) {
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
            for gap in 1..self.cars.len().min(MAX_CARS) {
                let gap = self.spacing.get(gap - 1).copied().unwrap_or(0);
                out.extend_from_slice(&gap.to_le_bytes());
            }
            let bogeys = self.bogeys.len().min(MAX_CARS);
            for b in 0..bogeys {
                let k = self.kinds.get(b).unwrap_or(&STOCK_KIND);
                out.extend_from_slice(&k.radius.to_le_bytes());
                out.extend_from_slice(&k.spacing.to_le_bytes());
                out.extend_from_slice(&k.block.unwrap_or(0).to_le_bytes());
                for v in k.cell {
                    out.extend_from_slice(&v.to_le_bytes());
                }
                // Room stays for the bogeys after it: a message over the most is not sent at all.
                let after = (bogeys - 1 - b) * (KIND_BYTES + 1);
                let room = MAX_MESSAGE.saturating_sub(out.len() + after);
                BogeyLook::put(k.look.as_deref(), room, &mut out);
            }
        }
        out
    }

    /// The motion in a message, or the id of a train to clear. A message that is cut short or over a
    /// limit is refused whole, its blocks counted before they are allocated, and clears nothing: a player
    /// may ride that train.
    pub fn decode(d: &[u8]) -> Result<Motion, Option<u32>> {
        let word = |k: usize| -> Option<[u8; 4]> { d.get(k..k + 4)?.try_into().ok() };
        let Some(id) = word(0).map(u32::from_le_bytes) else {
            return Err(None);
        };
        if d.len() == 4 {
            return Err(Some(id));
        }
        Self::decode_body(id, d).ok_or(None)
    }

    fn decode_body(id: u32, d: &[u8]) -> Option<Motion> {
        let word = |k: usize| -> Option<[u8; 4]> { d.get(k..k + 4)?.try_into().ok() };
        if d.len() < 12 {
            return None;
        }
        let tick = word(4).map_or(0, u32::from_le_bytes);
        let heading = HEADINGS[usize::from(d[8]).min(3)];
        let (n_cars, n_bogeys, with_blocks) =
            (usize::from(d[9]), usize::from(d[10]), d[11] & 1 != 0);
        if n_cars > MAX_CARS || n_bogeys > MAX_CARS {
            return None;
        }
        let (scheduled, off_track, powered) = (d[11] & 2 != 0, d[11] & 4 != 0, d[11] & 8 != 0);
        let mut k = 12;
        let mut cars = Vec::with_capacity(n_cars);
        for _ in 0..n_cars {
            let here = *d.get(k)?;
            k += 1;
            if here == 0 {
                cars.push(None);
                continue;
            }
            let pose = get_pose(d, k)?;
            let range = d.get(k + POSE_BYTES..k + POSE_BYTES + 8)?;
            let i =
                |j: usize| i32::from_le_bytes([range[j], range[j + 1], range[j + 2], range[j + 3]]);
            cars.push(Some(CarPose {
                pose,
                range: LocalRange {
                    min: i(0),
                    max: i(4),
                },
                stalled: here & 2 != 0,
            }));
            k += POSE_BYTES + 8;
        }
        let mut bogeys = Vec::with_capacity(n_bogeys);
        for _ in 0..n_bogeys {
            let (size, shown) = match *d.get(k)? {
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
            let pose = get_pose(d, k + 1)?;
            bogeys.push(Some(BogeyPose { size, pose, shown }));
            k += POSE_BYTES + 1;
        }
        let mut shapes = Vec::with_capacity(n_cars);
        for _ in 0..n_cars {
            let r = d.get(k..k + 2)?;
            shapes.push((r[0], r[1] != 0));
            k += 2;
        }
        let mut spacing = Vec::new();
        let mut kinds = Vec::new();
        let blocks = if with_blocks {
            let near = |v: &i32| v.unsigned_abs() <= MAX_OFFSET;
            let mut left = MAX_TRAIN_BLOCKS;
            let mut all = Vec::with_capacity(n_cars);
            for _ in 0..n_cars {
                let n = u32::from_le_bytes(word(k)?) as usize;
                k += 4;
                left = left.checked_sub(n)?;
                let sent = d.get(k..k + 16 * n)?;
                k += 16 * n;
                let mut car = Vec::with_capacity(n);
                for r in sent.as_chunks::<16>().0 {
                    let i = |j: usize| i32::from_le_bytes([r[j], r[j + 1], r[j + 2], r[j + 3]]);
                    let offset = [i(0), i(4), i(8)];
                    if !offset.iter().all(near) {
                        return None;
                    }
                    car.push((offset, i(12) as u32));
                }
                all.push(car);
            }
            for _ in 1..n_cars {
                spacing.push(Some(i32::from_le_bytes(word(k)?)).filter(near)?);
                k += 4;
            }
            for _ in 0..n_bogeys {
                let radius = f32::from_le_bytes(word(k)?);
                let wheels = f32::from_le_bytes(word(k + 4)?);
                if !valid_geometry(f64::from(radius), f64::from(wheels)) {
                    return None;
                }
                let block = u32::from_le_bytes(word(k + 8)?);
                let cell = [12, 16, 20].map(|o| word(k + o).map(i32::from_le_bytes));
                let [Some(x), Some(y), Some(z)] = cell else {
                    return None;
                };
                let cell = [x, y, z];
                if !cell.iter().all(near) {
                    return None;
                }
                k += KIND_BYTES;
                kinds.push(BogeyKind {
                    radius,
                    spacing: wheels,
                    block: (block != 0).then_some(block),
                    cell,
                    look: BogeyLook::get(d, &mut k)?,
                });
            }
            Some(all)
        } else {
            None
        };
        (k == d.len()).then_some(Motion {
            id,
            tick,
            heading,
            cars,
            bogeys,
            shapes,
            blocks,
            spacing,
            kinds,
            scheduled,
            off_track,
            powered,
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
        let speed = self.train.shown_speed();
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
                    stalled: false,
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
                    size: self.train.bogeys[b].size,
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
            kinds: if full {
                let mut cells = vec![[0; 3]; self.train.bogeys.len()];
                for shape in &self.train.carriages {
                    if shape.two
                        && let Some(cell) = cells.get_mut(shape.first + 1)
                    {
                        *cell = [
                            -self.heading[0] * shape.bogey_spacing,
                            0,
                            -self.heading[1] * shape.bogey_spacing,
                        ];
                    }
                }
                (self.train.bogeys.iter().enumerate())
                    .map(|(b, k)| BogeyKind {
                        radius: k.radius as f32,
                        spacing: k.spacing as f32,
                        block: k.addon.as_ref().and_then(|a| a.shown),
                        cell: cells.get(b).copied().unwrap_or([0; 3]),
                        look: k.addon.as_ref().map(|a| {
                            Arc::new(BogeyLook {
                                block: a.block.clone(),
                                style: a.style.clone(),
                                data: a.data.clone(),
                            })
                        }),
                    })
                    .collect()
            } else {
                Vec::new()
            },
            scheduled: self.schedule.is_some(),
            off_track: self.train.off_track(),
            powered: self.train.fuel.left > 0,
        }
    }

    /// Its motion as `m`, at server tick `tick`, goes to all the clients of a level.
    pub fn sent(&mut self, tick: u64, m: &Motion) {
        let speed = self.train.shown_speed();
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
        let speed = self.train.shown_speed();
        let lead = self.train.points.first().map_or(0, |p| p.edge);
        let on_turn = self
            .train
            .points
            .iter()
            .any(|p| g.edges.get(p.edge).is_some_and(|e| e.turn.is_some()));
        let again = tick >= self.sent.tick + MOTION_UPDATE_TICKS;
        // Its clients have it standing already.
        let waits_on = self.train.waiting && self.sent.speed == 0.0;
        event.started
            || matches!(event.run, Run::Arrived | Run::Blocked | Run::Derailed)
            || (speed == 0.0 || self.sent.speed == 0.0) && (!waits_on || again)
            || lead != self.sent.edge
            || again && (on_turn || !self.sent.steady || speed != self.sent.speed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trains::carriage::{MAX_WHEEL_RADIUS, MAX_WHEEL_SPACING};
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
            stalled: false,
        });
        let bogey = |size| {
            Some(BogeyPose {
                size,
                pose,
                shown: size == BogeySize::Small,
            })
        };
        let held = car.map(|c| CarPose { stalled: true, ..c });
        let motion = Motion {
            id: 9,
            tick: 1200,
            heading: [0, -1],
            cars: vec![car, None, held],
            bogeys: vec![bogey(BogeySize::Small), None, bogey(BogeySize::Large)],
            shapes: vec![(0, true), (2, false), (2, true)],
            blocks: None,
            spacing: Vec::new(),
            kinds: Vec::new(),
            scheduled: true,
            off_track: false,
            powered: false,
        };
        assert_eq!(Motion::decode(&motion.encode()), Ok(motion.clone()));
        let addon = BogeyKind {
            radius: 0.75,
            spacing: 3.5,
            block: Some(12),
            cell: [4, 0, 0],
            look: Some(Arc::new(BogeyLook {
                block: "mymod:bogey".into(),
                style: "mymod:wide".into(),
                data: vec![10, 0],
            })),
        };
        let whole = Motion {
            blocks: Some(vec![vec![([0, 1, 2], 7)], vec![], vec![([0; 3], 9)]]),
            spacing: vec![3, 5],
            kinds: vec![STOCK_KIND, addon, STOCK_KIND],
            scheduled: false,
            off_track: true,
            powered: true,
            ..motion.clone()
        };
        assert_eq!(Motion::decode(&whole.encode()), Ok(whole.clone()));
        // Data over the most a client is told is left out, the rest stays.
        let mut heavy = whole.clone();
        let mut look = BogeyLook::clone(heavy.kinds[1].look.as_ref().unwrap());
        look.data = vec![0; MAX_BOGEY_DATA + 1];
        heavy.kinds[1].look = Some(Arc::new(look.clone()));
        let told = Motion::decode(&heavy.encode()).unwrap();
        look.data.clear();
        assert_eq!(told.kinds[1].look.as_deref(), Some(&look));
        // So is an id over the most, and a message with one is refused.
        look.style = "s".repeat(MAX_ID + 1);
        heavy.kinds[1].look = Some(Arc::new(look.clone()));
        let mut long = Vec::new();
        for part in [&look.block, &look.style, ""] {
            long.extend_from_slice(&(part.len() as u16).to_le_bytes());
            long.extend_from_slice(part.as_bytes());
        }
        long.insert(0, 1);
        assert_eq!(BogeyLook::get(&long, &mut 0), None);
        let told = Motion::decode(&heavy.encode()).unwrap();
        look.style.clear();
        assert_eq!(told.kinds[1].look.as_deref(), Some(&look));
        let unseen = whole.unseen();
        assert_eq!(
            (&unseen.cars, &unseen.bogeys),
            (&vec![None; 3], &vec![None; 3])
        );
        assert_eq!(Motion::decode(&unseen.encode()), Ok(unseen));
        let mut bytes = motion.encode();
        bytes.truncate(bytes.len() - 1);
        assert_eq!(Motion::decode(&bytes), Err(None));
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
        assert_eq!(m.kinds, [STOCK_KIND]);
        let moving = Motion {
            blocks: None,
            spacing: Vec::new(),
            kinds: Vec::new(),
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

    /// A train of `cars` standing carriages.
    fn standing(cars: Vec<CarBlocks>, spacing: Vec<i32>) -> Motion {
        let car = CarPose {
            pose: Pose::default(),
            range: LocalRange::WHOLE,
            stalled: false,
        };
        Motion {
            id: 9,
            tick: 1200,
            heading: [1, 0],
            cars: vec![Some(car); cars.len()],
            bogeys: vec![None; cars.len()],
            shapes: vec![(0, false); cars.len()],
            kinds: vec![STOCK_KIND; cars.len()],
            blocks: Some(cars),
            spacing,
            scheduled: false,
            off_track: true,
            powered: true,
        }
    }

    /// Where the blocks of [`standing`]'s trains begin in their message.
    fn blocks_at(cars: usize) -> usize {
        12 + cars * (1 + POSE_BYTES + 8) + cars + 2 * cars
    }

    #[test]
    fn the_biggest_train_a_station_assembles_round_trips() {
        let car = |c: usize| {
            (0..2048)
                .map(|i| ([i, 300, -(c as i32)], 5 + i as u32))
                .collect::<Vec<_>>()
        };
        let train = standing((0..20).map(car).collect(), vec![6; 19]);
        let bytes = train.encode();
        assert!(bytes.len() < 1 << 20, "{}", bytes.len());
        assert!(Motion::decode(&bytes) == Ok(train));
    }

    /// Raised settings and bogeys with much data: a message over [`MAX_MESSAGE`] would not be sent
    /// and nobody would see the train, so the data of the bogeys at its end stays away.
    #[test]
    fn bogeys_with_much_data_leave_a_big_train_s_message_in_bounds() {
        let look = |data| {
            Some(Arc::new(BogeyLook {
                block: "mymod:wide_bogey".into(),
                style: "mymod:wide".into(),
                data: vec![7; data],
            }))
        };
        let mut train = standing(vec![vec![]; MAX_CARS], vec![6; MAX_CARS - 1]);
        let pose = Pose::default();
        train.bogeys.fill(Some(BogeyPose {
            size: BogeySize::Large,
            pose,
            shown: true,
        }));
        for k in &mut train.kinds {
            k.look = look(MAX_BOGEY_DATA);
        }
        let told = |train: &Motion| {
            let bytes = train.encode();
            assert!(bytes.len() <= MAX_MESSAGE, "{}", bytes.len());
            Motion::decode(&bytes).unwrap()
        };
        assert!(told(&train) == train, "200 bogeys alone fit");
        let car = vec![([0, 1, 2], 7); MAX_TRAIN_BLOCKS / 2];
        train.blocks = Some(vec![vec![]; MAX_CARS]);
        train.blocks.as_mut().unwrap()[0] = car.clone();
        let half = told(&train);
        assert_eq!(half.kinds[0], train.kinds[0]);
        assert_eq!(half.kinds[MAX_CARS - 1].look, look(0));
        train.blocks.as_mut().unwrap()[1] = car;
        let full = told(&train);
        assert_eq!(full.blocks, train.blocks);
        assert_eq!(full.kinds[MAX_CARS - 1].look, None);
    }

    #[test]
    fn what_is_over_the_numbers_a_message_has_is_not_sent() {
        let car = vec![([0, 1, 2], 7); MAX_TRAIN_BLOCKS / 2 + 1];
        let train = standing(vec![car.clone(), car], vec![6]);
        let back = Motion::decode(&train.encode()).unwrap().blocks.unwrap();
        let sent: Vec<usize> = back.iter().map(Vec::len).collect();
        assert_eq!(sent, [MAX_TRAIN_BLOCKS / 2 + 1, MAX_TRAIN_BLOCKS / 2 - 1]);
        let long = standing(vec![vec![]; MAX_CARS + 1], vec![6; MAX_CARS]);
        let back = Motion::decode(&long.encode()).unwrap();
        assert_eq!(
            (back.cars.len(), back.spacing.len()),
            (MAX_CARS, MAX_CARS - 1)
        );
    }

    #[test]
    fn a_count_over_the_blocks_sent_or_the_budget_is_refused() {
        let bytes = standing(vec![vec![([0, 1, 2], 7); 3]; 2], vec![6]).encode();
        let at = blocks_at(2);
        assert_eq!(bytes[at..at + 4], 3u32.to_le_bytes());
        for count in [4, 7, MAX_TRAIN_BLOCKS as u32 + 1, u32::MAX] {
            let mut d = bytes.clone();
            d[at..at + 4].copy_from_slice(&count.to_le_bytes());
            assert_eq!(Motion::decode(&d), Err(None), "{count}");
        }
        // Each carriage within the budget and all its blocks there, the two together over it.
        let half = MAX_TRAIN_BLOCKS / 2 + 1;
        let mut d = bytes[..at].to_vec();
        for _ in 0..2 {
            d.extend_from_slice(&(half as u32).to_le_bytes());
            d.resize(d.len() + 16 * half, 0);
        }
        d.extend_from_slice(&6i32.to_le_bytes());
        d.extend_from_slice(&bytes[bytes.len() - (KIND_BYTES + 1) * 2..]);
        assert_eq!(Motion::decode(&d), Err(None));
    }

    #[test]
    fn each_bogey_s_kind_comes_with_the_blocks_and_one_out_of_bounds_is_refused() {
        let mut train = standing(vec![vec![([0, 1, 2], 7)], vec![]], vec![6]);
        train.kinds[1] = BogeyKind {
            radius: 0.5,
            spacing: 3.0,
            block: Some(40),
            cell: [4, 0, 0],
            look: None,
        };
        let bytes = train.encode();
        assert_eq!(Motion::decode(&bytes), Ok(train.clone()));
        // The last kind's radius, spacing, block and cell are 24 bytes before the message's last,
        // which says it is Create's.
        let radius_at = bytes.len() - 1 - KIND_BYTES;
        let refused = |at: usize, v: f32| {
            let mut d = bytes.clone();
            d[at..at + 4].copy_from_slice(&v.to_le_bytes());
            Motion::decode(&d)
        };
        for v in [
            0.0,
            -1.0,
            1.0e-3,
            f32::NAN,
            f32::INFINITY,
            (MAX_WHEEL_RADIUS + 1.0) as f32,
        ] {
            assert_eq!(refused(radius_at, v), Err(None), "radius {v}");
        }
        for v in [
            0.0,
            f32::NAN,
            f32::NEG_INFINITY,
            (MAX_WHEEL_SPACING * 2.0) as f32,
        ] {
            assert_eq!(refused(radius_at + 4, v), Err(None), "spacing {v}");
        }
        let mut d = bytes.clone();
        let cell_at = bytes.len() - 1 - 12;
        d[cell_at..cell_at + 4].copy_from_slice(&((MAX_OFFSET as i32) + 1).to_le_bytes());
        assert_eq!(Motion::decode(&d), Err(None), "cell beyond its bound");
        // Without its blocks a message has no kinds.
        let moving = Motion {
            blocks: None,
            spacing: Vec::new(),
            kinds: Vec::new(),
            ..train
        };
        assert_eq!(Motion::decode(&moving.encode()), Ok(moving));
    }

    #[test]
    fn more_carriages_or_bogeys_than_a_train_has_are_refused() {
        // Whole messages, of carriages and bogeys that are not in this level.
        let decoded = |cars: u8, bogeys: u8| {
            let mut d = vec![0; 12 + 3 * usize::from(cars) + usize::from(bogeys)];
            (d[9], d[10]) = (cars, bogeys);
            Motion::decode(&d).map(|m| (m.cars.len(), m.bogeys.len()))
        };
        assert_eq!(decoded(200, 200), Ok((200, 200)));
        for (cars, bogeys) in [(201, 1), (255, 1), (1, 201), (1, 255)] {
            assert_eq!(decoded(cars, bogeys), Err(None));
        }
    }

    /// A player may ride the train: only the message of its id alone takes it away.
    #[test]
    fn a_message_cut_short_or_with_more_behind_it_is_refused_and_clears_nothing() {
        let bytes = standing(vec![vec![([0, 1, 2], 7); 3]; 2], vec![6]).encode();
        assert!(Motion::decode(&bytes).is_ok());
        for n in 0..bytes.len() {
            let cleared = (n == 4).then_some(9);
            assert_eq!(Motion::decode(&bytes[..n]), Err(cleared), "{n}");
        }
        assert_eq!(Motion::decode(&[&bytes[..], &[0]].concat()), Err(None));
    }

    #[test]
    fn blocks_and_carriages_out_of_reach_are_refused() {
        let far = MAX_OFFSET as i32;
        let train = |offset, gap| standing(vec![vec![(offset, 7)], vec![]], vec![gap]);
        let edge = train([far, -far, 0], -far);
        assert_eq!(Motion::decode(&edge.encode()), Ok(edge));
        for v in [far + 1, -far - 1, i32::MAX, i32::MIN] {
            for offset in [[v, 0, 0], [0, v, 0], [0, 0, v]] {
                assert_eq!(Motion::decode(&train(offset, 6).encode()), Err(None));
            }
            assert_eq!(Motion::decode(&train([0; 3], v).encode()), Err(None));
        }
    }

    #[test]
    fn poses_out_of_the_world_are_refused() {
        let decoded = |change: &dyn Fn(&mut Pose)| {
            let mut m = standing(vec![vec![]], vec![]);
            let mut pose = Pose::default();
            change(&mut pose);
            m.cars[0] = Some(CarPose {
                pose,
                range: LocalRange::WHOLE,
                stalled: false,
            });
            let car = Motion::decode(&m.encode()).is_ok();
            m.cars[0] = None;
            m.bogeys[0] = Some(BogeyPose {
                size: BogeySize::Small,
                pose,
                shown: true,
            });
            assert_eq!(Motion::decode(&m.encode()).is_ok(), car);
            car
        };
        assert!(decoded(&|p| {
            p.at = [30_000_000.0, -30_000_000.0, 320.0];
            (p.yaw, p.pitch) = (-180.0, 90.0);
            p.steps[2].by = [-50.0, 0.0, 50.0];
        }));
        for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e300] {
            let single = v as f32;
            assert!(!decoded(&|p| p.at[1] = v));
            assert!(!decoded(&|p| p.yaw = single));
            assert!(!decoded(&|p| p.pitch = single));
            assert!(!decoded(&|p| p.steps[0].by[2] = single));
            assert!(!decoded(&|p| p.steps[1].yaw = single));
            assert!(!decoded(&|p| p.steps[2].pitch = single));
        }
    }

    #[test]
    fn a_client_keeps_a_bounded_number_of_trains_and_blocks() {
        assert!(has_room(MAX_KEPT_TRAINS - 1, 0, 0));
        assert!(!has_room(MAX_KEPT_TRAINS, 0, 0));
        assert!(has_room(15, 15 * MAX_TRAIN_BLOCKS, MAX_TRAIN_BLOCKS));
        assert!(!has_room(0, MAX_KEPT_BLOCKS, 1));
        assert!(!has_room(0, 1, usize::MAX));
    }
}
