//! What a client hears and sees of a running train (`CarriageSounds`, `CarriageParticles`), from
//! where its carriages are in two ticks and where its camera is.

use crate::bezier::Vec3;
use crate::train_controls::Frame;

/// `LerpedFloat` chasing with `Chaser.exp`, as `getValue()` reads it after `tickChaser`.
#[derive(Clone, Copy, Debug, Default)]
struct Chased(f32);

impl Chased {
    /// A tick nearer `target`, by `speed` of the way and at most `most`.
    fn tick(&mut self, target: f64, speed: f32, most: f64) {
        let value = f64::from(self.0);
        let target = f64::from(target as f32);
        self.0 = if (target - value).abs() < 1.0e-5 {
            target as f32
        } else {
            (value + ((target - value) * f64::from(speed)).clamp(-most, most)) as f32
        };
    }
}

/// The camera's entity.
#[derive(Clone, Copy, Debug, Default)]
pub struct Camera {
    pub eye: Vec3,
    pub at: Vec3,
    /// `getDeltaMovement`.
    pub motion: Vec3,
    /// Whether it sits on a carriage, of any train.
    pub seated: bool,
}

/// A carriage in a client's tick.
#[derive(Clone, Copy, Debug)]
pub struct Rolling {
    /// How far it went in this tick.
    pub motion: Vec3,
    /// Its bogeys now (`leadingAnchor`, `trailingAnchor`), the same one twice if it has one.
    pub anchors: [Vec3; 2],
    /// Its bogeys in the last tick, the leading one first.
    pub bogeys: [Option<Frame>; 2],
    /// `isStalled`.
    pub stalled: bool,
}

/// A sound played once.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Puff {
    pub sound: &'static str,
    pub at: Vec3,
    pub volume: f32,
    pub pitch: f32,
}

/// A particle thrown off the wheels: a spark (`contactParticle`) or steam (`smokeParticle`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thrown {
    pub spark: bool,
    /// The carriage, and its trailing bogey or the leading one.
    pub car: usize,
    pub trailing: bool,
    pub at: Vec3,
    pub motion: Vec3,
}

/// The sounds that go on while a train rolls, in the order of [`Loops::volumes`]: the rumble, the
/// wheels and the wheels as heard from a seat.
pub const LOOPS: [&str; 3] = ["create:train", "create:train2", "create:train3"];

/// The three sounds of [`LOOPS`] as a train's first carriage plays them for the whole train.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Loops {
    pub at: Vec3,
    pub volumes: [f32; 3],
    pub pitches: [f32; 3],
    /// The wheels sound as the first carriage's trailing bogey's (`BogeyStyle.soundEvent`), else
    /// as its leading one's.
    pub trailing: bool,
}

const STEAM: &str = "create:steam";

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] - b[i])
}

fn length(v: Vec3) -> f64 {
    v.iter().map(|v| v * v).sum::<f64>().sqrt()
}

/// `Vec3.normalize`.
fn unit(v: Vec3) -> Vec3 {
    let l = length(v);
    if l < 1.0e-4 {
        [0.0; 3]
    } else {
        v.map(|v| v / l)
    }
}

/// `Mth.clampedLerp`.
fn clamped_lerp(from: f64, to: f64, share: f64) -> f64 {
    from + (to - from) * share.clamp(0.0, 1.0)
}

/// What a carriage's entity keeps of its sounds and particles.
#[derive(Clone, Copy, Debug)]
struct Heard {
    tick: i32,
    arrived: bool,
    distance: Chased,
    speed: Chased,
    approach: Chased,
    seat: Chased,
    /// Which bogey the wheels sound as: the farther one as it was first heard
    /// (`bogeys.get(distance1 > distance2)` is the first when it is the farther).
    trailing: Option<bool>,
    /// `CarriageParticles`' own.
    stopped: bool,
    depressurise: i32,
    last_length: f64,
    brakes: Chased,
}

impl Default for Heard {
    fn default() -> Heard {
        Heard {
            tick: 0,
            arrived: true,
            distance: Chased::default(),
            speed: Chased::default(),
            approach: Chased::default(),
            seat: Chased::default(),
            trailing: None,
            stopped: true,
            depressurise: 0,
            last_length: 0.0,
            brakes: Chased::default(),
        }
    }
}

impl Heard {
    /// `CarriageSounds.tick` up to its shared sounds: where it is heard from and how loud.
    fn sounds(
        &mut self,
        car: &Rolling,
        first: bool,
        steam: &mut f32,
        camera: &Camera,
        out: &mut Vec<Puff>,
    ) -> (Vec3, f32) {
        self.tick = self.tick.wrapping_add(1);
        let way = length(car.motion);
        if self.arrived && way > f64::from(0.01f32) {
            self.arrived = false;
        }
        if self.arrived && first {
            *steam /= 2.0;
        }
        self.arrived |= car.stalled;
        if first {
            *steam = (f64::from(*steam) + (way / 10.0).min(0.5)).min(10.0) as f32;
        }

        let [a, b] = car.anchors;
        let (to_a, to_b) = (sub(a, camera.eye), sub(b, camera.eye));
        let (at, to) = if length(to_a) > length(to_b) {
            (b, to_b)
        } else {
            (a, to_a)
        };
        self.trailing.get_or_insert(length(to_a) <= length(to_b));
        let nears = {
            let (t, m) = (unit(to), unit(sub(car.motion, camera.motion)));
            t[0] * m[0] + t[1] * m[1] + t[2] * m[2]
        };
        self.speed.tick(way, 0.25, f64::from(0.05f32));
        let far = clamped_lerp(100.0, 0.0, (length(to) - 3.0) / 64.0);
        self.distance.tick(far, 0.25, 50.0);
        let near = clamped_lerp(50.0, 200.0, 0.5 * (nears + 1.0));
        self.approach.tick(near, 0.25, 10.0);
        let seated = if camera.seated { 1.0 } else { 0.0 };
        self.seat.tick(seated, 0.1, f64::MAX);

        let volume = (self.speed.0)
            .min(self.distance.0 / 100.0)
            .min(self.approach.0 / 300.0 + 0.0125);
        let mut puff = |sound, volume: f32, pitch| {
            if volume > 0.0 {
                out.push(Puff {
                    sound,
                    at,
                    volume,
                    pitch,
                });
            }
        };
        if first {
            let v = volume * (1.0 - self.seat.0 * 0.35) * 0.75;
            if (3 + self.tick) % 4 == 0 {
                let strong = (self.tick + 7) % 8 == 0;
                puff(STEAM, v * if strong { 0.75 } else { 0.45 }, 1.17);
            }
            if self.tick % 16 == 0 {
                puff(STEAM, v * 1.5, 0.8);
            }
        }
        if !self.arrived && self.speed.0 < 0.002 && *steam > 1.0 {
            self.arrived = true;
            let release = *steam / 10.0;
            puff("minecraft:block.lava.extinguish", 0.25 * release, 0.78);
            puff("minecraft:block.wooden_trapdoor.close", 0.2 * release, 1.5);
            puff(STEAM, 0.75 * release, 0.5);
        }
        (at, volume.min(self.distance.0 / 1000.0))
    }

    /// `CarriageParticles.tick`.
    fn particles(
        &mut self,
        car: &Rolling,
        c: usize,
        steam: f32,
        camera: &Camera,
        random: &mut dyn FnMut() -> f32,
        out: &mut Vec<Thrown>,
    ) {
        if length(sub(car.anchors[0], camera.at)) >= 64.0 {
            return;
        }
        let way = length(car.motion);
        if self.stopped && way > f64::from(0.01f32) {
            self.stopped = false;
        }
        self.stopped |= car.stalled;
        if way >= f64::from(0.002f32) {
            self.depressurise = 0;
        } else if !self.stopped {
            self.stopped = true;
            self.depressurise = (20.0 * steam / 10.0) as i32;
        }
        self.depressurise = (self.depressurise - 1).max(0);
        let brakes = if self.last_length > way + way / 512.0 {
            1.0
        } else {
            0.0
        };
        self.brakes.tick(brakes, 0.25, f64::from(0.625f32));
        self.last_length = way;

        let spark = self.depressurise == 0 || self.depressurise > 10;
        let mut cutoff: f32 = if way < 1.0 / 8.0 { 0.0 } else { 1.0 / 8.0 };
        if way > f64::from(1.0f32 / 6.0) {
            cutoff = cutoff.max(self.brakes.0 * 1.15);
        }
        let mut skips = || random() > cutoff && (spark || random() < 0.25);
        let bogeys = car.bogeys.iter().zip([false, true]);
        for (bogey, trailing) in bogeys.filter_map(|(b, last)| Some((b.as_ref()?, last))) {
            let (place, [side, up, along]) = (bogey.anchor(), bogey.axes());
            for j in [1.0, -1.0] {
                if skips() {
                    continue;
                }
                for i in [1.0, -1.0] {
                    if skips() {
                        continue;
                    }
                    let off = [j * 1.15, if spark { -0.6 } else { 0.32 }, i];
                    let push = if spark {
                        [j * 0.5, 0.49]
                    } else {
                        [j * 0.25, -0.29]
                    };
                    out.push(Thrown {
                        spark,
                        car: c,
                        trailing,
                        at: std::array::from_fn(|k| {
                            place[k] + side[k] * off[0] + up[k] * off[1] + along[k] * off[2]
                        }),
                        motion: std::array::from_fn(|k| {
                            side[k] * push[0] + up[k] * push[1] + car.motion[k] * 0.75
                        }),
                    });
                }
            }
        }
    }
}

/// A train as a client hears it.
#[derive(Clone, Debug, Default)]
pub struct Aloud {
    cars: Vec<Option<Heard>>,
    /// `Train.accumulatedSteamRelease`.
    steam: f32,
    loops: Loops,
}

impl Aloud {
    /// A client tick of the train's carriages, none where the client has none in its level
    /// (`CarriageContraptionEntity.tickContraption`). `seed` stands for the number of the first
    /// carriage's entity, which sets its pitch. What plays and flies goes into `puffs` and `thrown`.
    ///
    /// The entities tick in the train's order, so the first one takes its own volume before the
    /// others offer theirs.
    pub fn tick(
        &mut self,
        cars: &[Option<Rolling>],
        seed: u32,
        camera: &Camera,
        random: &mut dyn FnMut() -> f32,
        puffs: &mut Vec<Puff>,
        thrown: &mut Vec<Thrown>,
    ) -> Loops {
        self.cars.resize(cars.len(), None);
        let main = cars.iter().position(Option::is_some);
        for (c, car) in cars.iter().enumerate() {
            let Some(car) = car else {
                self.cars[c] = None;
                continue;
            };
            let heard = self.cars[c].get_or_insert_default();
            let (at, volume) = heard.sounds(car, c == 0, &mut self.steam, camera, puffs);
            if let Some(main) = main.and_then(|m| self.cars[m].as_ref()) {
                self.loops.submit(main, main_is(cars, c), at, volume, seed);
            }
            if let Some(heard) = &mut self.cars[c] {
                heard.particles(car, c, self.steam, camera, random, thrown);
            }
        }
        self.loops
    }

    /// No carriage of it is in the client's level: its entities are gone, the steam it gathered
    /// stays with the train.
    pub fn leave(&mut self) {
        self.cars.clear();
        self.loops = Loops::default();
    }
}

fn main_is(cars: &[Option<Rolling>], c: usize) -> bool {
    cars[..c].iter().all(Option::is_none)
}

impl Loops {
    /// `submitSharedSoundVolume` and `finalizeSharedVolume` on the carriage `main`, by itself
    /// (`own`) or by another, which is heard only where it is the louder.
    fn submit(&mut self, main: &Heard, own: bool, at: Vec3, volume: f32, seed: u32) {
        if own {
            self.at = at;
            let off = (seed % 13 * 10 % 13) as f32 / 36.0;
            let pitch = (main.speed.0 * 2.0 + 0.25).clamp(0.75, 1.95) - off;
            self.pitches = [pitch * 1.5, 1.0, 1.0];
            self.trailing = main.trailing.unwrap_or_default();
        } else if self.volumes[1] > volume {
            return;
        } else {
            let was = self.at;
            self.at = std::array::from_fn(|i| was[i] + (at[i] - was[i]) * 0.125);
        }
        let seat = main.seat.0;
        let wheels = volume.min(((main.speed.0 - 0.25) / 4.0 + 0.01).max(0.0));
        self.volumes = [
            (1.0 - seat * 0.65) * volume / 2.0,
            wheels * (1.0 - seat) * 1.5,
            wheels * seat,
        ];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn car(x: f64, v: f64, spacing: f64) -> Rolling {
        let frame = |x: f64| Frame::new([x, 0.0, 0.0], [1.0, 0.0, 0.0], [1, 0]);
        let trailing = (spacing > 0.0).then(|| frame(x - v - spacing));
        Rolling {
            motion: [v, 0.0, 0.0],
            anchors: [x, x - spacing].map(|x| [x, 1.0, 0.0]),
            bogeys: [Some(frame(x - v)), trailing],
            stalled: false,
        }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1.0e-6
    }

    /// The numbers are `CarriageSounds`', worked out apart from this code: two carriages pass a
    /// listener beside the track at 40, who takes a seat at tick 60, brake at tick 100 and stop.
    #[test]
    fn a_train_passing_by_sounds_as_creates() {
        type At = (i32, [f32; 3], f32, f64);
        const LOOP: [At; 7] = [
            (8, [0.012_712_7, 0.0, 0.0], 0.916_667, -0.5625),
            (40, [0.029_398_6, 0.088_195_7, 0.0], 1.901_043, 12.8125),
            (
                64,
                [0.031_291_7, 0.075_539_5, 0.034_924_9],
                2.563_103,
                31.118_75,
            ),
            (
                99,
                [0.016_156_5, 0.001_992_2, 0.088_528_3],
                2.566_667,
                54.493_75,
            ),
            (
                120,
                [0.012_982_1, 0.000_016_5, 0.006_808_2],
                0.916_667,
                64.075,
            ),
            (132, [0.001_971_4, 0.0, 0.0], 0.916_667, 64.3375),
            (140, [0.000_197_3, 0.0, 0.0], 0.916_667, 64.3375),
        ];
        let steam = |volume, pitch, x| (STEAM, volume, pitch, x);
        let released = |x| {
            [
                ("minecraft:block.lava.extinguish", 0.172_406_2, 0.78, x),
                ("minecraft:block.wooden_trapdoor.close", 0.137_924_9, 1.5, x),
                steam(0.517_218_5, 0.5, x),
            ]
        };
        let (mut train, mut x, mut v) = (Aloud::default(), 0.0, 0.0f64);
        let mut quiet = || 0.5;
        for t in 1..=140 {
            v = if t < 100 {
                (v + 1.0 / 64.0).min(0.8)
            } else {
                (v - 1.0 / 32.0).max(0.0)
            };
            x += v;
            let camera = Camera {
                eye: [40.0, 2.0, 5.0],
                at: [40.0, 0.4, 5.0],
                seated: t >= 60,
                ..Camera::default()
            };
            let cars = [Some(car(x, v, 4.0)), Some(car(x - 9.0, v, 0.0))];
            let (mut puffs, mut thrown) = (Vec::new(), Vec::new());
            let now = train.tick(&cars, 7, &camera, &mut quiet, &mut puffs, &mut thrown);
            if let Some((_, volumes, pitch, at)) = LOOP.iter().find(|l| l.0 == t) {
                for (a, b) in now.volumes.iter().zip(volumes) {
                    assert!(close(*a, *b), "tick {t}: {:?}", now.volumes);
                }
                assert!(close(now.pitches[0], *pitch), "tick {t}: {:?}", now.pitches);
                assert!((now.at[0] - at).abs() < 1.0e-6, "tick {t}: {:?}", now.at);
            }
            let heard: Option<Vec<(&str, f32, f32, f64)>> = match t {
                5 => Some(vec![steam(0.014_301_1, 1.17, 0.2344)]),
                16 => Some(vec![steam(0.201_955_8, 0.8, 2.125)]),
                61 => Some(vec![steam(0.061_781_6, 1.17, 28.7188)]),
                112 => Some(vec![steam(0.355_573_6, 0.8, 62.675)]),
                139 => Some([released(64.9625), released(59.9625)].concat()),
                _ => None,
            };
            if let Some(heard) = heard {
                assert_eq!(puffs.len(), heard.len(), "tick {t}: {puffs:?}");
                for (p, h) in puffs.iter().zip(&heard) {
                    assert_eq!((p.sound, p.pitch), (h.0, h.2), "tick {t}");
                    assert!(close(p.volume, h.1), "tick {t}: {p:?}");
                    assert!((p.at[0] - h.3).abs() < 1.0e-3, "tick {t}: {p:?}");
                }
            }
        }
    }

    fn run(
        train: &mut Aloud,
        car: &Rolling,
        camera: &Camera,
        random: f32,
    ) -> (Vec<Puff>, Vec<Thrown>) {
        let (mut puffs, mut thrown) = (Vec::new(), Vec::new());
        let mut random = || random;
        train.tick(
            &[Some(*car)],
            0,
            camera,
            &mut random,
            &mut puffs,
            &mut thrown,
        );
        (puffs, thrown)
    }

    /// `bogeys.get(distance1 > distance2)`: the first when it is the farther; kept while it plays.
    #[test]
    fn the_wheels_sound_as_the_farther_bogey_at_first() {
        let camera = Camera::default();
        let mut train = Aloud::default();
        run(&mut train, &car(5.0, 1.0, 3.0), &camera, 0.5);
        assert!(!train.loops.trailing);
        run(&mut train, &car(-5.0, 1.0, 3.0), &camera, 0.5);
        assert!(!train.loops.trailing);
        train.leave();
        run(&mut train, &car(-5.0, 1.0, 3.0), &camera, 0.5);
        assert!(train.loops.trailing);
        // What each bogey throws says which it is.
        let (_, thrown) = run(&mut train, &car(5.0, 1.0, 20.0), &camera, 0.0);
        assert!(thrown.iter().any(|t| t.trailing) && thrown.iter().any(|t| !t.trailing));
        for t in thrown {
            assert_eq!((t.car, t.trailing), (0, t.at[0] < -5.0), "{t:?}");
        }
    }

    #[test]
    fn a_standing_a_far_and_a_stalled_train_are_silent() {
        let camera = Camera::default();
        let mut train = Aloud::default();
        for _ in 0..40 {
            let (puffs, _) = run(&mut train, &car(5.0, 0.0, 0.0), &camera, 0.5);
            assert_eq!(puffs, []);
            assert_eq!(train.loops.volumes, [0.0; 3]);
        }
        let mut train = Aloud::default();
        for _ in 0..40 {
            let (puffs, _) = run(&mut train, &car(200.0, 1.0, 0.0), &camera, 0.5);
            assert_eq!(puffs, []);
            assert_eq!(train.loops.volumes, [0.0; 3]);
        }
        // One an actor stops does not let its steam go, one that stops does.
        for (stalled, released) in [(true, 0), (false, 3)] {
            let mut train = Aloud::default();
            for _ in 0..40 {
                run(&mut train, &car(5.0, 1.0, 0.0), &camera, 0.5);
            }
            let mut last = Vec::new();
            for _ in 0..60 {
                let stopped = Rolling {
                    stalled,
                    ..car(5.0, 0.0, 0.0)
                };
                let (puffs, _) = run(&mut train, &stopped, &camera, 0.5);
                last.extend(puffs.into_iter().filter(|p| p.pitch != 1.17));
            }
            last.retain(|p| p.sound != STEAM || p.pitch == 0.5);
            assert_eq!(last.len(), released, "{last:?}");
            assert!(stalled || train.steam < 0.01, "{}", train.steam);
        }
    }

    #[test]
    fn a_carriage_gone_and_back_starts_anew() {
        let camera = Camera::default();
        let mut train = Aloud::default();
        for _ in 0..40 {
            run(&mut train, &car(5.0, 1.0, 0.0), &camera, 0.5);
        }
        let steam = train.steam;
        train.leave();
        assert_eq!((train.loops, train.steam), (Loops::default(), steam));
        run(&mut train, &car(5.0, 1.0, 0.0), &camera, 0.5);
        assert!(close(train.cars[0].unwrap().speed.0, 0.05));
        // Through a portal, one after the other.
        let mut none = || 0.5;
        let cars = [None, Some(car(5.0, 1.0, 0.0))];
        train.tick(
            &cars,
            0,
            &camera,
            &mut none,
            &mut Vec::new(),
            &mut Vec::new(),
        );
        assert!(train.cars[0].is_none() && train.cars[1].is_some());
    }

    #[test]
    fn wheels_spark_as_they_brake_and_steam_once_stopped() {
        let camera = Camera::default();
        let mut train = Aloud::default();
        // Rolling, a spark each side of each end where the draw is under an eighth.
        assert_eq!(
            run(&mut train, &car(5.0, 0.5, 4.0), &camera, 0.2).1.len(),
            0
        );
        let (_, thrown) = run(&mut train, &car(5.0, 0.5, 4.0), &camera, 0.1);
        assert_eq!(thrown.len(), 8);
        let first = thrown[0];
        assert!(first.spark);
        for (a, b) in first.at.iter().zip([5.5, 0.4, 1.15]) {
            assert!((a - b).abs() < 1.0e-9, "{first:?}");
        }
        for (a, b) in first.motion.iter().zip([0.375, 0.49, 0.5]) {
            assert!((a - b).abs() < 1.0e-9, "{first:?}");
        }
        let back: Vec<f64> = thrown[4..].iter().map(|p| p.at[0]).collect();
        assert_eq!(back, [1.5, -0.5, 1.5, -0.5]);
        // Slower than the tick before, the brakes spark more.
        let (_, thrown) = run(&mut train, &car(5.0, 0.45, 4.0), &camera, 0.25);
        assert_eq!(thrown.len(), 8);
        // Stopped, the steam it gathered goes for its last ten ticks.
        for _ in 0..400 {
            run(&mut train, &car(5.0, 0.5, 0.0), &camera, 1.0);
        }
        let steam: Vec<usize> = (0..25)
            .map(|_| {
                let (_, thrown) = run(&mut train, &car(5.0, 0.0, 0.0), &camera, 0.5);
                assert!(thrown.iter().all(|p| !p.spark));
                thrown.len()
            })
            .collect();
        assert_eq!(steam, [vec![0; 9], vec![4; 10], vec![0; 6]].concat());
        // None past 64 blocks.
        assert!(
            run(&mut train, &car(70.0, 0.5, 4.0), &camera, 0.1)
                .1
                .is_empty()
        );
    }
}
