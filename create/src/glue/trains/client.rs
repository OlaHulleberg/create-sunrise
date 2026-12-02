//! The trains a client knows (`CarriageContraptionEntity` on the client): each carriage's
//! blocks and its pose as the server last sent it, gliding on from there at its velocity and
//! yaw rate, for clicks on carriages, the train HUD's arrow and the carriage renderer
//! (`structure_renderer`), which poses what it draws from [`carriage_now`].

use super::super::states;
use super::railway::decode_state_names;
use crate::platform::HostBlockStates as _;
use crate::platform::{BlockState, ClientHost};
use create_engine::train_controls::{Frame, Target, ray_trace};
use create_engine::trains::{BogeySize, CarPose, LocalRange, Motion, Pose, block_coord};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, MutexGuard};

/// A train a client knows: each carriage's blocks (as assembled, from its leading bogey, in the
/// server's numbering), the way it faced then, each carriage's last pose in this client's level
/// with what of it shows (none while it is not in that level), each bogey's size and pose
/// there, which bogeys each carriage stands on, and when it came (client seconds).
struct ClientTrain {
    cars: Vec<Vec<([i32; 3], u32)>>,
    heading: [i32; 2],
    poses: Vec<Option<CarPose>>,
    bogeys: Vec<Option<(BogeySize, Pose)>>,
    shapes: Vec<(u8, bool)>,
    /// Each bogey's `CarriageBogey.wheelAngle` (degrees) last tick and now.
    wheels: Vec<[f64; 2]>,
    since: f64,
}

/// The trains and the clock are read by the carriage renderer, whose `submit` the game may call
/// off the hook thread.
static TRAINS: Mutex<BTreeMap<u32, ClientTrain>> = Mutex::new(BTreeMap::new());
/// The client's clock at its last tick, seconds.
static CLOCK: Mutex<f64> = Mutex::new(0.0);

fn trains() -> MutexGuard<'static, BTreeMap<u32, ClientTrain>> {
    TRAINS.lock().unwrap_or_else(|e| e.into_inner())
}

thread_local! {
    /// The server's numbers of the states its trains carry that are not Create's.
    static STATES: RefCell<HashMap<u32, BlockState>> = RefCell::new(HashMap::new());
}

/// The client left its world.
pub fn reset() {
    trains().clear();
    STATES.with_borrow_mut(HashMap::clear);
}

/// The client's clock, seconds.
fn now(host: &dyn ClientHost) -> f64 {
    host.millis() as f64 / 1000.0
}

/// A client tick: the clock the renderer glides from, and the bogeys' wheels turn.
pub fn tick(host: &dyn ClientHost) {
    *CLOCK.lock().unwrap_or_else(|e| e.into_inner()) = now(host);
    for t in trains().values_mut() {
        t.roll_wheels();
    }
}

/// The client's clock at its last tick, seconds.
pub fn clock() -> f64 {
    *CLOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// The way a frame's train runs: `heading` turned and tilted as the frame is.
fn forward(f: &Frame) -> [f64; 3] {
    let h = [f64::from(f.heading[0]), 0.0, f64::from(f.heading[1])];
    let (a, b) = (f.to_world(h), f.to_world([0.0; 3]));
    std::array::from_fn(|i| a[i] - b[i])
}

impl ClientTrain {
    /// `CarriageBogey.updateAngles`, a tick: the wheels turn backward by the distance the bogey
    /// moved forward (`velocity` is blocks a second) over the wheels' circumference.
    fn roll_wheels(&mut self) {
        for (bogey, wheel) in self.bogeys.iter().zip(&mut self.wheels) {
            let Some((size, pose)) = bogey else {
                continue;
            };
            let f = frame(pose, self.heading, 0.0);
            let ahead = forward(&f);
            let along: f64 = (0..3)
                .map(|i| f64::from(pose.velocity[i]) * 0.05 * ahead[i])
                .sum();
            wheel[0] = wheel[1];
            wheel[1] -= (along / size.wheel_radius()).to_degrees();
            // A whole number of turns, so the angle stays small and its phase does not change.
            if wheel[1].abs() > 7200.0 {
                let turns = (wheel[1] / 360.0).trunc() * 360.0;
                wheel[0] -= turns;
                wheel[1] -= turns;
            }
        }
    }
}

/// The state the server numbers `id`.
fn state_of(id: u32) -> Option<BlockState> {
    if id >= states::FIRST {
        return states::state(id);
    }
    STATES.with_borrow(|s| s.get(&id).copied())
}

/// The states the server's next trains name.
pub fn states_from_server(host: &dyn ClientHost, data: &[u8]) {
    for (id, text) in decode_state_names(data) {
        if let Some(state) = host.block_state_id(&text) {
            STATES.with_borrow_mut(|s| s.insert(id, state));
        }
    }
}

/// A train's motion from the server (`create_engine::trains::Motion`), or its id alone: it is
/// gone.
pub fn trains_from_server(host: &dyn ClientHost, d: &[u8]) {
    let m = match Motion::decode(d) {
        Ok(m) => m,
        Err(id) => {
            if let Some(id) = id {
                trains().remove(&id);
            }
            return;
        }
    };
    let now = now(host);
    let mut trains = trains();
    if let Some(cars) = m.blocks {
        trains.insert(
            m.id,
            ClientTrain {
                cars,
                heading: m.heading,
                poses: Vec::new(),
                bogeys: Vec::new(),
                shapes: Vec::new(),
                wheels: Vec::new(),
                since: now,
            },
        );
    }
    if let Some(t) = trains.get_mut(&m.id) {
        t.poses = m.cars;
        t.shapes = m.shapes;
        t.wheels.resize(m.bogeys.len(), [0.0; 2]);
        t.bogeys = m.bogeys;
        t.since = now;
    }
}

/// Whether this client knows any train (a click has carriages to look at).
pub fn knows_trains() -> bool {
    !trains().is_empty()
}

/// A carriage's frame now: its last pose glided on for `dt` seconds.
fn frame(pose: &Pose, heading: [i32; 2], dt: f64) -> Frame {
    Frame {
        pivot: std::array::from_fn(|k| pose.at[k] + f64::from(pose.velocity[k]) * dt),
        yaw: f64::from(pose.yaw) + f64::from(pose.yaw_rate) * dt,
        pitch: f64::from(pose.pitch),
        heading,
    }
}

/// A bogey of a carriage as it stands now.
#[derive(Clone, Copy)]
pub struct Bogey {
    pub size: BogeySize,
    pub frame: Frame,
    /// Its wheels' turn (`CarriageBogey.wheelAngle`), degrees, between the last tick's and
    /// now's by the partial tick.
    pub wheel: f64,
}

/// A carriage as it stands now, for drawing it.
#[derive(Clone)]
pub struct Standing {
    pub frame: Frame,
    /// What of it shows (`portalCutoffMin`, `portalCutoffMax`).
    pub range: LocalRange,
    /// Blocks a tick it moves, in the world.
    pub per_tick: [f64; 3],
    /// `CarriageContraptionEntity.movingBackwards`: it moves against the way it faces.
    pub backwards: bool,
    /// Its bogeys, the leading one first; none where its cutoff hides one.
    pub bogeys: [Option<Bogey>; 2],
}

/// Carriage `car` of train `train` at client time `seconds` and `partial` ticks into the
/// wheels' tick, none while this client does not know it in its level.
pub fn carriage_now(train: u32, car: usize, seconds: f64, partial: f32) -> Option<Standing> {
    let trains = trains();
    let t = trains.get(&train)?;
    let dt = seconds - t.since;
    let CarPose { pose, range } = t.poses.get(car)?.as_ref()?;
    let frame = frame(pose, t.heading, dt);
    let per_tick = pose.velocity.map(|v| f64::from(v) * 0.05);
    let ahead = forward(&frame);
    let backwards = (0..3).map(|i| per_tick[i] * ahead[i]).sum::<f64>() < 0.0;
    let (first, two) = *t.shapes.get(car)?;
    let bogey = |i: usize| {
        let (size, pose) = t.bogeys.get(i)?.as_ref().copied()?;
        let [was, is] = *t.wheels.get(i)?;
        Some(Bogey {
            size,
            frame: self::frame(&pose, t.heading, dt),
            wheel: was + (is - was) * f64::from(partial),
        })
    };
    let first = usize::from(first);
    Some(Standing {
        frame,
        range: *range,
        per_tick,
        backwards,
        bogeys: [bogey(first), if two { bogey(first + 1) } else { None }],
    })
}

/// `ContraptionHandlerClient.rightClickingOnContraptionsGetsHandledLocally`'s search: the
/// carriage block of the trains this client knows that the segment from `origin` to `target`
/// hits first (`rayTraceContraption`, each carriage posed where it glides now, each block by
/// its outline), with how far along.
pub fn carriage_hit(
    host: &dyn ClientHost,
    origin: [f64; 3],
    target: [f64; 3],
) -> Option<(Target, f64)> {
    if !knows_trains() {
        return None;
    }
    let now = now(host);
    let shape = |s: u32| -> Vec<[f64; 6]> {
        state_of(s)
            .and_then(|st| st.outline(&host.block_states()).map(<[_]>::to_vec))
            .unwrap_or_default()
    };
    let trains = trains();
    let mut best: Option<(Target, f64)> = None;
    for (&train, t) in trains.iter() {
        let dt = now - t.since;
        for (c, (pose, blocks)) in t.poses.iter().zip(&t.cars).enumerate() {
            let Some(CarPose { pose, range }) = pose else {
                continue;
            };
            let f = frame(pose, t.heading, dt);
            // `ContraptionHandlerClient`: a block hidden by the portal is not hit.
            let shown: Vec<([i32; 3], u32)>;
            let blocks = if *range == LocalRange::WHOLE {
                blocks
            } else {
                shown = blocks
                    .iter()
                    .filter(|(o, _)| !range.hides(block_coord(t.heading, *o)))
                    .copied()
                    .collect();
                &shown
            };
            if let Some((local, along)) = ray_trace(&f, blocks, origin, target, shape)
                && best.is_none_or(|(_, b)| along < b)
            {
                let car = c as u16;
                best = Some((Target { train, car, local }, along));
            }
        }
    }
    best
}

/// Whether train `train`, as this client knows it, carries a steam whistle
/// (`Train.determineHonk` finding one).
pub fn has_whistle(host: &dyn ClientHost, train: u32) -> bool {
    let whistle = host.block_key("create:steam_whistle");
    trains().get(&train).is_some_and(|t| {
        t.cars
            .iter()
            .flatten()
            .any(|(_, s)| state_of(*s).is_some_and(|st| Some(st.block()) == whistle))
    })
}

/// The point of train `train` nearest `to` (`CarriageSounds`' sound location: the nearest of
/// its carriages' pivots, as each glides now).
pub fn nearest_point(host: &dyn ClientHost, train: u32, to: [f64; 3]) -> Option<[f64; 3]> {
    let now = now(host);
    let trains = trains();
    let t = trains.get(&train)?;
    let dt = now - t.since;
    t.poses
        .iter()
        .flatten()
        .map(|p| frame(&p.pose, t.heading, dt).pivot)
        .min_by(|a, b| {
            let d = |p: &[f64; 3]| (0..3).map(|i| (p[i] - to[i]).powi(2)).sum::<f64>();
            d(a).total_cmp(&d(b))
        })
}

/// For the train HUD's arrow, the carriage `at` points into as this client has it: its
/// entity's `yaw` now (`Carriage.alignEntity`: the leading bogey's way, `atan2(dz, dx) + 180`),
/// the way it faced when assembled, and the block state at the controls.
pub fn carriage_view(host: &dyn ClientHost, at: Target) -> Option<(f32, [i32; 2], BlockState)> {
    let now = now(host);
    let trains = trains();
    let t = trains.get(&at.train)?;
    let car = usize::from(at.car);
    let pose = &t.poses.get(car)?.as_ref()?.pose;
    let id = t.cars.get(car)?.iter().find(|(o, _)| *o == at.local)?.1;
    // The pose's yaw turns counterclockwise from the heading; `angle` is the same measure
    // of the heading, and `atan2(dz, dx)` its negative.
    let heading = (-t.heading[1] as f32)
        .atan2(t.heading[0] as f32)
        .to_degrees();
    let turned = pose.yaw + pose.yaw_rate * (now - t.since) as f32;
    Some((180.0 - (turned + heading), t.heading, state_of(id)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn train_with_bogey(velocity: [f32; 3]) -> ClientTrain {
        let pose = Pose {
            velocity,
            ..Pose::default()
        };
        ClientTrain {
            cars: Vec::new(),
            heading: [1, 0],
            poses: Vec::new(),
            bogeys: vec![Some((BogeySize::Small, pose))],
            shapes: Vec::new(),
            wheels: vec![[0.0; 2]],
            since: 0.0,
        }
    }

    #[test]
    fn wheels_turn_backward_by_the_distance_rolled_over_their_circumference() {
        // Forward along the heading at 20 blocks a second is one block a tick.
        let mut t = train_with_bogey([20.0, 0.0, 0.0]);
        t.roll_wheels();
        let expected = -(1.0 / BogeySize::Small.wheel_radius()).to_degrees();
        assert!((t.wheels[0][1] - expected).abs() < 1e-9);
        assert_eq!(t.wheels[0][0], 0.0);
        t.roll_wheels();
        assert!((t.wheels[0][0] - expected).abs() < 1e-9);
        assert!((t.wheels[0][1] - 2.0 * expected).abs() < 1e-9);
    }

    #[test]
    fn wheels_turn_the_other_way_when_the_bogey_runs_backward() {
        let mut t = train_with_bogey([-20.0, 0.0, 0.0]);
        t.roll_wheels();
        assert!(t.wheels[0][1] > 0.0);
    }

    #[test]
    fn a_carriage_over_a_portal_stands_with_its_cutoff_and_only_the_bogeys_it_shows() {
        let pose = |x: f64| Pose {
            at: [x, 64.0, 0.0],
            velocity: [20.0, 0.0, 0.0],
            yaw: 90.0,
            yaw_rate: 0.0,
            pitch: 0.0,
        };
        let range = LocalRange {
            min: i32::MIN,
            max: -1,
        };
        let id = 0x00C0_FFEE;
        trains().insert(
            id,
            ClientTrain {
                cars: Vec::new(),
                heading: [1, 0],
                poses: vec![Some(CarPose {
                    pose: pose(10.0),
                    range,
                })],
                // The leading bogey is over the seam and hidden (`CarriageContraptionVisual`),
                // the trailing one shows.
                bogeys: vec![None, Some((BogeySize::Large, pose(7.0)))],
                shapes: vec![(0, true)],
                wheels: vec![[0.0; 2], [-10.0, -30.0]],
                since: 100.0,
            },
        );
        // Half a second on, at 20 blocks a second, and halfway through the wheels' tick.
        let standing = carriage_now(id, 0, 100.5, 0.5);
        trains().remove(&id);
        let standing = standing.expect("the carriage is known");
        assert_eq!(standing.range, range);
        assert_eq!(standing.frame.pivot, [20.0, 64.0, 0.0]);
        assert_eq!(standing.per_tick, [1.0, 0.0, 0.0]);
        assert!(!standing.backwards);
        assert!(standing.bogeys[0].is_none());
        let trailing = standing.bogeys[1].expect("the trailing bogey shows");
        assert_eq!(trailing.size, BogeySize::Large);
        assert_eq!(trailing.frame.pivot, [17.0, 64.0, 0.0]);
        assert_eq!(trailing.wheel, -20.0);
    }
}
