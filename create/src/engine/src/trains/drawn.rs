//! A carriage as a client has it between the server's messages (`CarriageSyncData.approach`,
//! `CarriageContraptionEntity.tickContraption` on a client): it moves a step each tick, and what a
//! message corrects is closed over the ticks after it. Create's client trails its server by those
//! ticks; here it runs on along the motion the message gives, and then along its track
//! ([`super::ahead`]).

use super::ahead::{Course, Part};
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
    pub(super) fn minus(&self, other: &Stance) -> Stance {
        let turn = |a: f64, b: f64| (a - b + 540.0).rem_euclid(360.0) - 180.0;
        Stance {
            at: [0, 1, 2].map(|i| self.at[i] - other.at[i]),
            yaw: turn(self.yaw, other.yaw),
            pitch: turn(self.pitch, other.pitch),
        }
    }
}

impl Pose {
    /// Where it is `ticks` after its message's tick, or before: along its message's steps, and from
    /// there on its train's way if it is `on` one.
    fn after(&self, ticks: f64, on: On<'_>) -> Stance {
        let moves = || self.steps.iter().any(|s| s.by != [0.0; 3]);
        on.filter(|_| ticks > Course::SINCE && moves())
            .and_then(|(course, part)| {
                let moved = course.moved(part, ticks)?;
                Some(self.told(Course::SINCE).plus(&moved, 1.0))
            })
            .unwrap_or_else(|| self.told(ticks))
    }

    /// Where its message's steps have it, the last repeated.
    pub(super) fn told(&self, ticks: f64) -> Stance {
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

/// What of which train on its way.
pub type On<'a> = Option<(&'a Course, Part)>;

/// The carriage entity's update interval, over which its client closes a correction.
const APPROACH_TICKS: f64 = 3.0;

/// `CarriageSyncData.getDistanceTo`: one further off than this is put where the message has it.
const FARTHEST: f64 = 32.0;

/// The ticks a client has a train run on past its last message.
///
/// Its own clock keeps the time: a message that a slow connection or a busy server holds up moves
/// nothing, however late it comes, and those behind it find the train where they have it. Only a
/// message from ahead of the clock sets it on, and one that stays behind slows it down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clock {
    /// The server's tick of the last message.
    tick: u32,
    elapsed: f64,
    /// How late the last message of this tick came, and those of the last two ticks with any.
    heard: Option<f64>,
    late: [f64; 2],
}

/// How far from the clock a message may come and leave it alone.
const NEAR: f64 = 1.0;

/// How late a message may come, past which the train is where the message has it.
const LATEST: f64 = 40.0;

impl Clock {
    pub fn new(tick: u32) -> Clock {
        Clock {
            tick,
            elapsed: 0.0,
            heard: None,
            late: [0.0; 2],
        }
    }

    pub fn elapsed(&self) -> f64 {
        self.elapsed
    }

    /// A message of the server's tick `tick` came. A train that stood until then (not `moving`) has
    /// no time to keep: the server may have lost ticks since.
    pub fn hear(&mut self, tick: u32, moving: bool) {
        let between = tick.wrapping_sub(self.tick).cast_signed();
        let late = self.elapsed - f64::from(between);
        self.elapsed = if moving && late <= LATEST {
            late.max(-NEAR)
        } else {
            late.clamp(-NEAR, NEAR)
        };
        self.tick = tick;
        self.heard = Some(self.elapsed);
    }

    /// A client tick. One whose messages come late runs slower, never backwards, until they don't.
    pub fn tick(&mut self) {
        if let Some(late) = self.heard.take() {
            self.late = [self.late[1], late];
        }
        let [a, b] = self.late;
        let slower = ((a.min(b) - NEAR) / 16.0).clamp(0.0, 0.5);
        self.elapsed += 1.0 - slower;
        self.late = [a - slower, b - slower];
    }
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
    per_tick: Vec3,
}

impl Drawn {
    /// One first told of by `pose`, `elapsed` ticks ago.
    pub fn new(pose: Pose, elapsed: f64, on: On<'_>) -> Drawn {
        let now = pose.after(elapsed, on);
        Drawn {
            pose,
            elapsed,
            off: Stance::default(),
            left: 0.0,
            last: now,
            now,
            per_tick: pose.steps[0].by.map(f64::from),
        }
    }

    /// A message gives its motion anew, as of `elapsed` ticks ago. It was on the way `from` and is on
    /// the way `to` now.
    pub fn correct(&mut self, pose: Pose, elapsed: f64, from: On<'_>, to: On<'_>) {
        // Held against it at the message's tick if that is still to come: the way up to there is no
        // part of the message.
        let ahead = (-elapsed).max(0.0);
        let was = self.pose.after(self.elapsed + ahead, from);
        let was = was.plus(&self.off, self.left);
        let off = was.minus(&pose.after(elapsed + ahead, to));
        if off.at.iter().map(|v| v * v).sum::<f64>() > FARTHEST * FARTHEST {
            *self = Drawn::new(pose, elapsed, to);
            return;
        }
        self.pose = pose;
        self.per_tick = pose.steps[0].by.map(f64::from);
        self.elapsed = elapsed;
        self.off = off;
        self.left = 1.0;
    }

    /// It was on the way `from` and is on the way `to` now, as of its last tick.
    pub fn redirect(&mut self, from: On<'_>, to: On<'_>) {
        if self.elapsed > Course::SINCE {
            self.correct(self.pose, self.elapsed, from, to);
        }
    }

    /// A client tick, `elapsed` ticks after the message.
    pub fn tick(&mut self, elapsed: f64, on: On<'_>) {
        self.elapsed = elapsed;
        self.left = (self.left - 1.0 / APPROACH_TICKS).max(0.0);
        let now = self.pose.after(elapsed, on).plus(&self.off, self.left);
        if on.is_some() && elapsed > Course::SINCE {
            let before = self.pose.after(elapsed - 1.0, on);
            self.per_tick = self.pose.after(elapsed, on).minus(&before).at;
        }
        self.last = now.plus(&self.now.minus(&now), 1.0);
        self.now = now;
    }

    /// Where it is drawn at `partial` into the frames after the tick.
    pub fn at(&self, partial: f64) -> Stance {
        self.last.plus(&self.now.minus(&self.last), partial)
    }

    /// Blocks a tick it moves.
    pub fn per_tick(&self) -> Vec3 {
        self.per_tick
    }

    /// What its message has of it.
    pub fn pose(&self) -> &Pose {
        &self.pose
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::track::TrackShape;
    use crate::track_curves::{Curves, Saved};
    use crate::trains::geometry::distance;
    use crate::trains::test_support::{assemble, at, l_curves, l_shape, line, straight};
    use crate::trains::{MOTION_UPDATE_TICKS, Motion, Railway, Step, WAY_TICKS, Way, yaw_pitch};
    use std::collections::HashMap;
    use std::sync::Arc;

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
            material: crate::track::STOCK_MATERIAL.to_owned(),
        });
        (r, c)
    }

    /// What a client has of a train of carriages on a bogey each.
    struct Client {
        heading: [i32; 2],
        clock: Clock,
        way: Option<Arc<Way>>,
        course: Option<Course>,
        bogeys: Vec<Drawn>,
    }

    impl Client {
        fn new(m: &Motion) -> Client {
            let bogeys = m
                .bogeys
                .iter()
                .map(|b| Drawn::new(b.unwrap().pose, 0.0, None));
            Client {
                heading: m.heading,
                clock: Clock::new(m.tick),
                way: None,
                course: None,
                bogeys: bogeys.collect(),
            }
        }

        fn course(&mut self, poses: &[Pose]) -> [Option<Course>; 2] {
            let some: Vec<_> = poses.iter().copied().map(Some).collect();
            let to = (self.way.as_ref()).and_then(|w| Course::new(w, self.heading, &some));
            [std::mem::replace(&mut self.course, to.clone()), to]
        }

        fn hear(&mut self, m: &Motion) {
            let moving = self.bogeys[0].pose().steps[0].by != [0.0; 3];
            self.clock.hear(m.tick, moving);
            let poses: Vec<_> = m.bogeys.iter().map(|b| b.unwrap().pose).collect();
            let [from, to] = self.course(&poses);
            for (i, (d, pose)) in self.bogeys.iter_mut().zip(poses).enumerate() {
                let on = |c| Option::zip(Option::as_ref(c), Some(Part::Bogey(i)));
                d.correct(pose, self.clock.elapsed(), on(&from), on(&to));
            }
        }

        fn hear_way(&mut self, way: &[u8]) {
            let way = Way::decode(way).unwrap();
            self.way = (!way.is_none()).then(|| Arc::new(way));
            let poses: Vec<_> = self.bogeys.iter().map(|d| *d.pose()).collect();
            let [from, to] = self.course(&poses);
            for (i, d) in self.bogeys.iter_mut().enumerate() {
                let on = |c| Option::zip(Option::as_ref(c), Some(Part::Bogey(i)));
                d.redirect(on(&from), on(&to));
            }
        }

        fn tick(&mut self) -> Vec<Stance> {
            self.clock.tick();
            let elapsed = self.clock.elapsed();
            for (i, d) in self.bogeys.iter_mut().enumerate() {
                d.tick(elapsed, self.course.as_ref().map(|c| (c, Part::Bogey(i))));
            }
            self.bogeys.iter().map(|d| d.at(1.0)).collect()
        }
    }

    /// A trip: for each tick, each carriage as the server has it and as a client draws it, and the
    /// bytes it was sent of motions and of ways.
    struct Trip {
        ticks: Vec<Vec<(Stance, Stance)>>,
        bytes: [usize; 2],
    }

    /// A train's trip to `to`, its client told of it as it is `due`, but of nothing in the ticks that
    /// are `held` until the last of them is over, and of its `ways` or not. The client's clock starts
    /// `ahead` ticks ahead.
    fn trip_held(
        r: &mut Railway,
        curves: &Curves,
        under: &[[i32; 3]],
        to: [i32; 3],
        held: std::ops::Range<u64>,
        ahead: usize,
        ways: bool,
    ) -> Trip {
        r.add_station(at(to));
        r.ensure(std::iter::once((0, curves)));
        let i = assemble(r, under, [1.0, 0.0, 0.0]);
        let to = r.station_index(at(to)).unwrap();
        assert!(r.navigate(i, &[to]));
        let first = r.trains[i].motion(&r.net, 0, false, 0);
        let mut client = Client::new(&first);
        (0..ahead).for_each(|_| client.clock.tick());
        let mut waiting: Vec<(Option<Motion>, Option<Vec<u8>>)> = Vec::new();
        let (mut events, mut out) = (Vec::new(), Vec::new());
        let mut bytes = [0; 2];
        for tick in 1.. {
            events.clear();
            r.tick(&mut events);
            let t = &mut r.trains[i];
            if events.iter().any(|e| t.due(&r.net, tick, e)) {
                let m = t.motion(&r.net, tick, false, 0);
                t.sent(tick, &m);
                bytes[0] += m.encode().len();
                waiting.push((Some(m), None));
            }
            if ways
                && tick % WAY_TICKS == 0
                && let Some((_, way)) = t.way_due(&r.net)
            {
                bytes[1] += way.encode().len();
                waiting.push((None, Some(way.encode())));
            }
            if !held.contains(&tick) {
                let (motions, ways): (Vec<_>, Vec<_>) = waiting.drain(..).unzip();
                if let Some(way) = ways.into_iter().flatten().last() {
                    client.hear_way(&way);
                }
                if let Some(m) = motions.into_iter().flatten().last() {
                    client.hear(&m);
                }
            }
            let drawn = client.tick();
            let server = (0..drawn.len()).map(|c| {
                let pose = t.train.level_pose(&r.net.graph, c, 0, t.heading).unwrap();
                let (yaw, pitch) = yaw_pitch(pose.1, t.heading);
                Stance {
                    at: pose.0,
                    yaw,
                    pitch,
                }
            });
            out.push(server.zip(drawn).collect());
            if t.train.at_station.is_some() && tick > 100 {
                break;
            }
            assert!(tick < 3000, "it arrives");
        }
        Trip { ticks: out, bytes }
    }

    /// The first carriage of [`trip_held`] with nothing held.
    fn trip(mut r: Railway, curves: &Curves, to: [i32; 3]) -> Vec<(Stance, Stance)> {
        let t = trip_held(&mut r, curves, &[[-30, 64, 0]], to, 0..0, 0, true);
        t.ticks.into_iter().map(|cars| cars[0]).collect()
    }

    /// How far `p` is from where the carriages went on `trip`.
    fn off_its_track(trip: &Trip, p: Vec3) -> f64 {
        (trip.ticks.windows(2))
            .flat_map(|w| w[0].iter().zip(&w[1]))
            .map(|(a, b)| super::super::ahead::beside(a.0.at, b.0.at, p).0)
            .fold(f64::MAX, f64::min)
    }

    /// A railway, its curves, where the carriages stand and the station they go to.
    type Line = (Railway, Curves, Vec<[i32; 3]>, [i32; 3]);

    const WEST: [[i32; 3]; 3] = [[-20, 64, 0], [-25, 64, 0], [-30, 64, 0]];

    /// Three carriages up the ramp, down it with their back ahead, and round the turn.
    fn slopes_and_turns() -> [fn() -> Line; 3] {
        [
            || {
                let (r, c) = ramp();
                (r, c, WEST.to_vec(), [60, 68, 0])
            },
            || {
                let (r, c) = ramp();
                let east = vec![[62, 68, 0], [57, 68, 0], [52, 68, 0]];
                (r, c, east, [-30, 64, 0])
            },
            || (l_shape(), l_curves(), WEST.to_vec(), [11, 64, 45]),
        ]
    }

    #[test]
    fn a_train_whose_messages_are_held_up_stays_on_its_track() {
        for (n, build) in slopes_and_turns().into_iter().enumerate() {
            let run = |held| {
                let (mut r, c, under, to) = build();
                trip_held(&mut r, &c, &under, to, held, 0, true)
            };
            let whole = run(0..0);
            let end = whole.ticks.last().unwrap()[0].0.at;
            for from in (0..whole.ticks.len() as u64).step_by(10) {
                let t = run(from..from + 32);
                let mut was: Option<&Vec<(Stance, Stance)>> = None;
                for cars in &t.ticks {
                    for (k, (server, client)) in cars.iter().enumerate() {
                        let what = format!("{n}, from {from}, {k}: {server:?} {client:?}");
                        let track = off_its_track(&whole, client.at);
                        assert!(track < 0.7, "{track} off its track, {what}");
                        let off = distance(client.at, server.at);
                        assert!(off < 5.0, "{off} off the server's, {what}");
                        let turned = client.minus(server);
                        let most = if n < 2 { 13.0 } else { 35.0 };
                        let turned = turned.yaw.abs().max(turned.pitch.abs());
                        assert!(turned < most, "{turned} degrees off, {what}");
                        let step = was.map_or(0.0, |w| distance(w[k].1.at, client.at));
                        assert!(step < 2.5, "{step} in a tick, {what}");
                    }
                    was = Some(cars);
                }
                let stands = t.ticks.last().unwrap()[0].1.at;
                assert!(distance(stands, end) < 0.5, "{n}, from {from}: {stands:?}");
            }
        }
    }

    #[test]
    fn a_train_whose_messages_come_is_where_it_is_without_a_way() {
        for (n, build) in slopes_and_turns().into_iter().enumerate() {
            for ahead in 0..4 {
                let run = |ways| {
                    let (mut r, c, under, to) = build();
                    trip_held(&mut r, &c, &under, to, 0..0, ahead, ways).ticks
                };
                assert!(run(true) == run(false), "{n}, {ahead} ahead");
            }
        }
    }

    #[test]
    fn a_train_is_told_of_little_more_for_it() {
        for build in slopes_and_turns() {
            let (mut r, c, under, to) = build();
            let [motions, ways] = trip_held(&mut r, &c, &under, to, 0..0, 0, true).bytes;
            assert!(ways > 0 && ways * 50 < motions, "{ways} {motions}");
        }
    }

    #[test]
    fn a_train_held_up_before_its_station_does_not_run_past_it() {
        let run = |held| {
            let mut r = straight(200);
            trip_held(
                &mut r,
                &Curves::default(),
                &[[10, 64, 0]],
                [150, 64, 1],
                held,
                0,
                true,
            )
        };
        let whole = run(0..0).ticks;
        let end = whole.last().unwrap()[0].0.at[0];
        let ticks = whole.len() as u64;
        for from in (ticks - 60..ticks).step_by(5) {
            for cars in run(from..from + 32).ticks {
                let x = cars[0].1.at[0];
                assert!(x < end + 0.6, "from {from}: {x}, it stops at {end}");
            }
        }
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

    /// The steps a client draws of a train that runs east by a block a tick, told of it every
    /// [`MOTION_UPDATE_TICKS`], in client ticks `0..ticks`. `heard` is the client tick a message of a server tick comes.
    fn drawn_steps(ticks: u32, heard: impl Fn(u32) -> u32) -> Vec<f64> {
        let (mut d, mut clock) = (Drawn::new(east(0.0), 0.0, None), Clock::new(0));
        (0..ticks)
            .map(|client| {
                let every = MOTION_UPDATE_TICKS as u32;
                let sent = (every..=ticks).step_by(every as usize);
                for sent in sent.filter(|s| heard(*s) == client) {
                    clock.hear(sent, true);
                    d.correct(east(f64::from(sent)), clock.elapsed(), None, None);
                }
                let before = d.at(1.0).at[0];
                clock.tick();
                d.tick(clock.elapsed(), None);
                assert_eq!(d.at(0.0).at[0], before);
                d.at(1.0).at[0] - before
            })
            .collect()
    }

    fn steady(steps: &[f64]) -> bool {
        steps.iter().all(|s| (s - 1.0).abs() < 1.0e-9)
    }

    #[test]
    fn messages_held_up_and_then_come_at_once_move_nothing() {
        assert!(steady(&drawn_steps(60, |sent| sent + sent / 3 % 2)));
        for held in 2..30 {
            let steps = drawn_steps(120, |sent| {
                if (40..40 + held).contains(&sent) {
                    40 + held
                } else {
                    sent
                }
            });
            assert!(steady(&steps), "{held}: {steps:?}");
        }
    }

    #[test]
    fn a_train_whose_messages_stay_late_falls_back_to_them_and_never_runs_backwards() {
        let steps = drawn_steps(400, |sent| if sent < 40 { sent } else { sent + 20 });
        assert!(steps.iter().all(|s| (0.49..1.01).contains(s)), "{steps:?}");
        let behind: f64 = steps.iter().map(|s| 1.0 - s).sum();
        assert!((behind - 19.0).abs() < 0.2, "{behind}");
    }

    #[test]
    fn a_clock_is_set_on_by_a_message_from_ahead_and_back_only_when_it_is_no_use() {
        let mut c = Clock::new(2);
        c.hear(100, true);
        assert_eq!(c.elapsed(), -1.0);
        let mut c = Clock::new(0);
        (0..30).for_each(|_| c.tick());
        let (mut stood, mut lost) = (c, c);
        c.hear(2, true);
        assert_eq!(c.elapsed(), 28.0);
        stood.hear(2, false);
        assert_eq!(stood.elapsed(), 1.0);
        (0..30).for_each(|_| lost.tick());
        lost.hear(2, true);
        assert_eq!(lost.elapsed(), 1.0);
    }

    #[test]
    fn a_correction_is_closed_over_three_ticks() {
        let mut d = Drawn::new(east(0.0), 0.0, None);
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
            None,
            None,
        );
        let x: Vec<f64> = (1..=4)
            .map(|t| {
                d.tick(f64::from(t), None);
                d.at(1.0).at[0]
            })
            .collect();
        for (x, at) in x.iter().zip([2.0, 4.0, 6.0, 7.0]) {
            assert!((x - at).abs() < 1.0e-9, "{x} {at}");
        }
        // The short way round, between frames too.
        d.correct(pose, 4.0, None, None);
        d.tick(5.0, None);
        assert!(d.at(0.0).minus(&d.at(0.5)).yaw.abs() < 1.0);
        assert!((d.at(0.0).yaw - d.at(0.5).yaw).abs() < 1.0);
        d.correct(east(500.0), 0.0, None, None);
        assert_eq!(d.at(0.0), d.at(1.0));
        assert_eq!(d.at(1.0).at[0], 500.0);
    }
}
