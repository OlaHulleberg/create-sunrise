//! A player's hold on a train (`CarriageContraptionEntity.control`, `ControlsServerHandler`,
//! `manualTrainSpeedModifier`).

use super::railway::{DEFAULT_STATION_NAME, Railway};
use super::train::Train;
use crate::graph::Graph;
use crate::network::Place;

/// A player's hold on a train's controls (`CarriageContraptionEntity.control`): the throttle
/// (the forward or back key, scaled by the train's throttle; 0 lets go), the steering at
/// junctions (1 left, -1 right), and whether the controls face the train's back (`inverted`:
/// driven toward its back at full speed, toward its front at a quarter).
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Manual {
    pub throttle: f64,
    pub steer: i8,
    pub inverted: bool,
    /// The carriage its controls are on.
    pub car: usize,
}

impl Train {
    /// The controls held (`CarriageContraptionEntity.control`): toward the throttle's way at
    /// 75% of top speed scaled by the throttle and the train's (`cappedTopSpeed`), the turning
    /// speed while the driver's carriage is on a curve, a quarter of it backwards, braking twice
    /// as hard against the way it runs; it leaves the station.
    pub(super) fn drive(&mut self, g: &Graph, m: Manual) {
        let way = m.throttle.signum();
        let mut top = self.pace().top * self.pace().manual;
        let capped = top * m.throttle.abs().min(1.0) * self.throttle;
        let Some((lead, trail)) = (m.car < self.carriages.len()).then(|| self.ends(m.car)) else {
            return;
        };
        if [lead, trail]
            .iter()
            .any(|p| g.edges[self.points[*p].edge].turn.is_some())
        {
            top = self.pace().turn;
        }
        // `slow`: driven against the way the controls face.
        if m.inverted ^ (way < 0.0) {
            top /= 4.0;
        }
        let target = top.min(capped) * way;
        let countering = (way - self.speed.signum()).abs() > 1.5;
        if (m.inverted ^ (way < 0.0)) && !countering {
            self.backwards = true;
        }
        self.at_station = None;
        let rate = if countering { 2.0 } else { 1.0 } * self.pace().acceleration;
        if (target - self.speed).abs() >= 1.0e-5 {
            self.speed = if self.speed < target {
                (self.speed + rate).min(target)
            } else {
                (self.speed - rate).max(target)
            };
        }
    }
}

impl Railway {
    /// The controls held on train `id` (`/create_debug drive`, standing in for a player riding
    /// it): None when there is no such train.
    pub fn drive(&mut self, id: u32, manual: Manual) -> Option<()> {
        let t = self.trains.iter_mut().find(|t| t.id == id)?;
        t.train.manual = Some(manual);
        if manual.throttle != 0.0 {
            t.cancel_navigation();
        }
        Some(())
    }

    /// `CarriageContraptionEntity.startControlling`: a player takes train `id`'s controls; its
    /// schedule pauses (`manualControls`) and its navigation is cancelled. False when there is
    /// no such train on the graph (Create's `carriage == null`) or it is derailed.
    pub fn start_controlling(&mut self, id: u32) -> bool {
        let Some(t) = self
            .trains
            .iter_mut()
            .find(|t| t.id == id && t.train.bound && !t.train.derailed)
        else {
            return false;
        };
        t.cancel_navigation();
        if t.schedule.is_some() && !t.runtime.paused {
            t.train.status.manual_controls();
        }
        t.runtime.paused = true;
        true
    }

    /// The controls of train `id` let go (`ControlsServerHandler` dropped its keys): it runs
    /// on by itself again, coasting or navigating.
    pub fn release(&mut self, id: u32) {
        if let Some(t) = self.trains.iter_mut().find(|t| t.id == id) {
            t.train.manual = None;
        }
    }

    /// `CarriageContraptionEntity.control` for train `id` from carriage `car`, after the player's checks: the
    /// keys held (`train_controls` bits) on controls facing its back or not. Space at a station
    /// tells its name; driving off it, the station departed; without a station, space follows
    /// the navigation to the station ahead (`findNearestApproachable`, started by space and
    /// kept only while space is held) with its progress, else the station ahead is offered;
    /// then the throttle and steering by hand. None when there is no such train (the controls
    /// are let go).
    pub fn control(
        &mut self,
        id: u32,
        car: usize,
        held: u8,
        inverted: bool,
        driving: &mut crate::train_controls::Driving,
    ) -> Option<crate::train_controls::Prompt> {
        use crate::train_controls::{BACK, FORWARD, JUMP, LEFT, Prompt, RIGHT};
        let i = self
            .trains
            .iter()
            .position(|t| t.id == id && t.train.bound && !t.train.derailed)?;
        let has = |k: u8| held & (1 << k) != 0;
        let mut speed = i32::from(has(FORWARD)) - i32::from(has(BACK));
        let mut steer = i8::from(has(LEFT)) - i8::from(has(RIGHT));
        if inverted {
            speed = -speed;
            steer = -steer;
        }
        // `burnFuel`, before the jump key ends the rest.
        self.trains[i].train.fuel.keyed |= speed != 0;
        let space = has(JUMP);
        let name = |r: &Railway, p: Place| {
            r.stations
                .get(&p)
                .cloned()
                .unwrap_or_else(|| DEFAULT_STATION_NAME.to_owned())
        };
        let station = self.trains[i].train.at_station;
        if let Some(p) = station
            && space
        {
            return Some(Prompt::Arrived(name(self, p)));
        }
        // Driven the other way out of what holds it.
        if speed != 0
            && let Some(before) = self.trains[i].train.speed_before_stall
            && before * f64::from(speed) <= 0.0
        {
            self.trains[i].train.cancel_stall();
            self.unstalled.push(id);
        }
        let mut prompt = Prompt::None;
        if let Some(p) = station
            && speed != 0
        {
            driving.station_message = false;
            prompt = Prompt::Departing(name(self, p));
        }
        if station.is_none() {
            if let Some(nav) = &self.trains[i].train.nav {
                if space {
                    let f = nav.distance / driving.nav_total.max(1.0e-9);
                    let progress = ((1.0 - (1.0 - f) * (1.0 - f)).clamp(0.0, 1.0) * 30.0) as u8;
                    self.trains[i].train.manual = None;
                    return Some(Prompt::Progress(progress));
                }
                self.trains[i].cancel_navigation();
            }
            let t = &self.trains[i].train;
            let directed = if speed != 0 {
                f64::from(speed)
            } else {
                t.speed
            };
            let forward = !t.double_ended
                || if directed != 0.0 {
                    directed > 0.0
                } else {
                    !inverted
                };
            match self.nearest_approachable(i, forward) {
                Some(s) if space => {
                    self.trains[i].train.manual = None;
                    if self.approach(i, &[s]) {
                        driving.nav_total = self.trains[i]
                            .train
                            .nav
                            .as_ref()
                            .map_or(0.0, |n| n.distance);
                    }
                    return Some(Prompt::None);
                }
                Some(s) => {
                    driving.station_message = true;
                    prompt = Prompt::Approach(name(self, self.net.stations[s].0));
                }
                None if driving.station_message => {
                    driving.station_message = false;
                    prompt = Prompt::Clear;
                }
                None => {}
            }
        }
        let t = &mut self.trains[i];
        t.train.manual = Some(Manual {
            throttle: f64::from(speed),
            steer,
            inverted,
            car,
        });
        if speed != 0 {
            t.cancel_navigation();
        }
        Some(prompt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::Schedule;
    use crate::track::TrackShape;
    use crate::track_curves::Curves;
    use crate::trains::test_support::{assemble, at, l_curves, l_shape, line, straight};
    use crate::trains::train::Pace;
    use std::collections::HashMap;

    #[test]
    fn controls_drive_and_steer_a_train_by_hand() {
        // The junction: the x straight on east past the turn, the turn to the south (right).
        for (steer, south) in [(0, false), (-1, true)] {
            let mut r = l_shape();
            let mut t = HashMap::new();
            line(&mut t, [3, 64, 0], [1, 0, 0], 38, TrackShape::Xo);
            for (p, s) in t {
                r.set_track(at(p), s);
            }
            r.ensure(std::iter::once((0, &l_curves())));
            let a = assemble(&mut r, &[[-20, 64, 0]], [1.0, 0.0, 0.0]);
            let id = r.trains[a].id;
            r.drive(
                id,
                Manual {
                    throttle: 1.0,
                    steer,
                    inverted: false,
                    car: 0,
                },
            )
            .unwrap();
            let mut events = Vec::new();
            let mut top = 0.0f64;
            for _ in 0..70 {
                r.tick(&mut events);
                top = top.max(r.trains[a].train.speed);
            }
            assert!(
                top <= Pace::default().top * Pace::default().manual + 1e-9,
                "{top}"
            );
            assert!(top > 0.4, "{top}");
            // Let go: it coasts to a stop.
            r.drive(
                id,
                Manual {
                    throttle: 0.0,
                    steer,
                    inverted: false,
                    car: 0,
                },
            )
            .unwrap();
            for _ in 0..400 {
                r.tick(&mut events);
            }
            let t = &r.trains[a].train;
            assert_eq!(t.speed, 0.0);
            let front = t.points[0].at(&r.net.graph);
            if south {
                assert!(
                    front[2] > 8.0 && (front[0] - 10.5).abs() < 1e-6,
                    "{front:?}"
                );
            } else {
                assert!(front[0] > 12.0 && front[2] == 0.5, "{front:?}");
            }
        }
        assert!(Railway::default().drive(9, Manual::default()).is_none());
    }

    /// `Navigation.cancelNavigation` clears `train.reservedSignalBlocks`.
    #[test]
    fn a_train_taken_over_holds_no_section_of_its_way() {
        let (mut r, schedule) = to_far();
        let id = r.trains[0].id;
        r.trains[0].set_schedule(schedule, false);
        let far = r.net.stations.iter().position(|s| s.0 == at([500, 64, 1]));
        assert!(r.navigate(0, &[far.unwrap()]));
        r.trains[0].train.reserved.push(at([100, 64, 0]));
        assert!(r.start_controlling(id));
        assert!(r.trains[0].train.nav.is_none());
        assert!(r.trains[0].train.reserved.is_empty());
    }

    #[test]
    fn left_and_right_are_the_driver_s_whichever_end_of_the_train_leads() {
        use crate::train_controls::{Driving, FORWARD, LEFT, RIGHT};
        // East to the junction: straight on, or the turn to the south, on the driver's right.
        for (front, inverted) in [(1.0, false), (-1.0, true)] {
            for (key, south) in [(None, false), (Some(LEFT), false), (Some(RIGHT), true)] {
                let mut r = l_shape();
                let mut t = HashMap::new();
                line(&mut t, [3, 64, 0], [1, 0, 0], 38, TrackShape::Xo);
                for (p, s) in t {
                    r.set_track(at(p), s);
                }
                r.ensure(std::iter::once((0, &l_curves())));
                let a = assemble(&mut r, &[[-20, 64, 0]], [front, 0.0, 0.0]);
                let id = r.trains[a].id;
                let keys = 1 << FORWARD | key.map_or(0, |k| 1 << k);
                let (mut d, mut events) = (Driving::default(), Vec::new());
                for _ in 0..90 {
                    r.control(id, 0, keys, inverted, &mut d);
                    r.tick(&mut events);
                }
                let t = &r.trains[a].train;
                let z = t.points[0].at(&r.net.graph)[2];
                assert_eq!(z > 2.0, south, "{front} {key:?} {z}");
            }
        }
    }

    /// A line with a train at x 20, a station "Near" at x 300 and "Far" at x 500, and the
    /// schedule that sends it to the latter.
    fn to_far() -> (Railway, Schedule) {
        use crate::schedule::Entry;
        let mut r = straight(600);
        for (x, name) in [(300, "Near"), (500, "Far")] {
            r.add_station(at([x, 64, 1]));
            r.stations.insert(at([x, 64, 1]), name.into());
        }
        r.ensure(std::iter::once((0, &Curves::default())));
        assemble(&mut r, &[[20, 64, 0]], [1.0, 0.0, 0.0]);
        r.trains[0].conductors = vec![[true, true]];
        let schedule = Schedule {
            entries: vec![Entry::station("Far", Vec::new())],
            cyclic: false,
            saved_progress: 0,
        };
        (r, schedule)
    }

    fn arrives(r: &mut Railway) -> bool {
        let mut events = Vec::new();
        (0..2000).any(|_| {
            r.tick(&mut events);
            r.trains[0].train.at_station == Some(at([500, 64, 1]))
        })
    }

    /// Driven on until the next station is offered.
    fn until_offered(r: &mut Railway, d: &mut crate::train_controls::Driving) {
        use crate::train_controls::{FORWARD, Prompt};
        let id = r.trains[0].id;
        let mut offered = |r: &mut Railway| {
            let prompt = r.control(id, 0, 1 << FORWARD, false, d);
            r.tick(&mut Vec::new());
            matches!(prompt, Some(Prompt::Approach(_)))
        };
        assert!((0..1000).any(|_| offered(r)));
    }

    #[test]
    fn a_driver_out_of_a_curve_gathers_speed_with_the_last_carriage_still_in_it() {
        for car in [0, 1] {
            let mut r = l_shape();
            r.ensure(std::iter::once((0, &l_curves())));
            let a = assemble(&mut r, &[[-20, 64, 0], [-26, 64, 0]], [1.0, 0.0, 0.0]);
            let id = r.trains[a].id;
            let manual = Manual {
                throttle: 1.0,
                steer: 0,
                inverted: false,
                car,
            };
            let mut events = Vec::new();
            let mut fastest = 0.0_f64;
            for _ in 0..200 {
                r.drive(id, manual).unwrap();
                r.tick(&mut events);
                let t = &r.trains[a].train;
                let curved = |p: usize| r.net.graph.edges[t.points[p].edge].turn.is_some();
                if !curved(0) && !curved(1) && curved(3) {
                    fastest = fastest.max(t.speed);
                }
            }
            let turn = Pace::default().turn;
            assert!(fastest > 0.0);
            assert_eq!(fastest > turn, car == 0, "{fastest} {turn}");
        }
    }

    /// `Train.getNavigationPenalty`.
    #[test]
    fn a_driven_train_weighs_less_on_a_route_than_an_idle_one() {
        let mut r = straight(100);
        r.add_station(at([95, 64, 1]));
        r.ensure(std::iter::empty());
        let a = assemble(&mut r, &[[10, 64, 0]], [1.0, 0.0, 0.0]);
        let id = r.trains[a].id;
        let mut drive = |(throttle, steer)| {
            let manual = Manual {
                throttle,
                steer,
                inverted: false,
                car: 0,
            };
            r.drive(id, manual).unwrap();
            r.trains[a].navigation_penalty()
        };
        let keys = [(0.0, 0), (1.0, 0), (-1.0, 0), (0.0, 1), (0.0, 0)];
        assert_eq!(keys.map(&mut drive), [700, 200, 200, 200, 700]);

        let station = r.station_index(at([95, 64, 1])).unwrap();
        r.trains[a].schedule = Some(Schedule::default());
        r.trains[a].runtime.paused = false;
        assert!(r.navigate(a, &[station]));
        let mut signal = |d| {
            r.trains[a].train.nav.as_mut().unwrap().signal = d;
            r.trains[a].navigation_penalty()
        };
        assert_eq!(
            [None, Some(30.0), Some(19.0)].map(&mut signal),
            [25, 25, 50]
        );
    }

    #[test]
    fn a_schedule_goes_on_after_its_train_was_driven() {
        use crate::schedule::State;
        use crate::train_controls::{Driving, FORWARD, JUMP};
        // Let coast, driven on, and brought to another station by the jump key.
        for keys in [0, 1 << FORWARD, 1 << JUMP] {
            let (mut r, schedule) = to_far();
            let id = r.trains[0].id;
            r.trains[0].set_schedule(schedule, false);
            let (mut d, mut events) = (Driving::default(), Vec::new());
            for _ in 0..60 {
                r.tick(&mut events);
            }
            assert_eq!(r.trains[0].runtime.state, State::InTransit);
            assert!(r.start_controlling(id));
            assert_eq!(r.trains[0].runtime.state, State::PreTransit);
            until_offered(&mut r, &mut d);
            for _ in 0..200 {
                r.control(id, 0, keys, false, &mut d);
                r.tick(&mut events);
            }
            let brought = (keys == 1 << JUMP).then(|| at([300, 64, 1]));
            assert_eq!(r.trains[0].train.at_station, brought);
            r.release(id);
            for _ in 0..200 {
                r.tick(&mut events);
            }
            let t = &mut r.trains[0];
            assert_eq!((t.train.speed, t.train.nav.is_none()), (0.0, true));
            t.runtime.paused = false;
            assert!(arrives(&mut r), "{keys}");
        }
    }

    /// `CarriageContraptionEntity.control`: `cancelStall` for a driver who turns back from what
    /// holds the train; who drives on into it waits.
    #[test]
    fn a_driver_backs_out_of_what_holds_the_train() {
        use crate::train_controls::{BACK, Driving, FORWARD};
        for (keys, out) in [(1 << FORWARD, false), (1 << BACK, true), (0, false)] {
            let (mut r, _) = to_far();
            let id = r.trains[0].id;
            r.trains[0].train.stalled = true;
            r.trains[0].train.speed_before_stall = Some(0.5);
            r.control(id, 0, keys, false, &mut Driving::default());
            assert_eq!(r.trains[0].train.stalled, !out);
            assert_eq!(r.unstalled.contains(&id), out);
        }
    }

    #[test]
    fn a_schedule_given_while_somebody_drives_goes_on_once_they_let_go() {
        use crate::train_controls::{Driving, FORWARD, JUMP};
        for keys in [0, 1 << FORWARD, 1 << JUMP] {
            let (mut r, schedule) = to_far();
            let id = r.trains[0].id;
            let (mut d, mut events) = (Driving::default(), Vec::new());
            assert!(r.start_controlling(id));
            until_offered(&mut r, &mut d);
            for i in 0..100 {
                if i == 20 {
                    // A way the driver is on stays (`setSchedule` cancels none).
                    let under_way = r.trains[0].train.nav.is_some();
                    assert_eq!(under_way, keys == 1 << JUMP);
                    r.trains[0].set_schedule(schedule.clone(), false);
                    assert_eq!(r.trains[0].train.nav.is_some(), under_way);
                }
                r.control(id, 0, keys, false, &mut d);
                r.tick(&mut events);
            }
            r.release(id);
            assert!(arrives(&mut r), "{keys}");
        }
    }

    #[test]
    fn a_schedule_resumed_while_somebody_brakes_leaves_the_train_to_them() {
        use crate::train_controls::{BACK, Driving};
        let (mut r, schedule) = to_far();
        let id = r.trains[0].id;
        r.trains[0].set_schedule(schedule, false);
        let (mut d, mut events) = (Driving::default(), Vec::new());
        for _ in 0..60 {
            r.tick(&mut events);
        }
        assert!(r.start_controlling(id));
        r.trains[0].runtime.paused = false;
        for _ in 0..60 {
            r.control(id, 0, 1 << BACK, false, &mut d);
            r.tick(&mut events);
        }
        let t = &r.trains[0].train;
        assert!(t.speed <= 0.0 && t.nav.is_none(), "{}", t.speed);
        r.release(id);
        assert!(arrives(&mut r));
    }

    #[test]
    fn the_hud_s_throttle_caps_the_speed_by_hand() {
        use crate::train_controls::{Driving, FORWARD};
        let mut r = straight(600);
        r.ensure(std::iter::once((0, &Curves::default())));
        let a = assemble(&mut r, &[[8, 64, 0]], [1.0, 0.0, 0.0]);
        let id = r.trains[a].id;
        assert!(r.start_controlling(id));
        // 9/18 (`TrainHUD.onScroll` steps): half the speed by hand (`cappedTopSpeed`).
        r.trains[a].train.throttle = 0.5;
        let (mut d, mut events) = (Driving::default(), Vec::new());
        for _ in 0..200 {
            r.control(id, 0, 1 << FORWARD, false, &mut d);
            r.tick(&mut events);
        }
        let top = Pace::default().top * Pace::default().manual;
        assert!((r.trains[a].train.speed - top / 2.0).abs() < 1e-9);
    }

    #[test]
    fn a_key_held_burns_fuel_whatever_the_jump_key_does() {
        use crate::train_controls::{Driving, FORWARD, JUMP};
        let (w, space) = (1 << FORWARD, 1 << JUMP);
        let mut r = straight(600);
        r.add_station(at([10, 64, 1]));
        r.add_station(at([500, 64, 1]));
        r.ensure(std::iter::once((0, &Curves::default())));
        let a = assemble(&mut r, &[[8, 64, 0]], [1.0, 0.0, 0.0]);
        let id = r.trains[a].id;
        r.trains[a].train.at_station = Some(at([10, 64, 1]));
        r.trains[a].train.fuel.left = 100;
        let (mut d, mut events) = (Driving::default(), Vec::new());
        let mut burns = |r: &mut Railway, held| {
            let had = r.trains[a].train.fuel.left;
            r.control(id, 0, held, false, &mut d);
            r.tick(&mut events);
            had - r.trains[a].train.fuel.left
        };
        // At a station space keeps the train, and the key burns all the same.
        assert_eq!(burns(&mut r, space), 0);
        assert_eq!(burns(&mut r, w | space), 1);
        assert_eq!(r.trains[a].train.speed, 0.0);
        assert_eq!(burns(&mut r, 0), 0);
        assert_eq!(burns(&mut r, w), 1);
        for _ in 0..5 {
            burns(&mut r, w);
        }
        // Space brings it to the station ahead, which burns too: with the key, twice.
        assert_eq!(burns(&mut r, space), 1);
        assert!(r.trains[a].train.nav.is_some());
        assert_eq!(burns(&mut r, w | space), 2);
        // On its last tick of fuel, the second one takes the next item.
        r.trains[a].train.fuel.left = 1;
        assert!(!r.trains[a].train.looks_for_fuel());
        r.control(id, 0, w | space, false, &mut Driving::default());
        assert!(r.trains[a].train.looks_for_fuel());
        r.trains[a].train.fuel.offered = 30;
        r.tick(&mut Vec::new());
        assert_eq!(r.trains[a].train.fuel.left, 30);
    }

    #[test]
    fn a_player_s_keys_drive_the_train_as_create_s_controls() {
        use crate::train_controls::{BACK, Driving, FORWARD, JUMP, Prompt};
        let w = 1 << FORWARD;
        // A straight line, a station at x 10 (where the train stands) and one at x 500.
        let mut r = straight(600);
        r.add_station(at([10, 64, 1]));
        r.add_station(at([500, 64, 1]));
        r.stations.insert(at([10, 64, 1]), "Home".into());
        r.stations.insert(at([500, 64, 1]), "Far".into());
        r.ensure(std::iter::once((0, &Curves::default())));
        let a = assemble(&mut r, &[[8, 64, 0]], [1.0, 0.0, 0.0]);
        let id = r.trains[a].id;
        r.trains[a].train.at_station = Some(at([10, 64, 1]));
        r.trains[a].schedule = Some(Schedule {
            entries: Vec::new(),
            cyclic: false,
            saved_progress: 0,
        });
        assert!(r.start_controlling(id));
        assert!(r.trains[a].runtime.paused, "the schedule pauses");
        let mut d = Driving::default();
        // Space at the station names it; W departs from it.
        assert_eq!(
            r.control(id, 0, 1 << JUMP, false, &mut d),
            Some(Prompt::Arrived("Home".into()))
        );
        assert_eq!(
            r.control(id, 0, w, false, &mut d),
            Some(Prompt::Departing("Home".into()))
        );
        // Held: it speeds up at 3 m/s² to 75% of top speed.
        let mut events = Vec::new();
        let mut speeds = Vec::new();
        for _ in 0..200 {
            r.control(id, 0, w, false, &mut d);
            r.tick(&mut events);
            speeds.push(r.trains[a].train.speed);
        }
        assert!(
            (speeds[9] - 10.0 * Pace::default().acceleration).abs() < 1e-9,
            "{}",
            speeds[9]
        );
        assert!((speeds[199] - Pace::default().top * Pace::default().manual).abs() < 1e-9);
        // Controls facing its back: W drives it backwards, braking twice as hard against its
        // motion first; S forward at a quarter of the speed.
        let top = Pace::default().top * Pace::default().manual;
        r.control(id, 0, w, true, &mut d);
        r.tick(&mut events);
        assert!(
            (r.trains[a].train.speed - (top - 2.0 * Pace::default().acceleration)).abs() < 1e-9
        );
        for _ in 0..200 {
            r.control(id, 0, 1 << BACK, true, &mut d);
            r.tick(&mut events);
        }
        assert!((r.trains[a].train.speed - top / 4.0).abs() < 1e-9);
        // Let go: it coasts to a stop.
        r.release(id);
        for _ in 0..200 {
            r.tick(&mut events);
        }
        assert_eq!(r.trains[a].train.speed, 0.0);
        // Within one and a half braking distances of the far station (to the end of its edge),
        // it is offered; space then drives there by itself while space is held, telling the
        // progress, and stops at it.
        while r.trains[a].train.points[0].at(&r.net.graph)[0] < 410.0 {
            r.control(id, 0, w, false, &mut d);
            r.tick(&mut events);
        }
        assert_eq!(
            r.control(id, 0, 0, false, &mut d),
            Some(Prompt::Approach("Far".into()))
        );
        r.tick(&mut events);
        assert_eq!(
            r.control(id, 0, 1 << JUMP, false, &mut d),
            Some(Prompt::None)
        );
        assert!(r.trains[a].train.nav.is_some());
        let mut progress = Vec::new();
        for _ in 0..1000 {
            if let Some(Prompt::Progress(p)) = r.control(id, 0, 1 << JUMP, false, &mut d) {
                progress.push(p);
            }
            r.tick(&mut events);
            if r.trains[a].train.at_station.is_some() {
                break;
            }
        }
        assert_eq!(r.trains[a].train.at_station, Some(at([500, 64, 1])));
        assert!(progress.windows(2).all(|p| p[1] <= p[0]), "{progress:?}");
        // A train that is gone lets the controls go.
        assert!(r.control(9, 0, 0, false, &mut d).is_none(), "no such train");
    }
}
