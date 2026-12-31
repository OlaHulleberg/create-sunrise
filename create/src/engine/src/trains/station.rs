//! The train at a station (`GlobalStation.getPresentTrain`, `getImminentTrain`), asked of the
//! railway by everything that shows or acts on it: the station's screen, comparator and
//! drawing, assembly and conductors.

use super::navigation::Nav;
use super::railway::Railway;
use super::train::TrainOnTrack;
use crate::network::Place;
use std::collections::HashMap;

/// `getImminentTrain`: a train this far (blocks) from its destination is not yet imminent.
const IMMINENT_DISTANCE: f64 = 30.0;

impl Railway {
    /// `GlobalStation.getNearestTrain`: the train `reserveFor` kept, of those standing at the
    /// station (`Train.arriveAt`, `Train.read`) or navigating to it (`Navigation.tick`), the one
    /// least `distanceToDestination` from where it is going (0 without a destination); the first
    /// on a tie, as `reserveFor` keeps the first to reserve.
    fn nearest_train(&self, station: Place) -> Option<&TrainOnTrack> {
        let mut nearest: Option<(&TrainOnTrack, f64)> = None;
        for t in &self.trains {
            let bound_for = t.train.nav.as_ref().and_then(Nav::bound_for) == Some(station);
            if !bound_for && t.train.current_station() != Some(station) {
                continue;
            }
            let distance = t.train.nav.as_ref().map_or(0.0, |n| n.distance);
            if nearest.is_none_or(|(_, best)| best > distance) {
                nearest = Some((t, distance));
            }
        }
        nearest.map(|(t, _)| t)
    }

    /// `GlobalStation.getPresentTrain`: the nearest train, if its current station is this one.
    pub fn present_train(&self, station: Place) -> Option<&TrainOnTrack> {
        self.nearest_train(station)
            .filter(|t| t.train.current_station() == Some(station))
    }

    /// `getPresentTrain` of every station that has one, by its id.
    pub(super) fn present_trains(&self) -> HashMap<Place, u32> {
        let mut nearest: HashMap<Place, (f64, &TrainOnTrack)> = HashMap::new();
        for t in &self.trains {
            let nav = t.train.nav.as_ref();
            let distance = nav.map_or(0.0, |n| n.distance);
            for station in [nav.and_then(Nav::bound_for), t.train.current_station()] {
                let Some(station) = station else { continue };
                let best = nearest.entry(station).or_insert((distance, t));
                if best.0 > distance {
                    *best = (distance, t);
                }
            }
        }
        (nearest.into_iter())
            .filter(|(s, (_, t))| t.train.current_station() == Some(*s))
            .map(|(s, (_, t))| (s, t.id))
            .collect()
    }

    /// `GlobalStation.getImminentTrain`: the nearest train, if it stands at the station or is
    /// navigating and within 30 blocks of it.
    pub fn imminent_train(&self, station: Place) -> Option<&TrainOnTrack> {
        let nearest = self.nearest_train(station)?;
        if nearest.train.current_station() == Some(station) {
            return Some(nearest);
        }
        let nav = nearest.train.nav.as_ref()?;
        (nav.distance <= IMMINENT_DISTANCE).then_some(nearest)
    }
}

impl Railway {
    /// The stations whose `getPresentTrain` answer (present or not) changed since this was last
    /// asked: a train arrived, left, derailed or was unbound, or another became the nearest
    /// (`StationBlockEntity.tick` notifies on a change of `trainPresent`, which the comparator
    /// reads).
    pub fn present_changes(&mut self) -> Vec<Place> {
        let now: std::collections::HashSet<Place> = (self.present_trains().into_keys())
            .filter(|s| self.stations.contains_key(s))
            .collect();
        let changed = now
            .symmetric_difference(&self.present_seen)
            .copied()
            .collect();
        self.present_seen = now;
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::track_curves::Curves;
    use crate::trains::test_support::{assemble, at, straight};

    fn railway_with_train() -> (Railway, Place) {
        let mut r = straight(20);
        let station = at([10, 64, 1]);
        r.add_station(station);
        r.ensure(std::iter::once((0, &Curves::default())));
        assemble(&mut r, &[[5, 64, 0]], [1.0, 0.0, 0.0]);
        (r, station)
    }

    fn heading_for(station: Place, distance: f64) -> Nav {
        Nav {
            station,
            distance,
            started_at: distance,
            path: Vec::new(),
            route: Vec::new(),
            behind: false,
            signal: None,
            cross: false,
            at_signal: false,
            ticks_waiting: 0,
            gone: None,
        }
    }

    #[test]
    fn a_train_standing_at_a_station_is_present_and_imminent() {
        let (mut r, station) = railway_with_train();
        assert!(r.present_train(station).is_none() && r.imminent_train(station).is_none());
        r.trains[0].train.at_station = Some(station);
        assert_eq!(r.present_train(station).map(|t| t.id), Some(r.trains[0].id));
        assert_eq!(
            r.imminent_train(station).map(|t| t.id),
            Some(r.trains[0].id)
        );
        assert!(r.present_train(at([11, 64, 1])).is_none());
    }

    #[test]
    fn a_train_arriving_within_thirty_blocks_is_imminent_not_present() {
        let (mut r, station) = railway_with_train();
        r.trains[0].train.nav = Some(heading_for(station, 30.0));
        assert!(r.present_train(station).is_none());
        assert_eq!(
            r.imminent_train(station).map(|t| t.id),
            Some(r.trains[0].id)
        );
    }

    #[test]
    fn a_train_arriving_from_beyond_thirty_blocks_is_neither() {
        let (mut r, station) = railway_with_train();
        r.trains[0].train.nav = Some(heading_for(station, 30.5));
        assert!(r.present_train(station).is_none());
        assert!(r.imminent_train(station).is_none());
    }

    #[test]
    fn a_train_that_departed_is_neither() {
        let (mut r, station) = railway_with_train();
        r.trains[0].train.nav = Some(heading_for(at([15, 64, 1]), 5.0));
        assert!(r.present_train(station).is_none());
        assert!(r.imminent_train(station).is_none());
    }

    #[test]
    fn a_train_off_the_graph_or_crashed_is_not_present() {
        let (mut r, station) = railway_with_train();
        r.trains[0].train.at_station = Some(station);
        r.trains[0].train.crash();
        assert!(r.present_train(station).is_none());
        r.trains[0].train.crashed = false;
        r.trains[0].train.bound = false;
        assert!(r.present_train(station).is_none());
    }

    #[test]
    fn a_train_derailed_by_stress_keeps_its_station_and_is_still_present() {
        let (mut r, station) = railway_with_train();
        r.trains[0].train.at_station = Some(station);
        r.trains[0].train.speed = 0.3;
        // `Train.tick`: a carriage or bogey under no more than 4 stress does not derail.
        assert!(!r.trains[0].train.derail_by_stress(4.0));
        assert!(!r.trains[0].train.derailed);
        assert!(r.trains[0].train.derail_by_stress(4.5));
        assert!(r.trains[0].train.derailed && !r.trains[0].train.crashed);
        assert_eq!(r.trains[0].train.speed, 0.0);
        assert_eq!(r.trains[0].train.current_station(), Some(station));
        assert_eq!(r.present_train(station).map(|t| t.id), Some(r.trains[0].id));
    }

    #[test]
    fn the_nearer_of_two_trains_bound_for_a_station_is_its_imminent_train() {
        let (mut r, station) = railway_with_train();
        assemble(&mut r, &[[2, 64, 0]], [1.0, 0.0, 0.0]);
        r.trains[0].train.nav = Some(heading_for(station, 25.0));
        r.trains[1].train.nav = Some(heading_for(station, 12.0));
        assert_eq!(
            r.imminent_train(station).map(|t| t.id),
            Some(r.trains[1].id)
        );
    }

    #[test]
    fn a_station_is_changed_when_its_train_arrives_and_when_it_crashes() {
        let (mut r, station) = railway_with_train();
        assert!(r.present_changes().is_empty());
        r.trains[0].train.at_station = Some(station);
        assert_eq!(r.present_changes(), vec![station]);
        assert!(r.present_changes().is_empty());
        r.trains[0].train.crash();
        assert_eq!(r.present_changes(), vec![station]);
        assert!(r.present_changes().is_empty());
    }

    #[test]
    fn the_trains_present_everywhere_are_those_present_at_each_station() {
        let mut r = straight(60);
        let stations = [10, 20, 30].map(|x| at([x, 64, 1]));
        for s in stations {
            r.add_station(s);
        }
        r.ensure(std::iter::once((0, &Curves::default())));
        for x in [5, 25, 45] {
            assemble(&mut r, &[[x, 64, 0]], [1.0, 0.0, 0.0]);
        }
        let mut rng = crate::processing::Rng::new(7);
        let mut present = 0;
        for _ in 0..500 {
            for t in &mut r.trains {
                let mut pick = || match (rng.next_float() * 4.0) as usize {
                    3 => None,
                    i => Some(stations[i]),
                };
                t.train.at_station = pick();
                t.train.nav = pick().map(|s| heading_for(s, f64::from(s.pos[0] / 20)));
                t.train.bound = pick().is_some();
            }
            let all = r.present_trains();
            for s in stations {
                assert_eq!(all.get(&s).copied(), r.present_train(s).map(|t| t.id));
            }
            present += all.len();
        }
        assert!(present > 100);
    }
}
