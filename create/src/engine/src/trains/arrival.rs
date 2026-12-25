//! The whistles, bells and note blocks a train plays as it nears its station
//! (`ArrivalSoundQueue`, `CarriageContraptionEntity.tickArrivalSound`): each as the train's
//! first block in its row would pass, half a block a tick.

use super::{CarBlocks, CarriageShape, Train};

/// A trip longer than this is announced (`Navigation.startNavigation`).
const ANNOUNCED_TRIP: f64 = 100.0;
/// How near its station a train announces itself.
const ANNOUNCED_AT: f64 = 60.0;

/// `Navigation.announceArrival`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Announce {
    #[default]
    No,
    Yes,
    /// Yes, of a train loaded on its way, before that is found again on the graph.
    Loaded,
}

impl Train {
    /// It sets off for a station `distance` away.
    pub(super) fn will_announce(&mut self, distance: f64) {
        if distance > ANNOUNCED_TRIP {
            self.announce = Announce::Yes;
        }
    }

    /// Loaded and back on the graph: it still announces itself if its trip goes on (`Navigation.read`
    /// reads `AnnounceArrival` for a station there is, only then).
    pub(super) fn settle_announce(&mut self) {
        if self.announce == Announce::Loaded {
            self.announce = match self.nav {
                Some(_) => Announce::Yes,
                None => Announce::No,
            };
        }
    }

    /// Whether it plays its arrival now, and then from its back. A trip given up is announced
    /// where it ends (`cancelNavigation` puts the distance at 0).
    pub fn arrival(&self) -> Option<bool> {
        let left = self.nav.as_ref().map_or(0.0, |n| n.distance);
        (self.announce == Announce::Yes && left < ANNOUNCED_AT).then_some(self.speed < 0.0)
    }
}

/// A train's sounds as they play.
#[derive(Clone, Debug, PartialEq)]
pub struct Arrival {
    /// What each carriage plays, by its place along the train, the front's lowest.
    rows: Vec<Vec<(i32, [i32; 3], u32)>>,
    tick: i32,
    backwards: bool,
}

impl Arrival {
    /// The sounds of a train of carriages `cars`, those of states that `plays`: from the first of
    /// them, or from its back. None when the carriages up to the first that has any are not all
    /// `here`, or none has any.
    pub fn new(
        cars: &[CarBlocks],
        heading: [i32; 2],
        shapes: &[CarriageShape],
        spacing: &[i32],
        backwards: bool,
        here: impl Fn(usize) -> bool,
        plays: impl Fn(u32) -> bool,
    ) -> Option<Arrival> {
        let mut front = 0;
        let mut rows: Vec<Vec<(i32, [i32; 3], u32)>> = Vec::with_capacity(cars.len());
        for (c, car) in cars.iter().enumerate() {
            let row = car.iter().filter(|(_, s)| plays(*s));
            let place = |o: &[i32; 3]| front - o[0] * heading[0] - o[2] * heading[1];
            rows.push(row.map(|(o, s)| (place(o), *o, *s)).collect());
            let long = shapes.get(c).map_or(0, |s| s.bogey_spacing);
            front += long + spacing.get(c).copied().unwrap_or(0);
        }
        let mut order: Vec<usize> = (0..rows.len()).collect();
        if backwards {
            order.reverse();
        }
        let tick = order
            .into_iter()
            .take_while(|c| here(*c))
            .find_map(|c| ends(&rows[c], backwards))?;
        Some(Arrival {
            rows,
            tick,
            backwards,
        })
    }

    /// A step, every second tick of its leading carriage: what the carriages that are `here` play,
    /// and whether more is to come.
    pub fn step(
        &mut self,
        here: impl Fn(usize) -> bool,
        mut play: impl FnMut(usize, [i32; 3], u32),
    ) -> bool {
        let mut more = false;
        for (c, row) in self.rows.iter().enumerate().filter(|(c, _)| here(*c)) {
            for (_, o, s) in row.iter().filter(|r| r.0 == self.tick) {
                play(c, *o, *s);
            }
            more |= ends(row, !self.backwards).is_some_and(|last| {
                if self.backwards {
                    self.tick > last
                } else {
                    self.tick < last
                }
            });
        }
        self.tick += if self.backwards { -1 } else { 1 };
        more
    }
}

/// `firstTick`, or `lastTick` from the `back`.
fn ends(row: &[(i32, [i32; 3], u32)], back: bool) -> Option<i32> {
    let places = row.iter().map(|r| r.0);
    if back { places.max() } else { places.min() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trains::test_support::{assemble, at, l_curves, l_shape};

    const BELL: u32 = 7;

    fn shape(bogey_spacing: i32) -> CarriageShape {
        CarriageShape {
            first: 0,
            two: bogey_spacing != 0,
            bogey_spacing,
        }
    }

    /// Every step's blocks, by carriage and place, until the last.
    fn played(
        cars: &[CarBlocks],
        backwards: bool,
        here: impl Fn(usize) -> bool,
    ) -> Vec<Vec<(usize, i32)>> {
        let shapes: Vec<CarriageShape> = cars.iter().map(|_| shape(4)).collect();
        let plays = |s| s == BELL;
        let arrival = Arrival::new(cars, [-1, 0], &shapes, &[5], backwards, &here, plays);
        let Some(mut arrival) = arrival else {
            return Vec::new();
        };
        let mut out = Vec::new();
        loop {
            let mut step = Vec::new();
            let more = arrival.step(&here, |c, o, s| {
                assert_eq!(s, BELL);
                step.push((c, o[0]));
            });
            out.push(step);
            if !more {
                return out;
            }
        }
    }

    #[test]
    fn the_blocks_play_in_the_order_they_pass() {
        // Heading west, the first carriage's blocks are east of its leading bogey, the second's
        // bogey nine behind.
        let car = |xs: &[i32]| -> CarBlocks {
            (xs.iter().map(|x| ([*x, 1, 0], BELL)))
                .chain([([0, 2, 0], 1)])
                .collect()
        };
        let cars = [car(&[-1, 1, 1]), car(&[-7, 0])];
        let front = [
            vec![(0, -1)],
            vec![],
            vec![(0, 1), (0, 1)],
            vec![(1, -7)],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![(1, 0)],
        ];
        assert_eq!(played(&cars, false, |_| true), front);
        let back: Vec<_> = front.iter().rev().cloned().collect();
        assert_eq!(played(&cars, true, |_| true), back);
        // A carriage that is elsewhere is silent; nothing plays past it to the first that can.
        let alone = [vec![(0, -1)], vec![], vec![(0, 1), (0, 1)]];
        assert_eq!(played(&cars, false, |c| c == 0), alone);
        assert!(played(&[car(&[]), car(&[0])], false, |c| c == 0).is_empty());
        assert!(played(&[car(&[])], false, |_| true).is_empty());
    }

    #[test]
    fn a_long_trip_is_announced_once_as_it_ends() {
        let mut r = l_shape();
        let far = at([10, 64, 40]);
        r.add_station(far);
        let near = at([-20, 64, 0]);
        r.add_station(near);
        r.ensure(std::iter::once((0, &l_curves())));
        let i = assemble(&mut r, &[[-38, 64, 0]], [1.0, 0.0, 0.0]);
        let to = |r: &crate::trains::Railway, p| [r.station_index(p).unwrap()];
        let target = to(&r, near);
        assert!(r.navigate(i, &target));
        assert_eq!(r.trains[i].train.announce, Announce::No);
        let t = &mut r.trains[i].train;
        t.will_announce(100.0);
        assert_eq!(t.announce, Announce::No);
        t.will_announce(100.5);
        assert_eq!(t.arrival(), Some(false), "it has under 60 to go");
        t.nav.as_mut().unwrap().distance = 60.0;
        assert_eq!(t.arrival(), None);
        t.nav.as_mut().unwrap().distance = 59.9;
        t.speed = -0.1;
        assert_eq!(t.arrival(), Some(true));
        // A shorter way found to the same end leaves it; a trip given up ends where it is.
        t.will_announce(50.0);
        t.nav = None;
        assert_eq!(t.arrival(), Some(true));
    }

    #[test]
    fn a_loaded_train_announces_the_trip_it_was_on_and_no_other() {
        let far = at([11, 64, 40]);
        let near = at([-20, 64, 1]);
        // Whether the trip it was loaded on goes on, its station there or not.
        for goes_on in [true, false] {
            let mut r = l_shape();
            r.add_station(near);
            r.add_station(far);
            r.ensure(std::iter::once((0, &l_curves())));
            let i = assemble(&mut r, &[[-38, 64, 0]], [1.0, 0.0, 0.0]);
            let target = [r.station_index(near).unwrap()];
            assert!(r.navigate(i, &target));
            let mut saved = r.trains_to_save()[i].clone();
            saved.train.announce = Announce::Loaded;
            r.trains.clear();
            if !goes_on {
                r.remove(near);
            }
            r.load_trains(vec![saved], 1);
            assert_eq!(r.trains[0].train.arrival(), None, "not found yet");
            r.ensure(std::iter::once((0, &l_curves())));
            let t = &r.trains[0].train;
            assert_eq!(t.nav.is_some(), goes_on);
            assert_eq!(t.arrival(), goes_on.then_some(false));
            if !goes_on {
                let target = [r.station_index(far).unwrap()];
                assert!(r.navigate(0, &target));
                let left = r.trains[0].train.nav.as_ref().unwrap().distance;
                assert!(left < 100.0, "{left}");
                r.trains[0].train.nav.as_mut().unwrap().distance = 10.0;
                assert_eq!(
                    r.trains[0].train.arrival(),
                    None,
                    "a short trip is not announced"
                );
            }
        }
    }
}
