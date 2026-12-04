//! A player hanging from a chain conveyor (`ChainConveyorRidingHandler`,
//! `ServerChainConveyorHandler`, `ServerSpeedProvider`, `PlayerSkyhookRenderer`). The rider's
//! client moves itself along the chain and tells its server, which keeps who hangs for each
//! client to draw.

use crate::chain_conveyor::{Stats, connection_stats, crossed, wrap_angle};
use crate::chase::ExpChase;
use crate::ejector::rotate_y;
use crate::place::{mth_cos, mth_sin};
use std::collections::BTreeMap;

/// `catchingUp`: ticks a rider may be far from the chain after getting on.
const CATCHING_UP: u8 = 20;
/// `ConnectionStats`' off-branch angle, as `updateTargetPosition` leaves a chain for a wheel.
const OFF_BRANCH: f32 = 35.0;

/// What riding reads of a chain conveyor on the client.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub speed: f32,
    pub reversed: bool,
    pub connections: Vec<[i32; 3]>,
}

/// The rider as its client sees it this tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rider {
    pub position: [f64; 3],
    /// The bounding box's height.
    pub height: f64,
    pub scale: f32,
    /// `getLookAngle`.
    pub look: [f64; 3],
    pub velocity: [f64; 3],
}

/// A tick's outcome.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// `stopRiding`.
    Stop,
    /// Nothing this tick.
    Wait,
    /// The rider's new velocity.
    Pull([f64; 3]),
}

/// The client's ride: the conveyor, the place on it (degrees round the wheel, or blocks along
/// the chain toward `connection`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Riding {
    pub conveyor: [i32; 3],
    pub chain_pos: f32,
    pub connection: Option<[i32; 3]>,
    flipped: bool,
    catching_up: u8,
}

fn add(a: [i32; 3], b: [i32; 3]) -> [i32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn normalize(v: [f64; 3]) -> [f64; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l < 1.0e-4 {
        [0.0; 3]
    } else {
        v.map(|c| c / l)
    }
}

impl Riding {
    /// `embark`, on a conveyor turning at `speed` (none when it isn't there).
    pub fn embark(
        conveyor: [i32; 3],
        chain_pos: f32,
        connection: Option<[i32; 3]>,
        speed: Option<f32>,
    ) -> Self {
        Riding {
            conveyor,
            chain_pos,
            connection,
            flipped: speed.is_some_and(|s| s < 0.0),
            catching_up: CATCHING_UP,
        }
    }

    /// `clientTick` once the rider is known to hold a rideable item and not to sneak: the
    /// conveyors are read through `view`; `server_speed` is `ServerSpeedProvider.get`.
    pub fn tick(
        &mut self,
        view: &dyn Fn([i32; 3]) -> Option<View>,
        server_speed: f32,
        rider: Rider,
    ) -> Step {
        let Some(v) = view(self.conveyor) else {
            return Step::Stop;
        };
        if self.connection.is_some_and(|k| !v.connections.contains(&k)) {
            return Step::Stop;
        }
        let chain_y = f64::from(0.5 * rider.scale);
        let at = [
            rider.position[0],
            rider.position[1] + rider.height + chain_y,
            rider.position[2],
        ];
        self.advance(&v, view, server_speed, rider.look);
        let Some(v) = view(self.conveyor) else {
            return Step::Wait;
        };
        let target = match self.connection {
            Some(k) => {
                if !v.connections.contains(&k) {
                    return Step::Wait;
                }
                let s = connection_stats(self.conveyor, k, v.reversed);
                let d = normalize([0, 1, 2].map(|i| s.end[i] - s.start[i]));
                let along = f64::from(s.length.min(self.chain_pos));
                [0, 1, 2].map(|i| s.start[i] + d[i] * along)
            }
            None => {
                let r = rotate_y([0.0, 0.25, 1.0], f64::from(self.chain_pos));
                let c = self.conveyor;
                [
                    f64::from(c[0]) + 0.5 + r[0],
                    f64::from(c[1]) + r[1],
                    f64::from(c[2]) + 0.5 + r[2],
                ]
            }
        };
        if self.catching_up > 0 {
            self.catching_up -= 1;
        }
        let diff = [0, 1, 2].map(|i| target[i] - at[i]);
        let length = (diff[0] * diff[0] + diff[1] * diff[1] + diff[2] * diff[2]).sqrt();
        if self.catching_up == 0 && (length > 3.0 || diff[1] < -1.0) {
            return Step::Stop;
        }
        Step::Pull([0, 1, 2].map(|i| rider.velocity[i] * 0.75 + diff[i] * 0.25))
    }

    /// `updateTargetPosition`.
    fn advance(
        &mut self,
        v: &View,
        view: &dyn Fn([i32; 3]) -> Option<View>,
        server_speed: f32,
        look: [f64; 3],
    ) {
        let speed = v.speed / 360.0;
        let radius = 1.5f32;
        let distance_per_tick = speed.abs();
        let degrees_per_tick = (speed / (std::f32::consts::PI * radius)) * 360.0;

        if let Some(k) = self.connection {
            let stats: Stats = connection_stats(self.conveyor, k, v.reversed);
            if self.flipped != (v.speed < 0.0) {
                self.flipped = v.speed < 0.0;
                self.conveyor = add(self.conveyor, k);
                self.chain_pos = stats.length - self.chain_pos;
                self.connection = Some(k.map(|c| -c));
                return;
            }
            self.chain_pos = (self.chain_pos + server_speed * distance_per_tick).min(stats.length);
            if self.chain_pos < stats.length {
                return;
            }
            let next = add(self.conveyor, k);
            if view(next).is_some() {
                let dir = if v.reversed { -1.0 } else { 1.0 };
                self.chain_pos = wrap_angle(stats.tangent_angle + 180.0 + 2.0 * OFF_BRANCH * dir);
                self.conveyor = next;
                self.connection = None;
            }
            return;
        }

        let previous = self.chain_pos;
        self.chain_pos = wrap_angle(self.chain_pos + server_speed * degrees_per_tick);

        let look = normalize(look);
        let mut nearest = None;
        let mut best = f64::MAX;
        for &k in &v.connections {
            let n = normalize(k.map(f64::from));
            let d: f64 = (0..3).map(|i| (n[i] - look[i]).powi(2)).sum();
            if d > best {
                continue;
            }
            nearest = Some(k);
            best = d;
        }
        let Some(k) = nearest else {
            return;
        };
        let angle = connection_stats(self.conveyor, k, v.reversed).tangent_angle;
        if !crossed(v.reversed, self.chain_pos, previous, angle) {
            return;
        }
        self.chain_pos = 0.0;
        self.connection = Some(k);
    }
}

/// `ServerChainConveyorHandler.hangingPlayers`: each hanging player's ticks to live, renewed by
/// their client every ten ticks.
#[derive(Clone, Debug, Default)]
pub struct Hanging {
    players: BTreeMap<u128, i32>,
    ticks: u64,
}

/// A hanging player's ticks to live when its client says it still hangs.
const TTL: i32 = 20;

impl Hanging {
    /// `handleTTLPacket`: whether the set changed (clients are told).
    pub fn renew(&mut self, player: u128) -> bool {
        self.players.insert(player, TTL).is_none()
    }

    /// `handleStopRidingPacket`: whether it changed.
    pub fn stop(&mut self, player: u128) -> bool {
        self.players.remove(&player).is_some_and(|ttl| ttl != 0)
    }

    /// `tick`: whether clients are told the set (every ten ticks, or when one fell off).
    pub fn tick(&mut self) -> bool {
        self.ticks += 1;
        let before = self.players.len();
        self.players.retain(|_, ttl| {
            *ttl -= 1;
            *ttl > 0
        });
        self.ticks.is_multiple_of(10) || before != self.players.len()
    }

    pub fn players(&self) -> impl Iterator<Item = u128> + '_ {
        self.players.keys().copied()
    }
}

/// `tickrateSyncTimer` (Create's default).
pub const SYNC_INTERVAL: u32 = 20;

/// `ServerSpeedProvider.serverTick`: whether clients are sent a beat this tick.
#[derive(Clone, Copy, Debug, Default)]
pub struct SpeedBeat(u32);

impl SpeedBeat {
    pub fn tick(&mut self) -> bool {
        self.0 += 1;
        if self.0 > SYNC_INTERVAL {
            self.0 = 0;
            return true;
        }
        false
    }
}

/// `ServerSpeedProvider` on the client: the server's speed as a share of the client's, from
/// how many client ticks pass between the server's beats.
#[derive(Clone, Copy, Debug)]
pub struct ServerSpeed {
    modifier: ExpChase,
    now: f64,
    timer: i32,
    initialized: bool,
}

impl Default for ServerSpeed {
    fn default() -> Self {
        ServerSpeed {
            modifier: ExpChase::starting_at(0.0, 0.0),
            now: 0.0,
            timer: 0,
            initialized: false,
        }
    }
}

impl ServerSpeed {
    /// `clientTick` (not while a single-player game is paused).
    pub fn tick(&mut self) {
        self.now += 1.0;
        self.timer += 1;
    }

    /// The server's beat (`Packet.handle`).
    pub fn beat(&mut self) {
        if !self.initialized {
            self.initialized = true;
            self.timer = 0;
            return;
        }
        let target = SYNC_INTERVAL as f32 / self.timer.max(1) as f32;
        self.modifier.chase(target.min(1.0), 0.25, self.now);
        self.timer = -1;
    }

    /// `get`.
    pub fn get(&mut self) -> f32 {
        self.modifier.shown(self.now)
    }
}

/// A model part's local pose: position (texels), rotation (radians), scale.
pub type Pose = [f32; 9];

/// The parts `setHangingPose` writes, by their vanilla names.
pub const PARTS: [&str; 6] = [
    "head",
    "body",
    "left_arm",
    "right_arm",
    "left_leg",
    "right_leg",
];

fn rad(deg: f32) -> f32 {
    deg / 180.0 * std::f32::consts::PI
}

/// `setHangingPose`: from the posed head and the bind poses of the body, arms and legs (in
/// [`PARTS`] order), their hanging poses. `left` is whether the hanging arm is the left one;
/// `time` is client ticks with the partial tick.
pub fn hanging_pose(left: bool, time: f32, parts: [Pose; 6]) -> [Pose; 6] {
    let [
        mut head,
        mut body,
        mut left_arm,
        mut right_arm,
        mut left_leg,
        mut right_leg,
    ] = parts;
    const X: usize = 0;
    const Y: usize = 1;
    const X_ROT: usize = 3;
    const Z_ROT: usize = 5;
    head[X] = 0.0;

    let main_cycle = mth_sin((f64::from((time + 10.0) * 0.3) / std::f64::consts::PI) as f32);
    let limb_cycle = mth_sin((f64::from(time * 0.3) / std::f64::consts::PI) as f32);
    let mut body_swing = rad(15.0 + main_cycle * 10.0);
    let limb_swing = rad(limb_cycle * 15.0);
    if left {
        body_swing = -body_swing;
    }
    let side = if left { -1.0 } else { 1.0 };
    body[Z_ROT] = body_swing;
    head[Z_ROT] = body_swing;

    let (sin, cos) = (mth_sin(body_swing), mth_cos(body_swing));
    let turn = |p: &mut Pose| {
        let (x, y) = (p[X], p[Y]);
        p[X] = x * cos - y * sin;
        p[Y] = x * sin + y * cos;
    };

    let (hanging, other) = if left {
        (&mut left_arm, &mut right_arm)
    } else {
        (&mut right_arm, &mut left_arm)
    };
    hanging[Y] -= 3.0;
    let (ox, oy) = (hanging[X], hanging[Y]);
    let pivot_x = ox * cos - oy * sin + side * 4.5;
    let pivot_y = ox * sin + oy * cos + 2.0;
    hanging[X_ROT] = -rad(150.0);
    hanging[Z_ROT] = side * rad(15.0);

    turn(other);
    other[Z_ROT] = side * -rad(20.0) + 0.5 * body_swing + limb_swing;

    let (leading, trailing) = if left {
        (&mut left_leg, &mut right_leg)
    } else {
        (&mut right_leg, &mut left_leg)
    };
    leading[Y] -= 0.2;
    turn(leading);
    leading[X_ROT] = -rad(25.0);
    leading[Z_ROT] = side * rad(10.0) + 0.5 * body_swing + limb_swing;
    trailing[Y] -= 0.8;
    turn(trailing);
    trailing[X_ROT] = rad(10.0);
    trailing[Z_ROT] = side * -rad(10.0) + 0.5 * body_swing + limb_swing;

    for p in [&mut head, &mut body, other, leading, trailing] {
        p[X] -= pivot_x;
        p[Y] -= pivot_y;
    }
    [head, body, left_arm, right_arm, left_leg, right_leg]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conveyors(speed: f32) -> impl Fn([i32; 3]) -> Option<View> {
        move |p| match p {
            [0, 0, 0] => Some(View {
                speed,
                reversed: false,
                connections: vec![[0, 0, 8]],
            }),
            [0, 0, 8] => Some(View {
                speed,
                reversed: false,
                connections: vec![[0, 0, -8]],
            }),
            _ => None,
        }
    }

    fn rider_at(at: [f64; 3]) -> Rider {
        Rider {
            position: [at[0], at[1] - 2.3, at[2]],
            height: 1.8,
            scale: 1.0,
            look: [0.0, 0.0, 1.0],
            velocity: [0.0; 3],
        }
    }

    #[test]
    fn a_rider_moves_along_the_chain_at_the_conveyors_speed() {
        let view = conveyors(64.0);
        let mut r = Riding::embark([0, 0, 0], 2.0, Some([0, 0, 8]), Some(64.0));
        let s = connection_stats([0, 0, 0], [0, 0, 8], false);
        let step = r.tick(&view, 1.0, rider_at(s.start));
        assert!((r.chain_pos - (2.0 + 64.0 / 360.0)).abs() < 1e-5);
        let Step::Pull(v) = step else {
            panic!("{step:?}")
        };
        assert!(v[2] > 0.0, "pulled along the chain: {v:?}");
    }

    #[test]
    fn the_end_of_a_chain_hands_the_rider_to_the_next_wheel() {
        let view = conveyors(64.0);
        let s = connection_stats([0, 0, 0], [0, 0, 8], false);
        let mut r = Riding::embark([0, 0, 0], s.length - 0.01, Some([0, 0, 8]), Some(64.0));
        r.tick(&view, 1.0, rider_at(s.end));
        assert_eq!(r.conveyor, [0, 0, 8]);
        assert_eq!(r.connection, None);
        assert_eq!(r.chain_pos, wrap_angle(s.tangent_angle + 180.0 + 70.0));
    }

    #[test]
    fn a_reversed_conveyor_turns_the_rider_round_on_its_chain() {
        let view = conveyors(-64.0);
        let s = connection_stats([0, 0, 0], [0, 0, 8], false);
        let mut r = Riding::embark([0, 0, 0], 2.0, Some([0, 0, 8]), Some(64.0));
        r.tick(&view, 1.0, rider_at(s.start));
        assert_eq!(r.conveyor, [0, 0, 8]);
        assert_eq!(r.connection, Some([0, 0, -8]));
        assert!((r.chain_pos - (s.length - 2.0)).abs() < 1e-5);
    }

    #[test]
    fn a_rider_too_far_from_the_chain_lets_go_once_caught_up() {
        let view = conveyors(0.0);
        let mut r = Riding::embark([0, 0, 0], 2.0, Some([0, 0, 8]), Some(0.0));
        let far = rider_at([0.5, 10.0, 0.5]);
        for _ in 0..19 {
            assert!(matches!(r.tick(&view, 1.0, far), Step::Pull(_)));
        }
        assert_eq!(r.tick(&view, 1.0, far), Step::Stop);
    }

    #[test]
    fn a_missing_chain_or_conveyor_ends_the_ride() {
        let view = conveyors(0.0);
        let mut r = Riding::embark([0, 0, 0], 2.0, Some([0, 0, 5]), Some(0.0));
        assert_eq!(r.tick(&view, 1.0, rider_at([0.0; 3])), Step::Stop);
        let mut r = Riding::embark([9, 9, 9], 0.0, None, None);
        assert_eq!(r.tick(&view, 1.0, rider_at([0.0; 3])), Step::Stop);
    }

    #[test]
    fn a_wheel_rider_leaves_on_the_chain_looked_along() {
        let view = conveyors(360.0);
        let angle = connection_stats([0, 0, 0], [0, 0, 8], false).tangent_angle;
        let mut r = Riding::embark([0, 0, 0], wrap_angle(angle - 10.0), None, Some(360.0));
        let mut left = false;
        for _ in 0..200 {
            r.tick(&view, 1.0, rider_at([0.5, 0.25, 1.5]));
            if r.connection.is_some() {
                left = true;
                break;
            }
        }
        assert!(left);
        assert_eq!(r.connection, Some([0, 0, 8]));
    }

    #[test]
    fn hanging_players_expire_without_renewal() {
        let mut h = Hanging::default();
        assert!(h.renew(7));
        assert!(!h.renew(7));
        for _ in 0..19 {
            h.tick();
        }
        assert_eq!(h.players().count(), 1);
        assert!(h.tick());
        assert_eq!(h.players().count(), 0);
        assert!(!h.stop(7));
        h.renew(8);
        assert!(h.stop(8));
    }

    #[test]
    fn the_client_measures_the_servers_speed_between_beats() {
        let mut s = ServerSpeed::default();
        assert_eq!(s.get(), 0.0);
        s.beat();
        let mut beat = SpeedBeat::default();
        for _ in 0..200 {
            if beat.tick() {
                s.beat();
            }
            s.tick();
        }
        assert!((s.get() - 1.0).abs() < 1e-3, "{}", s.get());
    }

    #[test]
    fn the_hanging_arm_reaches_up_and_the_body_hangs_below_it() {
        let bind = |x: f32, y: f32| [x, y, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        let parts = [
            bind(0.0, 0.0),
            bind(0.0, 0.0),
            bind(5.0, 2.0),
            bind(-5.0, 2.0),
            bind(1.9, 12.0),
            bind(-1.9, 12.0),
        ];
        let p = hanging_pose(false, 0.0, parts);
        assert!((p[3][3] + rad(150.0)).abs() < 1e-6);
        assert!(p[1][5] > 0.0);
        // Java at time 0: bodySwing 23.16°, the arm's pivot (0.298, -0.884) moves to the origin.
        assert!(
            (p[0][0] + 0.2962).abs() < 1e-3 && (p[0][1] - 0.8859).abs() < 1e-3,
            "{:?}",
            p[0]
        );
        let l = hanging_pose(true, 0.0, parts);
        assert!((l[2][3] + rad(150.0)).abs() < 1e-6);
        assert!(l[1][5] < 0.0);
    }
}
