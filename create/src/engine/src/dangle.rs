//! How a package hangs from a chain on a client (`ChainConveyorBlockEntity.tickBoxVisuals`,
//! `ChainConveyorPackagePhysicsData`): its box is dragged after the point it hangs from, and the
//! two of them lean by how far it lags.

use crate::arm::{angle_lerp, shortest_angle_diff};

/// `ticksUntilExpired`: one not seen for longer starts over.
pub const EXPIRES: i64 = 30;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Tick {
    target: [f64; 3],
    pos: [f64; 3],
    yaw: f32,
}

/// A package's `ChainConveyorPackagePhysicsData`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dangle {
    prev: Tick,
    now: Tick,
    motion: [f64; 3],
    /// The tick `now` is of.
    pub tick: i64,
}

/// A package as it is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hanging {
    /// Where it hangs (`targetPosition`), its box 10/16 over it.
    pub target: [f64; 3],
    /// Where its box is, for the light.
    pub pos: [f64; 3],
    /// Its turn about up, then its leans about z and x, in degrees.
    pub yaw: f32,
    pub lean: [f32; 2],
}

impl Dangle {
    /// A package first seen in tick `tick`, its place on the chain `at`.
    pub fn new(at: [f64; 3], yaw: f32, tick: i64) -> Self {
        let target = under(at);
        let still = Tick {
            target,
            pos: target,
            yaw: 0.0,
        };
        let now = Tick {
            yaw: angle_lerp(0.25, 0.0, yaw),
            ..still
        };
        Dangle {
            prev: still,
            now,
            motion: [0.0; 3],
            tick,
        }
    }

    /// Ticks up to `tick`, the package at `at` (by the tick) and turned to `yaw`.
    pub fn run(&mut self, tick: i64, at: impl Fn(i64) -> ([f64; 3], f32)) {
        if tick - self.tick > EXPIRES || tick < self.tick {
            let (p, yaw) = at(tick);
            *self = Dangle::new(p, yaw, tick);
        }
        while self.tick < tick {
            self.tick += 1;
            let (p, yaw) = at(self.tick);
            self.step(p, yaw);
        }
    }

    fn step(&mut self, at: [f64; 3], yaw: f32) {
        self.prev = self.now;
        let mut pos = self.now.pos;
        let lag = [0, 1, 2].map(|i| pos[i] - at[i]);
        let far = lag.iter().map(|v| v * v).sum::<f64>().sqrt();
        if far > 1.5 {
            pos = [0, 1, 2].map(|i| at[i] + lag[i] / far * 1.5);
        }
        for i in 0..3 {
            let fall = if i == 1 { -0.25 } else { 0.0 };
            self.motion[i] = (self.motion[i] + fall) * 0.75 + (at[i] - pos[i]) * 0.25;
            pos[i] += self.motion[i];
        }
        self.now = Tick {
            target: under(at),
            pos,
            yaw: angle_lerp(0.25, self.now.yaw, yaw),
        };
    }

    /// As it hangs `partial` of a tick on (`ChainConveyorRenderer.renderBox`).
    pub fn hanging(&self, partial: f32) -> Hanging {
        let t = f64::from(partial);
        let between = |a: [f64; 3], b: [f64; 3]| [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t);
        let target = between(self.prev.target, self.now.target);
        let pos = between(self.prev.pos, self.now.pos);
        let yaw = angle_lerp(partial, self.prev.yaw, self.now.yaw);
        let d = [
            target[0] - pos[0],
            target[1] + 0.5 - pos[1],
            target[2] - pos[2],
        ];
        let (s, c) = f64::from(-yaw).to_radians().sin_cos();
        let (x, y, z) = (d[0] * c + d[2] * s, d[1], d[2] * c - d[0] * s);
        let lean = |a: f64| {
            let half = shortest_angle_diff(0.0, a.atan2(y).to_degrees() as f32) / 2.0;
            half.clamp(-25.0, 25.0)
        };
        Hanging {
            target,
            pos,
            yaw,
            lean: [lean(-x), lean(z)],
        }
    }
}

/// The point 9/16 under a package's place on the chain (`targetPos`).
fn under(at: [f64; 3]) -> [f64; 3] {
    [at[0], at[1] - 9.0 / 16.0, at[2]]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_at_rest_hangs_straight_down() {
        let at = |_| ([4.0, 70.0, -3.0], 90.0);
        let mut d = Dangle::new(at(0).0, 90.0, 0);
        for t in 1..200 {
            d.run(t, at);
        }
        let h = d.hanging(0.5);
        assert_eq!(h.target, [4.0, 70.0 - 9.0 / 16.0, -3.0]);
        assert!(h.lean.iter().all(|l| l.abs() < 0.01), "{h:?}");
        assert!((h.yaw - 90.0).abs() < 0.01);
        assert!((h.pos[1] - 69.25).abs() < 1e-6);
    }

    #[test]
    fn one_leans_as_it_sets_off_and_the_other_way_as_it_stops() {
        // Along x at a tenth of a block a tick from tick 20 to tick 60, its face to z.
        let at = |t: i64| ([(t.clamp(20, 60) - 20) as f64 * 0.1, 0.0, 0.0], 0.0);
        let mut d = Dangle::new(at(0).0, 0.0, 0);
        let leans: Vec<[f32; 2]> = (1..90)
            .map(|t| {
                d.run(t, at);
                d.hanging(1.0).lean
            })
            .collect();
        let x = |t: usize| leans[t - 1][0];
        assert!(
            x(21) < -2.0 && x(22) < -2.0,
            "it trails: {} {}",
            x(21),
            x(22)
        );
        assert!(x(59).abs() < 0.05, "it catches up: {}", x(59));
        assert!(
            x(61) > 2.0 && x(62) > 2.0,
            "it swings on: {} {}",
            x(61),
            x(62)
        );
        assert!(leans.iter().all(|l| l[1].abs() < 1e-4));
    }

    #[test]
    fn one_unseen_for_long_starts_over() {
        let mut d = Dangle::new([0.0; 3], 0.0, 0);
        d.run(100, |_| ([50.0, 0.0, 0.0], 0.0));
        assert_eq!(d, Dangle::new([50.0, 0.0, 0.0], 0.0, 100));
    }
}
