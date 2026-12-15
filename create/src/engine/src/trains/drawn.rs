//! A carriage as a client has it between the server's messages (`CarriageSyncData.approach`,
//! `CarriageContraptionEntity.tickContraption` on a client): it moves a step each tick, and what a
//! message corrects is closed over the ticks after it. Create's client trails its server by those
//! ticks; here it runs on along the motion the message gives.

use super::motion::Pose;
use crate::bezier::Vec3;

/// Where a carriage or a bogey stands, its yaw and pitch in degrees.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Stance {
    pub at: Vec3,
    pub yaw: f64,
    pub pitch: f64,
}

impl Stance {
    /// `self` with `share` of `other` added.
    fn plus(&self, other: &Stance, share: f64) -> Stance {
        Stance {
            at: [0, 1, 2].map(|i| self.at[i] + other.at[i] * share),
            yaw: self.yaw + other.yaw * share,
            pitch: self.pitch + other.pitch * share,
        }
    }

    /// What `self` is off `other`, the short way round.
    fn minus(&self, other: &Stance) -> Stance {
        let turn = |a: f64, b: f64| (a - b + 540.0).rem_euclid(360.0) - 180.0;
        Stance {
            at: [0, 1, 2].map(|i| self.at[i] - other.at[i]),
            yaw: turn(self.yaw, other.yaw),
            pitch: turn(self.pitch, other.pitch),
        }
    }
}

impl Pose {
    /// Where it is `ticks` after its message's tick, or before.
    fn after(&self, ticks: f64) -> Stance {
        let last = self.steps.len() - 1;
        let mut to = Stance {
            at: self.at,
            yaw: f64::from(self.yaw),
            pitch: f64::from(self.pitch),
        };
        for (i, s) in self.steps.iter().enumerate() {
            let from = if i == 0 {
                ticks
            } else {
                (ticks - i as f64).max(0.0)
            };
            let step = Stance {
                at: s.by.map(f64::from),
                yaw: f64::from(s.yaw),
                pitch: f64::from(s.pitch),
            };
            to = to.plus(&step, if i == last { from } else { from.min(1.0) });
        }
        to
    }
}

/// The carriage entity's update interval, over which its client closes a correction.
const APPROACH_TICKS: f64 = 3.0;

/// `CarriageSyncData.getDistanceTo`: one further off than this is put where the message has it.
const FARTHEST: f64 = 32.0;

/// The ticks since message `tick` for a client that was `elapsed` ticks past message `last`: its
/// own clock runs on, within a tick of the server's, so that a message that comes early or late
/// moves nothing.
pub fn elapsed_since(tick: u32, last: u32, elapsed: f64) -> f64 {
    let between = tick.wrapping_sub(last).cast_signed();
    (elapsed - f64::from(between)).clamp(-1.0, 1.0)
}

/// A carriage or a bogey, at the client's last tick and the one before.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drawn {
    pose: Pose,
    elapsed: f64,
    /// What it stood off the message's motion as that came, and the share of it left.
    off: Stance,
    left: f64,
    last: Stance,
    now: Stance,
}

impl Drawn {
    /// One first told of by `pose`, `elapsed` ticks ago.
    pub fn new(pose: Pose, elapsed: f64) -> Drawn {
        let now = pose.after(elapsed);
        Drawn {
            pose,
            elapsed,
            off: Stance::default(),
            left: 0.0,
            last: now,
            now,
        }
    }

    /// A message gives its motion anew, as of `elapsed` ticks ago.
    pub fn correct(&mut self, pose: Pose, elapsed: f64) {
        // Held against it at the message's tick if that is still to come: the way up to there is no
        // part of the message.
        let ahead = (-elapsed).max(0.0);
        let was = self.pose.after(self.elapsed + ahead);
        let was = was.plus(&self.off, self.left);
        let off = was.minus(&pose.after(elapsed + ahead));
        if off.at.iter().map(|v| v * v).sum::<f64>() > FARTHEST * FARTHEST {
            *self = Drawn::new(pose, elapsed);
            return;
        }
        self.pose = pose;
        self.elapsed = elapsed;
        self.off = off;
        self.left = 1.0;
    }

    /// A client tick, `elapsed` ticks after the message.
    pub fn tick(&mut self, elapsed: f64) {
        self.elapsed = elapsed;
        self.left = (self.left - 1.0 / APPROACH_TICKS).max(0.0);
        let now = self.pose.after(elapsed).plus(&self.off, self.left);
        self.last = now.plus(&self.now.minus(&now), 1.0);
        self.now = now;
    }

    /// Where it is drawn at `partial` into the frames after the tick.
    pub fn at(&self, partial: f64) -> Stance {
        self.last.plus(&self.now.minus(&self.last), partial)
    }

    /// Blocks a tick it moves.
    pub fn per_tick(&self) -> Vec3 {
        self.pose.steps[0].by.map(f64::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::track::TrackShape;
    use crate::track_curves::{Curves, Saved};
    use crate::trains::geometry::distance;
    use crate::trains::test_support::{assemble, at, l_curves, l_shape, line};
    use crate::trains::{MOTION_UPDATE_TICKS, Motion, Railway, Step, yaw_pitch};
    use std::collections::HashMap;

    /// East along x, then four blocks up over the next twenty, then on.
    fn ramp() -> (Railway, Curves) {
        let mut r = Railway::default();
        let mut t = HashMap::new();
        line(&mut t, [-40, 64, 0], [1, 0, 0], 43, TrackShape::Xo);
        line(&mut t, [22, 68, 0], [1, 0, 0], 43, TrackShape::Xo);
        for (p, s) in t {
            r.set_track(at(p), s);
        }
        let mut c = Curves::default();
        c.add(Saved {
            from: [2, 64, 0],
            to: [22, 68, 0],
            starts: [[3.0, 64.0, 0.5], [22.0, 68.0, 0.5]],
            axes: [[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0]],
            normals: [[0.0, 1.0, 0.0]; 2],
            girder: false,
        });
        (r, c)
    }

    /// A train's trip to `to`, for each tick the carriage as the server has it and as a client,
    /// told of it as it is `due`, draws it.
    fn trip(mut r: Railway, curves: &Curves, to: [i32; 3]) -> Vec<(Stance, Stance)> {
        r.add_station(at(to));
        r.ensure(std::iter::once((0, curves)));
        let i = assemble(&mut r, &[[-30, 64, 0]], [1.0, 0.0, 0.0]);
        let to = r.station_index(at(to)).unwrap();
        assert!(r.navigate(i, &[to]));
        let pose = |m: &Motion| m.cars[0].unwrap().pose;
        let first = r.trains[i].motion(&r.net, 0, false, 0);
        let (mut drawn, mut told, mut elapsed) = (Drawn::new(pose(&first), 0.0), 0, 0.0);
        let (mut events, mut out) = (Vec::new(), Vec::new());
        for tick in 1.. {
            events.clear();
            r.tick(&mut events);
            let t = &mut r.trains[i];
            let (pivot, front) = t.train.level_pose(&r.net.graph, 0, 0, t.heading).unwrap();
            let (yaw, pitch) = yaw_pitch(front, t.heading);
            if events.iter().any(|e| t.due(&r.net, tick, e)) {
                let m = t.motion(&r.net, tick, false, 0);
                t.sent(tick, &m);
                elapsed = elapsed_since(m.tick, told, elapsed);
                told = m.tick;
                drawn.correct(pose(&m), elapsed);
            }
            let server = Stance {
                at: pivot,
                yaw,
                pitch,
            };
            elapsed += 1.0;
            drawn.tick(elapsed);
            out.push((server, drawn.at(1.0)));
            if t.train.at_station.is_some() && tick > 100 {
                break;
            }
            assert!(tick < 3000, "it arrives");
        }
        out
    }

    fn steps(trip: &[(Stance, Stance)]) -> Vec<f64> {
        trip.windows(2)
            .map(|w| distance(w[0].1.at, w[1].1.at))
            .collect()
    }

    #[test]
    fn a_client_has_a_train_on_a_curve_and_a_ramp_where_the_server_has_it() {
        let (r, c) = ramp();
        let runs = [
            trip(r, &c, [60, 68, 0]),
            trip(l_shape(), &l_curves(), [11, 64, 45]),
        ];
        assert!(runs[0].iter().any(|t| t.0.pitch > 10.0));
        assert!(runs[1].iter().any(|t| t.0.yaw < -80.0));
        for (n, run) in runs.iter().enumerate() {
            for (tick, (server, client)) in run.iter().enumerate() {
                let off = server.minus(client);
                assert!(distance(off.at, [0.0; 3]) < 0.08, "{n}, {tick}: {off:?}");
                assert!(
                    off.yaw.abs() < 0.3 && off.pitch.abs() < 0.3,
                    "{n}, {tick}: {off:?}"
                );
            }
        }
    }

    #[test]
    fn a_train_that_changes_speed_moves_by_steps_that_change_as_little() {
        let (r, c) = ramp();
        let steps = steps(&trip(r, &c, [60, 68, 0]));
        assert!(steps.iter().any(|s| *s > 0.7));
        for (tick, w) in steps.windows(2).enumerate() {
            assert!((w[1] - w[0]).abs() < 0.05, "{tick}: {w:?}");
        }
    }

    fn along(by: [f32; 3]) -> [Step; MOTION_UPDATE_TICKS as usize] {
        [Step {
            by,
            ..Step::default()
        }; MOTION_UPDATE_TICKS as usize]
    }

    fn east(x: f64) -> Pose {
        Pose {
            at: [x, 64.0, 0.0],
            steps: along([1.0, 0.0, 0.0]),
            ..Pose::default()
        }
    }

    #[test]
    fn a_message_that_comes_a_tick_late_moves_nothing() {
        let (mut d, mut elapsed, mut tick) = (Drawn::new(east(0.0), 0.0), 0.0, 0);
        for client in 1..20_u32 {
            let late = client % 5 == 0;
            if !late {
                elapsed = elapsed_since(client, tick, elapsed);
                tick = client;
                d.correct(east(f64::from(client)), elapsed);
            }
            let before = d.at(1.0).at[0];
            elapsed += 1.0;
            d.tick(elapsed);
            assert!((d.at(1.0).at[0] - before - 1.0).abs() < 1.0e-9, "{client}");
            assert_eq!(d.at(0.0).at[0], before);
        }
        assert_eq!(elapsed_since(100, 2, 5.0), -1.0);
    }

    #[test]
    fn a_correction_is_closed_over_three_ticks() {
        let mut d = Drawn::new(east(0.0), 0.0);
        let pose = Pose {
            yaw: 179.0,
            ..east(3.0)
        };
        d.correct(
            Pose {
                yaw: -179.0,
                ..pose
            },
            0.0,
        );
        let x: Vec<f64> = (1..=4)
            .map(|t| {
                d.tick(f64::from(t));
                d.at(1.0).at[0]
            })
            .collect();
        for (x, at) in x.iter().zip([2.0, 4.0, 6.0, 7.0]) {
            assert!((x - at).abs() < 1.0e-9, "{x} {at}");
        }
        // The short way round, between frames too.
        d.correct(pose, 4.0);
        d.tick(5.0);
        assert!(d.at(0.0).minus(&d.at(0.5)).yaw.abs() < 1.0);
        assert!((d.at(0.0).yaw - d.at(0.5).yaw).abs() < 1.0);
        d.correct(east(500.0), 0.0);
        assert_eq!(d.at(0.0), d.at(1.0));
        assert_eq!(d.at(1.0).at[0], 500.0);
    }
}
