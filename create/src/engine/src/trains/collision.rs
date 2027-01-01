//! Trains meeting (`Train.collideWithOtherTrains`, `Train.findCollidingTrain`, `VecHelper`), and what
//! a carriage's run-over does to the entity (`ContraptionCollider.handleDamageFromTrain`).

use super::geometry::{distance, length, sub, unit};
use super::railway::Railway;
use super::train::Train;
use crate::bezier::Vec3;

/// What a player did themselves of `went`, the move their client told of: a client pushes its player out
/// of a carriage, so along with it, before the server finds them in its way.
pub fn unpushed(went: Vec3, carriage: Vec3) -> Vec3 {
    let own: Vec3 = std::array::from_fn(|i| went[i] - carriage[i]);
    if length(own) < length(went) {
        own
    } else {
        went
    }
}

/// `ContraptionCollider.handleDamageFromTrain`'s ending: the motion of an entity a carriage runs
/// over. `entity` is its motion, `carriage` the carriage's, `damage` the damage done (the length
/// of the difference of the two, doubled for a monster): the entity's motion, plus the carriage's
/// direction along the ground and a quarter up, scaled by four times the damage, plus the
/// difference, and `VecHelper.clamp(.., 3)`: no longer than 3.
pub fn run_over_motion(entity: Vec3, carriage: Vec3, damage: f64) -> Vec3 {
    let flat = length([carriage[0], 0.0, carriage[2]]);
    // `Vec3.normalize`: zero for a vector with no length.
    let along: Vec3 = if flat < 1.0e-5 {
        [0.0; 3]
    } else {
        [carriage[0] / flat, 0.0, carriage[2] / flat]
    };
    let added: Vec3 = std::array::from_fn(|i| {
        let up = if i == 1 { 0.25 } else { 0.0 };
        entity[i] + (along[i] + up) * damage * 4.0 + (carriage[i] - entity[i])
    });
    let long = length(added);
    if long > 3.0 {
        added.map(|v| v / long * 3.0)
    } else {
        added
    }
}

/// `VecHelper.intersect` in the plane across `Axis.Y`: how far along `r` from `p1` and along
/// `s` from `p2` the two lines meet; None when parallel.
fn intersect_xz(p1: Vec3, p2: Vec3, r: Vec3, s: Vec3) -> Option<[f64; 2]> {
    let q = sub(p2, p1);
    let rcs = r[0] * s[2] - r[2] * s[0];
    if rcs.abs() < 1.0e-5 {
        return None;
    }
    let t = (q[0] * s[2] - q[2] * s[0]) / rcs;
    let u = (q[0] * r[2] - q[2] * r[0]) / rcs;
    Some([t, u])
}

/// `VecHelper.intersectSphere`: where the line from `origin` along unit `d` leaves the sphere.
fn intersect_sphere(origin: Vec3, d: Vec3, centre: Vec3, radius: f64) -> Option<Vec3> {
    let diff = sub(origin, centre);
    let along = d[0] * diff[0] + d[1] * diff[1] + d[2] * diff[2];
    let delta = along * along - (length(diff).powi(2) - radius * radius);
    if delta < 0.0 {
        return None;
    }
    let t = -along + delta.sqrt();
    Some(std::array::from_fn(|i| origin[i] + d[i] * t))
}

/// From one of a train's wheels to the next, in a level.
type Stretch = (usize, Vec3, Vec3);

fn stretches(train: &Train, g: &crate::graph::Graph) -> Vec<Stretch> {
    let wheels = if train.bound {
        train.points.len()
    } else {
        train.placed.len()
    };
    let wheels: Vec<_> = (0..wheels).map(|i| train.wheel(g, i)).collect();
    let to_next = |(i, a): (usize, &super::train::Wheel)| {
        let b = wheels.get(i + 1).filter(|b| b.dim == a.dim).unwrap_or(a);
        (a.dim, a.at, b.at)
    };
    wheels.iter().enumerate().map(to_next).collect()
}

/// The square of the least distance between two stretches.
fn apart_squared([a, a2]: [Vec3; 2], [b, b2]: [Vec3; 2]) -> f64 {
    let dot = |u: Vec3, v: Vec3| u[0] * v[0] + u[1] * v[1] + u[2] * v[2];
    let (u, v, w) = (sub(a2, a), sub(b2, b), sub(a, b));
    let (uu, uv, vv, uw, vw) = (dot(u, u), dot(u, v), dot(v, v), dot(u, w), dot(v, w));
    let across = uu * vv - uv * uv;
    let at = |s: f64, t: f64| {
        let d: Vec3 = std::array::from_fn(|i| w[i] + u[i] * s - v[i] * t);
        dot(d, d)
    };
    let share = |a: f64, b: f64| {
        if b > 0.0 {
            (a / b).clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    let mut least = f64::MAX;
    if across > 1.0e-9 {
        let (s, t) = ((uv * vw - vv * uw) / across, (uu * vw - uv * uw) / across);
        if (0.0..=1.0).contains(&s) && (0.0..=1.0).contains(&t) {
            least = at(s, t);
        }
    }
    for s in [0.0, 1.0] {
        least = least.min(at(s, share(vw + uv * s, vv)));
        least = least.min(at(share(uv * s - uw, uu), s));
    }
    least
}

/// `Train.findCollidingTrain`'s test of one stretch of another train (`start2` to `end2`)
/// against the moving one's front (`start` to `end`): where they meet.
fn stretch_hit(start: Vec3, end: Vec3, start2: Vec3, end2: Vec3) -> Option<Vec3> {
    if (end[1] < end2[1] - 3.0 || end2[1] < end[1] - 3.0)
        && (start[1] < start2[1] - 3.0 || start2[1] < start[1] - 3.0)
    {
        return None;
    }
    let diff = sub(end, start);
    let diff2 = sub(end2, start2);
    let (n, n2) = (unit(diff), unit(diff2));
    let hit = match intersect_xz(start, start2, n, n2) {
        Some(h) => h,
        None => {
            let sphere = intersect_sphere(start2, n2, start, 0.125)?;
            let toward = unit(sub(sphere, start2));
            if ((n2[0] * toward[0] + n2[1] * toward[1] + n2[2] * toward[2]) - 1.0).abs() > 1.0e-5 {
                return None;
            }
            [
                distance(sphere, start) - 0.125,
                distance(sphere, start2) - 0.125,
            ]
        }
    };
    if hit[0] > length(diff) || hit[1] > length(diff2) || hit[0] < 0.0 || hit[1] < 0.0 {
        return None;
    }
    Some(std::array::from_fn(|i| start[i] + n[i] * hit[0]))
}

/// Two trains met (`Train.collideWithOtherTrains`): both crashed; where, and how fast together.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crash {
    pub trains: [u32; 2],
    /// The level it happened in.
    pub dim: usize,
    pub at: Vec3,
    pub combined_speed: f64,
    /// Whether each was driven backwards this tick (`backwardsDriver`).
    pub backwards: [bool; 2],
}

impl Railway {
    /// `Train.findCollidingTrain`: the train other than `me` whose carriages, or the gaps between
    /// them, the stretch from `start` to `end` in level `dim` meets, and where.
    pub(super) fn meets(
        &self,
        me: usize,
        dim: usize,
        start: Vec3,
        end: Vec3,
    ) -> Option<(usize, Vec3)> {
        let g = &self.net.graph;
        'trains: for (j, other) in self.trains.iter().enumerate() {
            let o = &other.train;
            if j == me || o.presence.is_empty() {
                continue;
            }
            let mut last: Option<Vec3> = None;
            for k in 0..o.carriages.len() {
                if o.ends_dim(g, k) != Some(dim) {
                    continue;
                }
                let (start2, end2) = o.carriage_ends(g, k);
                let near = distance(start2, start).min(distance(end2, start));
                if near > f64::from(self.assembly_length.0) {
                    continue 'trains;
                }
                // The gap from the carriage before, then the carriage itself.
                let gap = last.and_then(|l| stretch_hit(start, end, l, start2));
                last = Some(end2);
                if let Some(at) = gap.or_else(|| stretch_hit(start, end, start2, end2)) {
                    return Some((j, at));
                }
            }
        }
        None
    }

    /// Whether another train stands within `near` blocks of where `train` would, or one under way
    /// within `moving`: a train that only now comes onto the track is put nowhere near one.
    pub fn another_near(&self, train: &Train, near: f64, moving: f64) -> bool {
        let g = &self.net.graph;
        let own = stretches(train, g);
        self.trains.iter().any(|t| {
            let near = match t.train.running_speed() {
                0.0 => near,
                _ => moving,
            };
            let theirs = stretches(&t.train, g);
            let meets = |a: &Stretch, b: &Stretch| {
                a.0 == b.0 && apart_squared([a.1, a.2], [b.1, b.2]) < near * near
            };
            own.iter().any(|a| theirs.iter().any(|b| meets(a, b)))
        })
    }

    /// `Train.collideWithOtherTrains` for each moving train on the track: the stretch of its
    /// carriage at the front of its run (its leading wheel to its trailing one, or the other
    /// way running backwards) against every other train's carriages and the gaps between them;
    /// meeting one, both crash (`crash`). Each train's `backwards` is spent here
    /// (`backwardsDriver = null`).
    pub(super) fn collide(&mut self) {
        let g = &self.net.graph;
        let mut crashes = Vec::new();
        for i in 0..self.trains.len() {
            let t = &self.trains[i].train;
            if t.running_speed() == 0.0 || t.carriages.is_empty() {
                continue;
            }
            let c = if t.speed < 0.0 {
                t.carriages.len() - 1
            } else {
                0
            };
            let Some(dim) = t.ends_dim(g, c) else {
                continue;
            };
            let (lead, trail) = t.carriage_ends(g, c);
            let (start, end) = if t.speed < 0.0 {
                (trail, lead)
            } else {
                (lead, trail)
            };
            if let Some((j, at)) = self.meets(i, dim, start, end) {
                crashes.push((i, j, at, dim));
            }
        }
        for (i, j, at, dim) in crashes {
            if self.trains[i].train.derailed {
                continue;
            }
            let combined = self.trains[i].train.speed.abs() + self.trains[j].train.speed.abs();
            let backwards = [
                self.trains[i].train.backwards,
                self.trains[j].train.backwards,
            ];
            self.trains[i].train.crash();
            self.trains[j].train.crash();
            self.trains[i].runtime.interrupted();
            self.trains[j].runtime.interrupted();
            self.crashes.push(Crash {
                trains: [self.trains[i].id, self.trains[j].id],
                dim,
                at,
                combined_speed: combined,
                backwards,
            });
        }
        for t in &mut self.trains {
            t.train.backwards = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::network::Place;
    use crate::track::TrackShape;
    use crate::track_curves::Curves;
    use crate::trains::test_support::{assemble, portal_railway, push, straight};
    use crate::trains::train::{Train, TrainOnTrack};

    #[test]
    fn a_run_over_pushes_by_the_damage_and_no_more_than_three() {
        // A carriage at 0.5 a tick over an entity at rest: damage 0.5, so (1, .25, 0) * 2 + (.5, 0, 0).
        let slow = super::run_over_motion([0.0; 3], [0.5, 0.0, 0.0], 0.5);
        assert_eq!(slow, [2.5, 0.5, 0.0]);
        // At 1 a tick it would be (5, 1, 0): cut to 3 along the same line.
        let fast = super::run_over_motion([0.0; 3], [1.0, 0.0, 0.0], 1.0);
        let long = 26.0_f64.sqrt();
        assert!((fast[0] - 3.0 * 5.0 / long).abs() < 1e-12);
        assert!((fast[1] - 3.0 / long).abs() < 1e-12);
        assert_eq!(fast[2], 0.0);
        // The entity's own motion and the difference are in it: (0, .5, 0) + (0, .5, 2) + (0, -.5, .5).
        let moving = super::run_over_motion([0.0, 0.5, 0.0], [0.0, 0.0, 0.5], 0.5);
        assert_eq!(moving, [0.0, 0.5, 2.5]);
    }

    #[test]
    fn stretches_are_as_far_apart_as_their_nearest_points() {
        let apart = |a, b| super::apart_squared(a, b).sqrt();
        let line = [[0.0; 3], [10.0, 0.0, 0.0]];
        let over = [[5.0, 3.0, -5.0], [5.0, 3.0, 5.0]];
        assert_eq!(apart(line, over), 3.0);
        assert_eq!(apart(line, [[4.0, 0.0, 2.0], [20.0, 0.0, 2.0]]), 2.0);
        assert_eq!(apart(line, [[13.0, 0.0, 4.0], [20.0, 0.0, 4.0]]), 5.0);
        assert_eq!(apart(line, [[-3.0, 4.0, 0.0]; 2]), 5.0);
        assert_eq!(apart([[1.0; 3]; 2], [[1.0; 3]; 2]), 0.0);
    }

    #[test]
    fn a_train_that_comes_is_kept_off_others_and_far_from_moving_ones() {
        let mut r = straight(60);
        r.ensure([(0, &Curves::default())].into_iter());
        let i = assemble(&mut r, &[[40, 64, 0], [33, 64, 0]], [1.0, 0.0, 0.0]);
        let on = |r: &crate::trains::Railway, x: i32| {
            let at = Place {
                dim: 0,
                pos: [x, 64, 0],
            };
            Train::on_bogeys(&r.net, &[at], [1.0, 0.0, 0.0]).unwrap()
        };
        for (x, near) in [(36, true), (41, true), (44, false), (28, false)] {
            assert_eq!(r.another_near(&on(&r, x), 0.75, 32.0), near, "{x}");
        }
        r.trains[i].train.speed = 0.2;
        assert!(r.another_near(&on(&r, 28), 0.75, 32.0));
        assert!(!r.another_near(&on(&r, 4), 0.75, 20.0));
    }

    #[test]
    fn who_a_client_pushed_ahead_of_a_carriage_did_not_move_themselves() {
        let carriage = [0.8, 0.0, 0.0];
        assert_eq!(super::unpushed(carriage, carriage), [0.0; 3]);
        for own in [[0.0; 3], [0.2, 0.0, 0.0], [-0.2, 0.0, 0.1]] {
            assert_eq!(super::unpushed(own, carriage), own);
        }
    }

    #[test]
    fn trains_meeting_head_on_crash_and_stop() {
        let mut r = straight(300);
        r.ensure(std::iter::once((0, &Curves::default())));
        let a = assemble(&mut r, &[[100, 64, 0]], [1.0, 0.0, 0.0]);
        let b = assemble(&mut r, &[[120, 64, 0]], [-1.0, 0.0, 0.0]);
        r.trains[a].train.speed = 0.6;
        r.trains[b].train.speed = 0.4;
        let mut events = Vec::new();
        for _ in 0..60 {
            r.tick(&mut events);
            if !r.crashes.is_empty() {
                break;
            }
        }
        let c = r.crashes[0];
        assert_eq!(c.trains, [r.trains[a].id, r.trains[b].id]);
        assert!(c.combined_speed > 0.2);
        assert!(r.trains[a].train.derailed && r.trains[b].train.derailed);
        // They bounce back at up to half a block a tick, then stand derailed.
        let v = r.trains[a].train.speed;
        assert!((-0.5..0.0).contains(&v), "{v}");
        let at = r.trains[a].train.points[0].at(&r.net.graph);
        for _ in 0..10 {
            r.tick(&mut events);
        }
        assert_eq!(r.trains[a].train.points[0].at(&r.net.graph), at);
        assert!(!r.start_controlling(r.trains[a].id));
        // Trains apart on the track don't.
        let mut r = straight(300);
        r.ensure(std::iter::once((0, &Curves::default())));
        let a = assemble(&mut r, &[[100, 64, 0]], [1.0, 0.0, 0.0]);
        assemble(&mut r, &[[200, 64, 0]], [1.0, 0.0, 0.0]);
        r.trains[a].train.speed = 0.5;
        for _ in 0..20 {
            r.tick(&mut events);
        }
        assert!(r.crashes.is_empty());
    }

    #[test]
    fn trains_at_the_same_coordinates_of_two_levels_do_not_crash() {
        let mut r = straight(300);
        for x in 0..300 {
            r.set_track(
                Place {
                    dim: 1,
                    pos: [x, 64, 0],
                },
                TrackShape::Xo,
            );
        }
        let curves = Curves::default();
        r.ensure([(0, &curves), (1, &curves)].into_iter());
        let a = assemble(&mut r, &[[100, 64, 0]], [1.0, 0.0, 0.0]);
        let train = Train::on_bogeys(
            &r.net,
            &[Place {
                dim: 1,
                pos: [110, 64, 0],
            }],
            [-1.0, 0.0, 0.0],
        )
        .expect("on the track");
        let id = r.next_id();
        r.trains.push(TrainOnTrack::new(id, train));
        r.trains[a].train.speed = 0.5;
        r.trains[1].train.speed = 0.5;
        let mut events = Vec::new();
        for _ in 0..40 {
            r.tick(&mut events);
        }
        assert!(r.crashes.is_empty());
    }

    #[test]
    fn trains_meeting_beyond_a_portal_crash_in_the_level_they_meet_in() {
        let mut r = portal_railway();
        let a = assemble(&mut r, &[[30, 64, 0]], [1.0, 0.0, 0.0]);
        let standing = Train::on_bogeys(
            &r.net,
            &[Place {
                dim: 1,
                pos: [110, 64, 0],
            }],
            [-1.0, 0.0, 0.0],
        )
        .expect("on the track");
        let b = push(&mut r, standing);
        r.trains[a].train.speed = 0.9;
        let mut events = Vec::new();
        for _ in 0..200 {
            r.tick(&mut events);
            if !r.crashes.is_empty() {
                break;
            }
        }
        let crash = r.crashes[0];
        assert_eq!(crash.trains, [r.trains[a].id, r.trains[b].id]);
        assert_eq!(crash.dim, 1);
        assert!(crash.at[0] > 100.0, "{:?}", crash.at);
    }
}
